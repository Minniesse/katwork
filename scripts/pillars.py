#!/usr/bin/env python3
"""The pillar test groups: one definition (ci/pillars.toml), one reader (this script).

  pillars.py plan BASE HEAD [--label L]... [--event E]   JSON: full, reasons, direct, pillars, filterset, steps, jobs
  pillars.py plan --files PATHS [--label L]...           the same, for a file of changed paths (- is stdin)
  pillars.py which PATH...                               the owner of each path: a pillar, shared-core, full, smoke or none
  pillars.py local BASE                                  the commands CI runs for this checkout against BASE
  pillars.py check                                       every test target, lib test module and source file maps to
                                                         exactly one pillar; each cross-pillar import is in `pulls`
  pillars.py --self-test

BASE..HEAD is the diff of the pull request (CI passes HEAD^1 and HEAD of the merge). A path that matches no
pillar, smoke_only or full entry means a full run. `pulls` are followed transitively; jobs come only from
pillars a changed path owns directly. Environment: METADATA_FILE replaces `cargo metadata`, ROOT the repo root.
"""
import importlib.util
import json
import os
import re
import subprocess
import sys

try:
    import tomllib
except ImportError:  # Python before 3.11
    tomllib = None

HERE = os.path.dirname(os.path.abspath(__file__))
SHARED = 'shared-core'
IMPORT = re.compile(r'\b(\w+)::(\w+)')


def load_closure():
    """closure() of ci-load-plan.py, loaded by path: the script directory is not on sys.path under -I."""
    spec = importlib.util.spec_from_file_location('ci_load_plan', os.path.join(HERE, 'ci-load-plan.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.closure, module.TEST_ATTR, module.read


def parse_config(text):
    if tomllib is None:
        sys.exit('pillars.py needs Python 3.11 or newer (tomllib)')
    return tomllib.loads(text)


def glob_re(pattern):
    """A path glob anchored at the repository root: `**` crosses folders, `*` and `?` do not, `{a,b}` alternates."""
    out, i = '', 0
    while i < len(pattern):
        c = pattern[i]
        if pattern.startswith('**/', i):
            out += '(?:.*/)?'
            i += 3
            continue
        if pattern.startswith('**', i):
            out += '.*'
            i += 2
            continue
        if c == '{':
            depth, j = 0, i
            while True:
                depth += (pattern[j] == '{') - (pattern[j] == '}')
                if depth == 0:
                    break
                j += 1
            parts, level, start = [], 0, i + 1
            for k in range(i + 1, j):
                level += (pattern[k] == '{') - (pattern[k] == '}')
                if pattern[k] == ',' and level == 0:
                    parts.append(pattern[start:k])
                    start = k + 1
            parts.append(pattern[start:j])
            out += '(?:' + '|'.join(glob_re(p)[1:-1] for p in parts) + ')'
            i = j + 1
            continue
        out += '[^/]*' if c == '*' else '[^/]' if c == '?' else re.escape(c)
        i += 1
    return '^' + out + '$'


def matcher(patterns):
    rx = [re.compile(glob_re(p)) for p in patterns]
    return lambda path: any(r.fullmatch(path) for r in rx)   # fullmatch: `$` alone accepts a trailing newline


class Context:
    pass


def build_context(root, meta, cfg):
    ctx = Context()
    ctx.root, ctx.meta, ctx.cfg = root.rstrip('/'), meta, cfg
    ctx.closure, ctx.test_attr, ctx.read = load_closure()
    full = cfg.get('full', {})
    ctx.full_path = matcher(full.get('paths', []))
    ctx.smoke_path = matcher(cfg.get('smoke_only', {}).get('paths', []))
    ctx.core_path = matcher(cfg.get('core_runs', {}).get('paths', []))
    ctx.pillars = cfg.get('pillar', {})
    ctx.owns = {n: matcher(p.get('owns', [])) for n, p in ctx.pillars.items()}
    members = {p['name']: p for p in meta['packages'] if p['id'] in meta['workspace_members']}
    ctx.members = members
    ctx.dirs = {n: os.path.dirname(p['manifest_path']).removeprefix(ctx.root + '/') for n, p in members.items()}
    ctx.tests = [(n, t) for n, p in sorted(members.items()) for t in p['targets'] if 'test' in t['kind']]

    def binary_rx(entries):
        return [(e.split('/', 1)[0], re.compile(glob_re(e.split('/', 1)[1])), e) for e in entries if '/' in e]
    ctx.bin_full = binary_rx(full.get('binaries', []))
    ctx.bin_pillar = {n: binary_rx(p.get('binaries', [])) for n, p in ctx.pillars.items()}
    ctx._files = None
    return ctx


def target_owners(ctx, package, name):
    """Owners of a test target: pillar names, plus SHARED when the full list holds it."""
    owners = set()
    for pillar, p in ctx.pillars.items():
        if package in p.get('packages', []) or any(pk == package and r.match(name) for pk, r, _ in ctx.bin_pillar[pillar]):
            owners.add(pillar)
    if any(pk == package and r.match(name) for pk, r, _ in ctx.bin_full):
        owners.add(SHARED)
    return owners


def path_owners(ctx, path):
    """Owners of one path by the `owns` globs and the full list: pillar names, SHARED for a full path."""
    owners = {n for n, m in ctx.owns.items() if m(path)}
    if ctx.full_path(path):
        owners.add(SHARED)
    return owners


def test_files(ctx):
    """{normalised relative file: set of (package, target)} over the source closure and own folder of every test target."""
    if ctx._files is None:
        found = {}
        for package, t in ctx.tests:
            for file in ctx.closure(t['src_path']):
                found.setdefault(os.path.relpath(file, ctx.root), set()).add((package, t['name']))
        ctx._files = found
    return ctx._files


def target_of_folder(ctx, path):
    """A data file under a target's own folder (tests/<name>/ beside tests/<name>.rs, or the main.rs folder)."""
    hits = set()
    for package, t in ctx.tests:
        src = os.path.relpath(t['src_path'], ctx.root)
        folder = os.path.dirname(src) + '/' if os.path.basename(src) == 'main.rs' else src.removesuffix('.rs') + '/'
        if path.startswith(folder):
            hits.add((package, t['name']))
    return hits


def hits_of(ctx, path):
    """(pillars owning the path, shared-core test targets it selects)"""
    pillars, extra = set(), set()
    owners = path_owners(ctx, path)
    if SHARED in owners:
        return None, None
    pillars |= owners
    for package, name in test_files(ctx).get(path, set()) | target_of_folder(ctx, path):
        for owner in target_owners(ctx, package, name):
            if owner == SHARED:
                extra.add((package, name))
            else:
                pillars.add(owner)
    return pillars, extra


def closure_of(ctx, names):
    seen, todo = set(), list(names)
    while todo:
        n = todo.pop()
        if n not in seen:
            seen.add(n)
            todo += ctx.pillars.get(n, {}).get('pulls', [])
    return seen


def regex_of(globs):
    return '/^(' + '|'.join(re.sub(r'\*', '.*', re.sub(r'\?', '.', re.escape(g).replace('\\*', '*').replace('\\?', '?'))) for g in globs) + ')$/'


def terms_for(ctx, pillar):
    p, terms, by_package = ctx.pillars[pillar], [], {}
    for pkg in p.get('packages', []):
        terms.append(f'package(={pkg})')
    for pkg, _, _ in ctx.bin_pillar[pillar]:
        by_package.setdefault(pkg, [])
    for entry in p.get('binaries', []):
        pkg, name = entry.split('/', 1)
        by_package.setdefault(pkg, []).append(name)
    for pkg, names in by_package.items():
        terms.append(f'package(={pkg}) & binary({regex_of(sorted(names))})')
    if p.get('lib_modules'):
        mods = '|'.join(sorted(p['lib_modules']))
        terms.append(f'package(=katwork) & kind(=lib) & test(/^({mods})::/)')
    return terms


def is_smoke(ctx, path):
    """A smoke-only path. A name with a newline never is: no glob was written for it, so it falls to the full run."""
    return '\n' not in path and ctx.smoke_path(path)


def plan(ctx, paths, labels=(), event=''):
    cfg, full = ctx.cfg, ctx.cfg.get('full', {})
    reasons, direct, extra = [], set(), set()
    core = False
    is_full = False
    for label in labels:
        if label in full.get('labels', []):
            is_full = True
            reasons.append(f'label {label}')
    if event and event in full.get('events', []):
        is_full = True
        reasons.append(f'event {event}')
    for path in paths:
        if not path:
            continue
        if ctx.full_path(path):
            is_full = True
            reasons.append(f'{path}: full path')
            continue
        pillars, binaries = hits_of(ctx, path)
        if not pillars and not binaries and is_smoke(ctx, path):
            continue
        if not pillars and not binaries:
            is_full = True
            reasons.append(f'{path}: matches no pillar (fail safe)')
            continue
        direct |= pillars
        extra |= binaries
        core = core or bool(ctx.core_path(path))
    smoke = cfg.get('smoke', {})
    steps = list(smoke.get('steps', []))
    jobs = set(smoke.get('jobs', []))
    if is_full:
        selected = sorted(ctx.pillars)
        jobs |= set(full.get('jobs', []))
        for p in ctx.pillars.values():
            jobs |= set(p.get('jobs', []))
        return {'full': True, 'reasons': reasons, 'direct': sorted(direct), 'pillars': selected,
                'filterset': 'all()', 'steps': steps, 'jobs': sorted(jobs)}
    selected = sorted(closure_of(ctx, direct))
    terms = list(smoke.get('tests', []))
    for n in selected:
        terms += terms_for(ctx, n)
    if core:
        for pkg in ctx.cfg.get('core_runs', {}).get('packages', []):
            terms.append(f'package(={pkg})')
    for package, name in sorted(extra):
        terms.append(f'package(={package}) & binary(={name})')
    for n in sorted(direct):
        jobs |= set(ctx.pillars[n].get('jobs', []))
        reasons.append(f'pillar {n}')
    seen, ordered = set(), []
    for t in terms:
        if t not in seen:
            seen.add(t)
            ordered.append(t)
    filterset = ordered[0] if len(ordered) == 1 else ' | '.join(f'({t})' for t in ordered)
    return {'full': False, 'reasons': reasons, 'direct': sorted(direct), 'pillars': selected,
            'filterset': filterset, 'steps': steps, 'jobs': sorted(jobs)}


def which(ctx, path):
    if ctx.full_path(path):
        return SHARED if path.endswith('.rs') and '/src/' in path else 'full'
    pillars, binaries = hits_of(ctx, path)
    if pillars:
        return ','.join(sorted(pillars))
    if binaries:
        return SHARED
    return 'smoke' if is_smoke(ctx, path) else 'none'


def lib_top_module(path):
    rel = path.split('/src/', 1)[1]
    return rel.split('/')[0].removesuffix('.rs')


def used_modules(text, crates, own_crate):
    """{(crate, module)} named by `crate::m`, `<crate>::m` and `<crate>::{m, n::x}` in the text."""
    text = re.sub(r'//[^\n]*', '', text)
    found = set()
    for m in IMPORT.finditer(text):
        crate, mod = m.group(1), m.group(2)
        if crate == 'crate':
            found.add((own_crate, mod))
        elif crate in crates:
            found.add((crate, mod))
    for m in re.finditer(r'\b(crate|\w+)::\{', text):
        crate = own_crate if m.group(1) == 'crate' else m.group(1)
        if crate not in crates and crate != own_crate:
            continue
        depth, i, item = 1, m.end(), True
        while i < len(text) and depth:
            c = text[i]
            depth += (c == '{') - (c == '}')
            if depth == 1 and c == ',':
                item = True
            elif depth == 1 and item and (c.isalnum() or c == '_'):
                word = re.match(r'\w+', text[i:]).group(0)
                if word != 'self':
                    found.add((crate, word))
                item = False
                i += len(word) - 1
            i += 1
    return found


STRING = re.compile(r'b?r(#*)"')
CHAR = re.compile(r"'(?:\\.[^']*|[^\\'])'")


def strip_rust(text):
    """(text without comments, strings): comments (line, nested block) are removed, each string literal is
    replaced by "@n@" and kept in the list, so no marker inside a comment or a string reads as code."""
    out, strings, i, n = [], [], 0, len(text)
    while i < n:
        two = text[i:i + 2]
        if two == '//':
            i = text.find('\n', i)
            i = n if i < 0 else i
        elif two == '/*':
            depth = 1
            i += 2
            while i < n and depth:
                if text.startswith('/*', i):
                    depth, i = depth + 1, i + 2
                elif text.startswith('*/', i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
            out.append(' ')
        elif STRING.match(text, i) or text[i] == '"' or text.startswith('b"', i):
            m = STRING.match(text, i)
            if m:
                end = text.find('"' + m.group(1), m.end())
                end = n if end < 0 else end
                strings.append(text[m.end():end])
                i = min(n, end + 1 + len(m.group(1)))
            else:
                i += 2 if text[i] == 'b' else 1
                j = i
                while j < n and text[j] != '"':
                    j += 2 if text[j] == '\\' else 1
                strings.append(text[i:j])
                i = j + 1
            out.append(f'"@{len(strings) - 1}@"')
        elif text[i] == "'" and CHAR.match(text, i):
            i = CHAR.match(text, i).end()
            out.append("' '")
        else:
            out.append(text[i])
            i += 1
    return ''.join(out), strings


def mod_items(text):
    """[(name, [attribute body], brace depth)] for each `mod name;` item, with its whole outer attribute list."""
    items = []
    for m in re.finditer(r'\bmod\s+(?:r#)?(\w+)\s*;', text):
        head = re.sub(r'(?:pub(?:\s*\([^)]*\))?\s*)$', '', text[:m.start()].rstrip()).rstrip()
        attrs = []
        while head.endswith(']'):
            depth, j = 0, len(head) - 1
            while j >= 0:
                depth += (head[j] == ']') - (head[j] == '[')
                if depth == 0:
                    break
                j -= 1
            if j < 1:
                break
            before = head[:j].rstrip()   # a comment between # and [ is blanked, so allow whitespace
            if not before.endswith('#'):
                break
            attrs.append(head[j + 1:-1])
            head = before[:-1].rstrip()
        prefix = text[:m.start()]
        items.append((m.group(1), attrs, prefix.count('{') - prefix.count('}')))
    return items


RAW_IDENT = re.compile(r'\br#(?=\w)')


def cfg_attr_sets_path(body):
    """True when a cfg_attr body may apply a `path` attribute (its predicate does not count)."""
    inner = body.strip()[len('cfg_attr'):].strip()
    if not (inner.startswith('(') and inner.endswith(')')):
        return True   # unknown shape: fail safe
    parts, depth, cur = [], 0, ''
    for ch in inner[1:-1]:
        depth += (ch == '(') - (ch == ')')
        if ch == ',' and depth == 0:
            parts.append(cur)
            cur = ''
        else:
            cur += ch
    parts.append(cur)
    for part in parts[1:]:
        word = re.match(r'\s*(\w+)', part)
        if word is None or word.group(1) == 'cfg_attr':
            if re.search(r'\bpath\b', part):
                return True
        elif word.group(1) == 'path':
            return True
    return False


def path_values(attrs, strings):
    """Each path attribute of a module as its string, or None where it cannot be read."""
    paths = []
    for body in attrs:
        body = RAW_IDENT.sub('', body)   # `r#path` names the same attribute as `path`
        word = re.match(r'\s*(\w+)', body)
        if word and word.group(1) == 'path':
            m = re.fullmatch(r'\s*path\s*=\s*"@(\d+)@"\s*', body)
            paths.append(strings[int(m.group(1))] if m else None)
        elif word and word.group(1) == 'cfg_attr' and cfg_attr_sets_path(body):
            paths.append(None)
    return paths


def alias_targets(ctx, src_files):
    """Source files that some other file reaches through a #[path] attribute."""
    targets = set()
    for f in src_files:
        text, strings = strip_rust(ctx.read(os.path.join(ctx.root, f)) or '')
        for _, attrs, _ in mod_items(text):
            for value in path_values(attrs, strings):
                if value is not None:
                    targets.add(os.path.normpath(os.path.join(os.path.dirname(f), value)))
    return targets


def alias_errors(ctx, f, src_files, pillars, targets=()):
    """Errors for `#[path]` modules of source file f whose tests the generated filter would not select."""
    errors = []
    text, strings = strip_rust(ctx.read(os.path.join(ctx.root, f)) or '')
    package = next((n for n, d in ctx.dirs.items() if f.startswith(d + '/src/')), None)
    top_of_file = os.path.basename(f) in ('lib.rs', 'main.rs')
    top_of_file_bin = os.path.basename(f) == 'main.rs'   # a bin target: the lib filter (kind(=lib)) never selects it
    for name, attrs, depth in mod_items(text):
        paths = path_values(attrs, strings)
        if not paths:
            continue
        if paths[0] is None or len(paths) > 1 or depth or f in targets:
            errors.append(f'{f}: cannot compute which tests `mod {name}` with a #[path] attribute runs '
                          '(a cfg_attr path, several path attributes, a declaration inside a block, or a file '
                          'that is itself reached through #[path]); declare it as a plain `mod`')
            continue
        target = os.path.normpath(os.path.join(os.path.dirname(f), paths[0]))
        if target not in src_files or not ctx.test_attr.search(ctx.read(os.path.join(ctx.root, target)) or ''):
            continue
        top = name if top_of_file else lib_top_module(f)
        owners = path_owners(ctx, target)
        if SHARED in owners:
            continue   # a full run covers it
        for owner in sorted(owners):
            p = pillars.get(owner, {})
            if package in p.get('packages', []) or (package == 'katwork' and not top_of_file_bin and top in p.get('lib_modules', [])):
                continue
            errors.append(f'{f} declares #[path = "{paths[0]}"] into src, so tests of {target} run as `{top}::` '
                          f'but pillar {owner} filters on {", ".join(p.get("lib_modules", [])) or "no lib module"}; '
                          'declare it as a plain `mod` or list the module')
    return errors


def check(ctx):
    errors, cfg = [], ctx.cfg
    pillars = ctx.pillars
    crate_of = {n.replace('-', '_'): n for n in ctx.members}
    # config references
    for n, p in pillars.items():
        for target in p.get('pulls', []):
            if target not in pillars:
                errors.append(f'pillar.{n}.pulls names unknown pillar {target}')
        for pkg in p.get('packages', []):
            if pkg not in ctx.members:
                errors.append(f'pillar.{n}.packages names unknown package {pkg}')
    for label, entries in [('full', ctx.bin_full)] + [(n, ctx.bin_pillar[n]) for n in pillars]:
        for pkg, rx, entry in entries:
            if not any(package == pkg and rx.match(t['name']) for package, t in ctx.tests):
                errors.append(f'{label}: binary pattern {entry} matches no test target')
    for label, p in [('full', cfg.get('full', {}))] + list(pillars.items()):
        for entry in p.get('binaries', []):
            if '/' not in entry:
                errors.append(f'{label}: binary entry {entry!r} is not package/name')
    # smoke tests exist
    for term in cfg.get('smoke', {}).get('tests', []):
        m = re.fullmatch(r'package\(=([\w-]+)\) & binary\(=(\w+)\)', term)
        if not m:
            errors.append(f'smoke test {term!r} is not `package(=P) & binary(=B)`')
        elif not any(package == m.group(1) and t['name'] == m.group(2) for package, t in ctx.tests):
            errors.append(f'smoke test {term!r} names a binary that does not exist: {m.group(2)}')
    # job names against ci.yml
    ci = os.path.join(ctx.root, '.github/workflows/ci.yml')
    if os.path.isfile(ci):
        jobs = set(re.findall(r'^  ([\w-]+):\s*$', open(ci).read().split('\njobs:\n', 1)[-1], re.M))
        listed = set(cfg.get('smoke', {}).get('jobs', [])) | set(cfg.get('full', {}).get('jobs', []))
        for p in pillars.values():
            listed |= set(p.get('jobs', []))
        for j in sorted(listed - jobs):
            errors.append(f'job {j} is not a job of ci.yml')
    # each test target maps to exactly one pillar (or the full list)
    for package, t in ctx.tests:
        owners = target_owners(ctx, package, t['name'])
        if len(owners) != 1:
            errors.append(f"test target {package}/{t['name']} maps to {len(owners)} pillars "
                          f"({', '.join(sorted(owners)) or 'none'}); it must map to exactly 1")
    # each source file and each lib test module
    src_files = []
    for package in sorted(ctx.members):
        base = os.path.join(ctx.root, ctx.dirs[package], 'src')
        for here, _, names in os.walk(base):
            src_files += [os.path.relpath(os.path.join(here, n), ctx.root) for n in sorted(names) if n.endswith('.rs')]
    owner_of = {}
    for f in sorted(src_files):
        owners = path_owners(ctx, f)
        owner_of[f] = owners
        if len(owners) != 1:
            errors.append(f"source file {f} maps to {len(owners)} pillars ({', '.join(sorted(owners)) or 'none'}); "
                          'it must map to exactly 1')
    listed_mods = {}
    for n, p in pillars.items():
        for mod in p.get('lib_modules', []):
            listed_mods.setdefault(mod, []).append(n)
            base = os.path.join(ctx.root, ctx.dirs.get('katwork', 'crates/katwork'), 'src', mod)
            if not (os.path.isdir(base) or os.path.isfile(base + '.rs')):
                errors.append(f'pillar.{n}.lib_modules names {mod}, which is not a module of the katwork lib')
    for f in sorted(src_files):
        if not f.startswith(ctx.dirs.get('katwork', 'crates/katwork') + '/src/'):
            continue
        if not ctx.test_attr.search(ctx.read(os.path.join(ctx.root, f)) or ''):
            continue
        mod = lib_top_module(f)
        if owner_of[f] == {SHARED}:
            continue
        if len(owner_of[f]) == 1 and listed_mods.get(mod) != list(owner_of[f]):
            errors.append(f"lib test module {mod}:: (file {f}) is owned by {', '.join(sorted(owner_of[f]))} "
                          f"but listed in lib_modules of {', '.join(listed_mods.get(mod, [])) or 'no pillar'}")
    # a #[path] module into src: its tests get the declared name, which only the owning pillar's filter may miss
    targets = alias_targets(ctx, src_files)
    for f in sorted(src_files):
        errors += alias_errors(ctx, f, src_files, pillars, targets)
    # import edges: a pillar's tests or sources use a module another pillar owns
    crates = set(crate_of)
    users = []
    for f in src_files:
        crate = os.path.relpath(f, 'crates').split('/')[0]
        users.append((f, crate.replace('-', '_'), owner_of[f] - {SHARED}, os.path.join(ctx.root, f)))
    for package, t in ctx.tests:
        owners = target_owners(ctx, package, t['name']) - {SHARED}
        for file in ctx.closure(t['src_path']):
            users.append((os.path.relpath(file, ctx.root), package.replace('-', '_'), owners, file))
    needed = {}
    for f, crate, using, abspath in users:
        if not using or not abspath.endswith('.rs'):
            continue
        for used_crate, mod in used_modules(ctx.read(abspath) or '', crates, crate):
            if used_crate not in crate_of:
                continue
            d = ctx.dirs[crate_of[used_crate]]
            cands = [f'{d}/src/{mod}.rs', f'{d}/src/{mod}/mod.rs', f'{d}/src/lib.rs']
            cand = next((c for c in cands if os.path.isfile(os.path.join(ctx.root, c))), cands[-1])
            for a in path_owners(ctx, cand) - {SHARED}:
                for b in using:
                    if a != b:
                        needed.setdefault((a, b), f'{f} uses {used_crate}::{mod}')
    for (a, b), why in sorted(needed.items()):
        if b not in closure_of(ctx, pillars.get(a, {}).get('pulls', [])) | {a}:
            errors.append(f"pillar {b} uses pillar {a} ({why}), so [pillar.{a}] needs pulls = [\"{b}\", ...]")
    return errors


def local_commands(result):
    run = 'cargo nextest run --workspace --locked'
    if not result['full']:
        run += f" -E '{result['filterset']}'"
    commands = [run]
    if 'smoke-fixtures' in result['steps']:
        commands.append('cargo test -p katwork --locked --features smoke-fixtures --test smoke_fixtures')
    if 'doctests' in result['steps']:
        commands.append('cargo test --workspace --locked --doc')
    return commands


def git(*args, root):
    return subprocess.run(['git', '-C', root, *args], check=True, capture_output=True, text=True).stdout


def git_paths(*args, root):
    """Names from NUL-delimited git output, read as bytes: a path need not be UTF-8."""
    out = subprocess.run(['git', '-C', root, *args], check=True, capture_output=True).stdout
    return [os.fsdecode(name) for name in out.split(b'\0')]


def load(root):
    cfg = parse_config(open(os.path.join(root, 'ci/pillars.toml')).read())
    if os.environ.get('METADATA_FILE'):
        meta = json.load(open(os.environ['METADATA_FILE']))
    else:
        meta = json.loads(subprocess.run(['cargo', 'metadata', '--no-deps', '--format-version', '1', '--locked'],
                                         check=True, capture_output=True, text=True, cwd=root).stdout)
    return build_context(root, meta, cfg)


def main(argv):
    root = os.path.realpath(os.environ.get('ROOT', os.path.dirname(HERE)))
    if argv == ['--self-test']:
        return self_test()
    if not argv or argv[0] not in ('plan', 'which', 'local', 'check'):
        sys.exit(__doc__)
    cmd, rest = argv[0], argv[1:]
    labels, event, files, pos, i = [], '', None, [], 0
    while i < len(rest):
        if rest[i] == '--label' and i + 1 < len(rest):
            labels.append(rest[i + 1])
            i += 2
        elif rest[i] == '--event' and i + 1 < len(rest):
            event = rest[i + 1]
            i += 2
        elif rest[i] == '--files' and i + 1 < len(rest):
            files = rest[i + 1]
            i += 2
        else:
            pos.append(rest[i])
            i += 1
    ctx = load(root)
    if cmd == 'check':
        errors = check(ctx)
        for e in errors:
            print('pillars check: ' + e, file=sys.stderr)
        if errors:
            sys.exit(1)
        print('pillars check ok')
    elif cmd == 'which':
        for p in pos:
            print(f'{p}\t{which(ctx, p)}')
    elif cmd == 'plan':
        if files is not None:
            paths = (sys.stdin if files == '-' else open(files)).read().split('\n')
        elif len(pos) == 2:
            paths = git_paths('diff', '--no-renames', '--name-only', '-z', pos[0], pos[1], root=root)
        else:
            sys.exit(__doc__)
        print(json.dumps(plan(ctx, paths, labels, event), indent=2))
    elif cmd == 'local':
        if len(pos) != 1:
            sys.exit(__doc__)
        base = git('merge-base', pos[0], 'HEAD', root=root).strip()
        paths = git_paths('diff', '--no-renames', '--name-only', '-z', base, root=root) + \
            git_paths('ls-files', '--others', '--exclude-standard', '-z', root=root)
        result = plan(ctx, paths, labels, event)
        print('# needs DATABASE_URL (scripts/test-db.sh start); reasons: ' + '; '.join(result['reasons']), file=sys.stderr)
        print('\n'.join(local_commands(result)))


CASES = [
    {'name': 'fail safe: a path that matches nothing means a full run', 'op': 'plan',
     'paths': ['mystery/blob.bin'],
     'want': {'full': True, 'reasons_has': ['mystery/blob.bin'], 'jobs_has': ['test-under-load', 'e2e']}},
    {'name': 'fail safe: a manifest of a crate no pillar owns means a full run', 'op': 'plan',
     'paths': ['crates/katwork/Cargo.toml'],
     'want': {'full': True}},
    {'name': 'a changed test file selects its own binary pillar', 'op': 'plan',
     'paths': ['crates/katwork/tests/docs_a.rs'],
     'want': {'full': False, 'direct': ['docs'], 'filter_has': ['binary(/^(docs_.*)$/)'],
              'jobs_lacks': ['test-under-load', 'e2e']}},
    {'name': 'a file a test binary pulls in with mod selects that binary pillar', 'op': 'plan',
     'paths': ['crates/katwork/tests/docs_a/sub.rs'],
     'want': {'full': False, 'direct': ['docs']}},
    {'name': 'a data file in a binary own folder selects that binary pillar', 'op': 'plan',
     'paths': ['crates/katwork/tests/agent_a/data.json'],
     'want': {'full': False, 'direct': ['agent']}},
    {'name': 'a changed test of a shared-core binary runs that binary only', 'op': 'plan',
     'paths': ['crates/katwork/tests/schema.rs'],
     'want': {'full': False, 'direct': [], 'filter_has': ['package(=katwork) & binary(=schema)']}},
    {'name': 'a change under crates/katwork/src also runs the server package', 'op': 'plan',
     'toml': [('pulls = ["server"]\n', '')],
     'paths': ['crates/katwork/src/agent/mod.rs'],
     'want': {'full': False, 'direct': ['agent'], 'filter_has': ['package(=katwork-server)'],
              'pillars_lacks': ['server']}},
    {'name': 'a change outside crates/katwork/src does not run the server package', 'op': 'plan',
     'toml': [('pulls = ["server"]\n', '')],
     'paths': ['crates/katwork/tests/agent_a.rs'],
     'want': {'full': False, 'direct': ['agent'], 'filter_lacks': ['package(=katwork-server)']}},
    {'name': 'thai pulls docs', 'op': 'plan',
     'paths': ['crates/katwork-thai/src/lib.rs'],
     'want': {'full': False, 'direct': ['thai'], 'pillars_has': ['docs'], 'filter_has': ['binary(/^(docs_.*)$/)']}},
    {'name': 'pulls are followed through a chain', 'op': 'plan',
     'paths': ['crates/katwork-thai/src/lib.rs'],
     'want': {'pillars_has': ['thai', 'docs', 'agent', 'server']}},
    {'name': 'the same binary name in two packages is always package-qualified', 'op': 'plan',
     'paths': ['crates/katwork/tests/events.rs', 'crates/katwork-server/tests/events.rs'],
     'want': {'full': False, 'qualified': True,
              'filter_has': ['package(=katwork) & binary(/^(agent_a|events)$/)', 'package(=katwork-server)']}},
    {'name': 'a docs-only change runs the smoke set and no pillar', 'op': 'plan',
     'paths': ['README.md', 'scripts/anything.sh'],
     'want': {'full': False, 'direct': [], 'pillars': [], 'filter_exact': 'package(=katwork) & binary(=schema)',
              'jobs_has': ['fmt', 'test'], 'jobs_lacks': ['test-under-load', 'e2e']}},
    {'name': 'a pillar job runs only when its pillar is hit directly', 'op': 'plan',
     'paths': ['crates/katwork-server/src/lib.rs'],
     'want': {'direct': ['server'], 'jobs_has': ['e2e']}},
    {'name': 'a pulled pillar does not bring its job', 'op': 'plan',
     'paths': ['crates/katwork-thai/src/lib.rs'],
     'want': {'pillars_has': ['server'], 'jobs_lacks': ['e2e']}},
    {'name': 'a full path means a full run', 'op': 'plan',
     'paths': ['Cargo.lock'],
     'want': {'full': True, 'filter_exact': 'all()', 'jobs_has': ['test-under-load', 'e2e', 'fmt']}},
    {'name': 'the full-ci label means a full run', 'op': 'plan', 'labels': ['full-ci'],
     'paths': ['README.md'],
     'want': {'full': True, 'reasons_has': ['full-ci']}},
    {'name': 'a schedule event means a full run', 'op': 'plan', 'event': 'schedule',
     'paths': [],
     'want': {'full': True, 'reasons_has': ['schedule']}},
    {'name': 'a tests/support change means a full run', 'op': 'plan',
     'paths': ['crates/katwork/tests/support/mod.rs'],
     'want': {'full': True}},
    {'name': 'which names the owner of each kind of path', 'op': 'which',
     'paths': ['crates/katwork/src/docs/mod.rs', 'crates/katwork/src/db.rs', 'Cargo.lock', 'README.md',
               'mystery/blob.bin', 'crates/katwork/tests/docs_a.rs'],
     'want': {'which': ['docs', 'shared-core', 'full', 'smoke', 'none', 'docs']}},
    {'name': 'a path with surrounding spaces is kept verbatim and matches no rule, so the run is full', 'op': 'plan',
     'paths': [' README.md '],
     'want': {'full': True, 'reasons_has': ['matches no pillar']}},
    {'name': 'a whitespace-only path is not discarded', 'op': 'plan',
     'paths': ['  '],
     'want': {'full': True}},
    {'name': 'a file a pillar owns beats the Markdown smoke rule (docs fixture manifest)', 'op': 'plan', 'real': True,
     'paths': ['crates/katwork/tests/fixtures/docs/MANIFEST.md'],
     'want': {'full': False, 'direct': ['docs']}},
    {'name': 'which agrees: an owned Markdown file belongs to its pillar', 'op': 'which', 'real': True,
     'paths': ['crates/katwork/tests/fixtures/docs/MANIFEST.md'],
     'want': {'which': ['docs']}},
    {'name': 'a change to scripts/init-env.sh runs both Compose jobs (full run)', 'op': 'plan', 'real': True,
     'paths': ['scripts/init-env.sh'],
     'want': {'full': True, 'jobs_has': ['e2e', 'upgrade_from_previous_release']}},
    {'name': 'a change to .env.example runs both Compose jobs (full run)', 'op': 'plan', 'real': True,
     'paths': ['.env.example'],
     'want': {'full': True, 'jobs_has': ['e2e', 'upgrade_from_previous_release']}},
    {'name': 'git-backed plan: a non-UTF-8 path gives a full run, not a crash', 'op': 'cli', 'run': 'plan',
     'git_files': {'non-utf8-\udcff.bin': 'x'},
     'want': {'full': True, 'reasons_has': ['matches no pillar']}},
    {'name': 'git-backed plan: a name that is README.md plus a newline is not a Markdown file', 'op': 'cli', 'run': 'plan',
     'git_files': {'README.md\n': 'x'},
     'want': {'full': True}},
    {'name': 'git-backed local: an untracked non-UTF-8 path gives a full run, not a crash', 'op': 'cli', 'run': 'local',
     'untracked': {'non-utf8-\udcff.bin': 'x'},
     'want': {'first_command': 'cargo nextest run --workspace --locked'}},
    {'name': 'a change to scripts/smoke.sh runs the e2e job', 'op': 'plan', 'real': True,
     'paths': ['scripts/smoke.sh'],
     'want': {'jobs_has': ['e2e']}},
    {'name': 'check fails on an aliased lib module with tests (path attribute into src)', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[path = "docs/check.rs"]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['docs/check.rs', 'path']}},
    {'name': 'check passes when the aliased module name is one the owning pillar filters on', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\n'
                                            '#[path = "docs/check.rs"]\nmod docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'clean': True}},
    {'name': 'check fails when cfg(test) sits between path and mod of an alias', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[path = "docs/check.rs"]\n#[cfg(test)]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['docs/check.rs', 'path']}},
    {'name': 'check ignores a path example inside a nested block comment or a string', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '/* outer /* inner */ #[path = "docs/check.rs"] mod renamed_docs; */\n'
                                            '// #[path = "docs/check.rs"] mod renamed_docs;\n'
                                            'const S: &str = "#[path = \\"docs/check.rs\\"] mod renamed_docs;";\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'clean': True}},
    {'name': 'check fails safe when a cfg_attr path hides the alias', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[cfg_attr(unix, path = "docs/check.rs")]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['cannot compute', 'lib.rs']}},
    {'name': 'check fails on an aliased lib module declared with a raw identifier', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[path = "docs/check.rs"]\nmod r#renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['docs/check.rs', 'path']}},
    {'name': 'check fails on a path attribute written with a raw identifier', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[r#path = \"docs/check.rs\"]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['docs/check.rs', 'path']}},
    {'name': 'check fails safe on a cfg_attr path written with a raw identifier', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[cfg_attr(unix, r#path = \"docs/check.rs\")]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['cannot compute', 'lib.rs']}},
    {'name': 'check fails safe on a raw cfg_attr identifier', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[r#cfg_attr(unix, path = \"docs/check.rs\")]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['cannot compute', 'lib.rs']}},
    {'name': 'check fails on a docs alias in a bin target, which the lib filter does not select', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n',
               'crates/katwork/src/main.rs': '#[path = "docs/check.rs"]\nmod docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'toml': [('owns = ["crates/katwork/src/docs/**"]', 'owns = ["crates/katwork/src/docs/**", "crates/katwork/src/main.rs"]')],
     'want': {'errors': ['main.rs', 'docs/check.rs']}},
    {'name': 'check fails safe on an alias nested in a file that is itself an alias target', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod db;\npub mod docs;\n'
                                            '#[path = "docs/outer.rs"]\nmod auth;\n',
               'crates/katwork/src/docs/outer.rs': '#[path = "check.rs"]\nmod inner;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['cannot compute', 'docs/outer.rs']}},
    {'name': 'check sees a path alias with a comment between # and [', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#/* c */[path = "docs/check.rs"]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['docs/check.rs', 'path']}},
    {'name': 'check fails safe on a cfg_attr path with a comment between # and [', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#/* c */[cfg_attr(unix, path = "docs/check.rs")]\nmod renamed_docs;\n',
               'crates/katwork/src/docs/check.rs': '#[test]\nfn alias_probe() {}\n'},
     'want': {'errors': ['cannot compute', 'lib.rs']}},
    {'name': 'check passes on a cfg_attr whose predicate is named path and applies no path', 'op': 'check',
     'files': {'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n'
                                            '#[cfg_attr(path, allow(dead_code))]\nmod renamed_docs;\n'},
     'want': {'clean': True}},
    {'name': 'check passes on a path attribute that points outside src', 'op': 'check',
     'files': {'crates/katwork/src/db.rs': '#[cfg(test)]\n#[path = "../tests/support/mod.rs"]\nmod support;\n'},
     'want': {'clean': True}},
    {'name': 'check passes on a mapped world', 'op': 'check',
     'want': {'clean': True}},
    {'name': 'check fails on a test file no pillar owns', 'op': 'check',
     'files': {'crates/katwork/tests/stray.rs': '#[test]\nfn t() {}\n'},
     'want': {'errors': ['katwork/stray']}},
    {'name': 'check fails on a binary two pillars own', 'op': 'check',
     'toml': [('binaries = ["katwork/docs_*"]', 'binaries = ["katwork/docs_*", "katwork/agent_a"]')],
     'want': {'errors': ['katwork/agent_a', '2']}},
    {'name': 'check fails on a lib test module no pillar lists', 'op': 'check',
     'files': {'crates/katwork/src/chat/mod.rs': '#[cfg(test)]\nmod tests {}\n'},
     'toml': [('owns = ["crates/katwork/src/agent/**"]', 'owns = ["crates/katwork/src/agent/**", "crates/katwork/src/chat/**"]')],
     'want': {'errors': ['chat']}},
    {'name': 'check fails on a source file no pillar owns', 'op': 'check',
     'files': {'crates/katwork/src/jobs/mod.rs': 'pub fn f() {}\n'},
     'want': {'errors': ['crates/katwork/src/jobs/mod.rs']}},
    {'name': 'check fails on a source file two pillars own', 'op': 'check',
     'toml': [('owns = ["crates/katwork/src/agent/**"]', 'owns = ["crates/katwork/src/agent/**", "crates/katwork/src/docs/**"]')],
     'want': {'errors': ['crates/katwork/src/docs/mod.rs', '2']}},
    {'name': 'check fails when a test imports a module and the owner does not pull its pillar', 'op': 'check',
     'toml': [('pulls = ["agent"]', 'pulls = []')],
     'want': {'errors': ['docs', 'agent', 'pulls']}},
    {'name': 'check fails when a source file imports across pillars and the owner does not pull', 'op': 'check',
     'toml': [('pulls = ["docs"]', 'pulls = []')],
     'want': {'errors': ['thai', 'docs', 'pulls']}},
    {'name': 'check accepts a pulls edge that arrives through a chain', 'op': 'check',
     'toml': [('pulls = ["server"]', 'pulls = ["docs"]'), ('pulls = ["agent"]', 'pulls = ["agent", "server"]')],
     'want': {'clean': True}},
    {'name': 'check fails on a binary pattern that matches no target', 'op': 'check',
     'toml': [('"katwork/docs_*"', '"katwork/docs_*", "katwork/gone_*"')],
     'want': {'errors': ['katwork/gone_*']}},
    {'name': 'check fails on a smoke test naming a missing binary', 'op': 'check',
     'toml': [('binary(=schema)"]\nsteps', 'binary(=nope)"]\nsteps')],
     'want': {'errors': ['nope']}},
]


def self_test():
    import json
    import os
    import pathlib
    import re
    import sys
    import tempfile
    import textwrap

    toml = textwrap.dedent('''\
        [smoke]
        tests = ["package(=katwork) & binary(=schema)"]
        steps = ["smoke-fixtures", "doctests"]
        jobs = ["fmt", "test"]

        [full]
        paths = ["Cargo.toml", "Cargo.lock", "crates/katwork/src/{lib,db}.rs", "crates/*/tests/support/**"]
        labels = ["full-ci"]
        events = ["schedule"]
        jobs = ["test-under-load"]
        binaries = ["katwork/schema"]

        [core_runs]
        paths = ["crates/katwork/src/**"]
        packages = ["katwork-server"]

        [smoke_only]
        paths = ["**/*.md", "scripts/**"]

        [pillar.docs]
        owns = ["crates/katwork/src/docs/**"]
        binaries = ["katwork/docs_*"]
        lib_modules = ["docs"]
        pulls = ["agent"]

        [pillar.agent]
        owns = ["crates/katwork/src/agent/**"]
        binaries = ["katwork/agent_a", "katwork/events"]
        lib_modules = ["agent"]
        pulls = ["server"]

        [pillar.thai]
        owns = ["crates/katwork-thai/**"]
        packages = ["katwork-thai"]
        pulls = ["docs"]

        [pillar.server]
        owns = ["crates/katwork-server/**", "crates/katwork/src/auth/**"]
        packages = ["katwork-server"]
        lib_modules = ["auth"]
        jobs = ["e2e"]
        ''')
    files = {
        'crates/katwork/src/lib.rs': 'pub mod agent;\npub mod auth;\npub mod db;\npub mod docs;\n',
        'crates/katwork/src/db.rs': '#[cfg(test)]\nmod tests {}\n',
        'crates/katwork/src/docs/mod.rs': 'use katwork_thai::normalize;\n#[cfg(test)]\nmod tests {}\n',
        'crates/katwork/src/agent/mod.rs': '#[cfg(test)]\nmod tests {}\n',
        'crates/katwork/src/auth/mod.rs': '',
        'crates/katwork/tests/docs_a.rs': 'mod sub;\n#[test]\nfn t() {}\n',
        'crates/katwork/tests/docs_a/sub.rs': '',
        'crates/katwork/tests/agent_a.rs': 'use katwork::docs::Doc;\n#[test]\nfn t() {}\n',
        'crates/katwork/tests/agent_a/data.json': '{}',
        'crates/katwork/tests/schema.rs': '#[test]\nfn t() {}\n',
        'crates/katwork/tests/events.rs': '#[test]\nfn t() {}\n',
        'crates/katwork/tests/support/mod.rs': '',
        'crates/katwork-server/src/lib.rs': 'use katwork::agent;\n',
        'crates/katwork-server/tests/health.rs': 'use katwork::auth;\n#[test]\nfn t() {}\n',
        'crates/katwork-server/tests/events.rs': '#[test]\nfn t() {}\n',
        'crates/katwork-thai/src/lib.rs': 'pub fn normalize() {}\n',
    }

    def meta_of(root):
        packages = []
        for crate in sorted(os.listdir(root / 'crates')):
            base = root / 'crates' / crate
            targets = []
            if (base / 'src/lib.rs').is_file():
                targets.append({'name': crate.replace('-', '_'), 'kind': ['lib'], 'src_path': str(base / 'src/lib.rs')})
            if (base / 'tests').is_dir():
                for entry in sorted(os.listdir(base / 'tests')):
                    src = base / 'tests' / entry
                    if src.is_file() and entry.endswith('.rs'):
                        targets.append({'name': entry[:-3], 'kind': ['test'], 'src_path': str(src)})
                    elif (src / 'main.rs').is_file():
                        targets.append({'name': entry, 'kind': ['test'], 'src_path': str(src / 'main.rs')})
            packages.append({'id': crate + ' 1', 'name': crate, 'manifest_path': str(base / 'Cargo.toml'),
                             'dependencies': [], 'targets': targets})
        return {'workspace_root': str(root), 'workspace_members': [p['id'] for p in packages], 'packages': packages}

    def plan_problems(got, want):
        flt = got['filterset']
        checks = {
            'full': lambda v: got['full'] == v,
            'direct': lambda v: got['direct'] == v,
            'pillars': lambda v: got['pillars'] == v,
            'pillars_has': lambda v: all(x in got['pillars'] for x in v),
            'pillars_lacks': lambda v: not any(x in got['pillars'] for x in v),
            'filter_exact': lambda v: flt == v,
            'filter_has': lambda v: all(x in flt for x in v),
            'filter_lacks': lambda v: not any(x in flt for x in v),
            'reasons_has': lambda v: all(any(x in r for r in got['reasons']) for x in v),
            'jobs_has': lambda v: all(x in got['jobs'] for x in v),
            'jobs_lacks': lambda v: not any(x in got['jobs'] for x in v),
            'qualified': lambda v: ('binary(' not in re.sub(r'package\(=[\w-]+\) & binary\(', '', flt)) == v,
        }
        return [f'{key} {value!r}: got {json.dumps(got)}' for key, value in want.items() if not checks[key](value)]

    def cli_problems(root, text, meta, case):
        """Run this script as CI does, over a real Git repository in `root`: plan BASE HEAD, or local BASE."""
        import subprocess
        (root / 'ci').mkdir(exist_ok=True)
        (root / 'ci/pillars.toml').write_text(text)
        meta_file = root / '.meta.json'
        meta_file.write_text(json.dumps(meta))
        env = {**os.environ, 'ROOT': str(root), 'METADATA_FILE': str(meta_file), 'HOME': str(root),
               'GIT_CONFIG_GLOBAL': os.devnull, 'GIT_CONFIG_SYSTEM': os.devnull,
               'GIT_AUTHOR_NAME': 'a', 'GIT_AUTHOR_EMAIL': 'a@example.com',
               'GIT_COMMITTER_NAME': 'a', 'GIT_COMMITTER_EMAIL': 'a@example.com'}

        def run(*argv, **kw):
            return subprocess.run(argv, cwd=root, env=env, capture_output=True, **kw)
        run('git', 'init', '-q', '-b', 'main', check=True)
        run('git', 'add', '-A', check=True)
        run('git', 'commit', '-q', '-m', 'base', check=True)
        base = run('git', 'rev-parse', 'HEAD', check=True).stdout.decode().strip()
        for name, body in {**case.get('git_files', {}), **case.get('untracked', {})}.items():
            (root / name).write_text(body)
        if case['run'] == 'plan':
            run('git', 'add', '-A', check=True)
            run('git', 'commit', '-q', '-m', 'head', check=True)
            argv = ['plan', base, 'HEAD']
        else:
            argv = ['local', base]
        done = run(sys.executable, '-I', '-B', os.path.abspath(__file__), *argv)
        if done.returncode != 0:
            return [f'exit {done.returncode}: {done.stderr.decode(errors="replace")[-300:]}']
        want = case['want']
        if case['run'] == 'plan':
            return plan_problems(json.loads(done.stdout), want)
        lines = done.stdout.decode().split('\n')
        return [] if lines[0] == want['first_command'] else [f"first command {lines[0]!r}, wanted {want['first_command']!r}"]

    failed = []
    for case in CASES:
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = pathlib.Path(tmp)
                text = toml
                if case.get('real'):
                    text = open(os.path.join(os.path.dirname(HERE), 'ci/pillars.toml')).read()
                for old, new in case.get('toml', []):
                    if old not in text:
                        raise AssertionError(f'fixture bug: {old!r} not in the world TOML')
                    text = text.replace(old, new)
                for path, body in {**files, **case.get('files', {})}.items():
                    (root / path).parent.mkdir(parents=True, exist_ok=True)
                    (root / path).write_text(body)
                meta = {'workspace_root': str(root), 'workspace_members': [], 'packages': []} if case.get('real') \
                    else meta_of(root)
                ctx = build_context(str(root), meta, parse_config(text))
                want, op, problems = case['want'], case['op'], []
                if op == 'plan':
                    got = plan(ctx, case['paths'], case.get('labels', ()), case.get('event', ''))
                    problems += plan_problems(got, want)
                elif op == 'cli':
                    problems += cli_problems(root, text, meta, case)
                elif op == 'which':
                    got = [which(ctx, p) for p in case['paths']]
                    if got != want['which']:
                        problems.append(f"which: got {got}, wanted {want['which']}")
                else:
                    got = check(ctx)
                    if want.get('clean') and got:
                        problems.append(f'wanted a clean check, got {got}')
                    for needle in want.get('errors', []):
                        if not any(needle in line for line in got):
                            problems.append(f'no error names {needle!r}: {got}')
                    if 'errors' in want and not got:
                        problems.append('wanted errors, check was clean')
        except Exception as error:
            problems = [f'{type(error).__name__}: {error}']
        for problem in problems:
            failed.append(f"{case['name']}: {problem}")
    if failed:
        print('pillars self-test FAILED:', file=sys.stderr)
        for line in failed:
            print('  ' + line, file=sys.stderr)
        sys.exit(1)
    print(f'pillars self-test ok ({len(CASES)} cases)')


if __name__ == '__main__':
    main(sys.argv[1:])
