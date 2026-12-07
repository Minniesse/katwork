#!/usr/bin/env python3
"""Plan for the test-under-load job.

  git diff --name-only BASE...HEAD | ci-load-plan.py targets   one line per target: `<package> <cargo target args>`
  ci-load-plan.py skips LISTING PACKAGE [CARGO TARGET ARGS]    full test paths to pass as `--skip P --exact`; LISTING is
                                                               the `cargo test -- --list` output of one package and
                                                               target run (for example `a --test one`)
  ci-load-plan.py --self-test

targets: only the test targets whose source files the paths change run, not the whole crate.
skips: the KNOWN DEBT tests of scripts/test-timing-allow.txt (the normal test job still runs
them). With `--exact` libtest matches whole paths, so a debt name cannot skip a longer name. A debt
entry applies only to the package and target whose source closure holds its file, so the same
libtest path in another package or target is not skipped.
Environment: METADATA_FILE replaces `cargo metadata`; ROOT replaces the repository root.
"""
import json
import os
import re
import subprocess
import sys


LIB_KINDS = {'lib', 'rlib', 'cdylib', 'dylib', 'staticlib', 'proc-macro'}
SHARED = {'Cargo.toml', 'Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml', 'deny.toml'}


MOD = re.compile(r'((?:\s*#\[[^\]]*\]\s*)*)\s*(pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;')
PATH_ATTR = re.compile(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]')
TEST_ATTR = re.compile(r'#\[(?:cfg\([^\]]*\btest\b|[\w:]*test\b)')


def read(path):
    try:
        return open(path, errors='replace').read()
    except OSError:
        return None


def closure(src):
    """{file: (reached through #[path], declared private)} for a target's source and every file
    its `mod x;` and `#[path = ".."] mod x;` declarations pull in, recursively."""
    root = os.path.normpath(src)
    found, todo = {root: (False, False)}, [root]
    while todo:
        file = todo.pop()
        text = read(file)
        if text is None:
            continue
        here = os.path.dirname(file)
        # a crate root (the target's own source) resolves `mod x;` beside it, like mod.rs
        own = here if file == root or os.path.basename(file) == 'mod.rs' else file.removesuffix('.rs')
        for attrs, public, name in MOD.findall(text):
            attr = PATH_ATTR.search(attrs)
            options = [os.path.join(here, attr.group(1))] if attr else \
                [os.path.join(own, name + '.rs'), os.path.join(own, name, 'mod.rs')]
            for option in options:
                option = os.path.normpath(option)
                if os.path.isfile(option):
                    if option not in found:
                        found[option] = (bool(attr), not public)
                        todo.append(option)
                    elif attr:
                        found[option] = (True, found[option][1])
                    break
    return found


def targets(paths, meta, root):
    """One line per package and target: `<package> <one cargo target arg>`, for the tests the paths change."""
    root = root.rstrip('/') + '/'
    members = {p['name']: p for p in meta['packages'] if p['id'] in meta['workspace_members']}
    by_dir = {os.path.dirname(p['manifest_path']).removeprefix(root): n for n, p in members.items()}
    chosen = {}

    def add(name, arg):
        chosen.setdefault(name, set()).add(arg)

    def all_tests(name):
        for t in members[name]['targets']:
            if 'test' in t['kind']:
                add(name, f'--test {t["name"]}')

    def unit_tests(name):
        for t in members[name]['targets']:
            if LIB_KINDS & set(t['kind']):
                add(name, '--lib')
            elif 'bin' in t['kind']:
                add(name, f'--bin {t["name"]}')

    closures = {}

    def includes(name, t):
        key = (name, t['name'], tuple(t['kind']))
        if key not in closures:
            closures[key] = closure(t['src_path'])
        return closures[key]

    def used_by(file, text_of, how):
        """A public support helper module that nothing calls selects nothing: the target must
        reach it through #[path] or a private `mod` (compiled in for its impls), or another
        file of the target must name it (`stem::` or `::stem`)."""
        if how[0] or how[1] or '/tests/support/' not in file:
            return True
        stem = os.path.basename(file).removesuffix('.rs')
        if stem == 'mod':
            return True
        return any(re.search(rf'\b{stem}::|::{stem}\b', text) for other, text in text_of.items() if other != file)

    for line in paths:
        path = line.strip()
        if not path:
            continue
        if path in SHARED or path.startswith('.cargo/'):
            for name in members:
                all_tests(name)
                unit_tests(name)
            continue
        parts = path.split('/')
        crate = by_dir.get('/'.join(parts[:2])) if len(parts) > 2 and parts[0] == 'crates' else None
        if crate and '/'.join(parts[2:]) in ('Cargo.toml', 'build.rs'):
            all_tests(crate)
            unit_tests(crate)
            continue
        file = os.path.normpath(os.path.join(root, path))
        text = read(file) if path.endswith('.rs') else None
        covered = False
        for name, package in members.items():
            for t in package['targets']:
                if not ({'test', 'bin'} | LIB_KINDS) & set(t['kind']):
                    continue
                files = includes(name, t)
                if file not in files:
                    continue
                covered = True
                if 'test' in t['kind']:
                    if used_by(file, {f: read(f) or '' for f in files}, files[file]):
                        add(name, f'--test {t["name"]}')
                elif text and TEST_ATTR.search(text):
                    # shortcut: any #[cfg(test)] or #[test] in a changed src file runs the crate's whole
                    # unit-test set; narrow it to the module path if that proves too slow.
                    unit_tests(name)
        if covered or not crate or not path.startswith(f'crates/{parts[1]}/tests/'):
            continue
        rel = '/'.join(parts[2:])
        # not reached by any mod declaration: a target's own folder (tests/<name>/ next to
        # tests/<name>.rs or tests/<name>/main.rs) belongs to that target; data files to all
        for t in members[crate]['targets']:
            src = t['src_path'].removeprefix(root + '/'.join(parts[:2]) + '/')
            folder = os.path.dirname(src) + '/' if os.path.basename(src) == 'main.rs' else src.removesuffix('.rs') + '/'
            if 'test' in t['kind'] and rel.startswith(folder):
                add(crate, f'--test {t["name"]}')
                break
        else:
            if not path.endswith('.rs'):
                all_tests(crate)
    # one line per target: libtest applies one skip list to every binary of an invocation, so a
    # line naming two targets would drop a debt test's namesake in the other one
    return [f'{n} {arg}' for n, a in sorted(chosen.items()) for arg in sorted(a, key=lambda x: (x != '--lib', x))]


def render(lines):
    """Nothing for an empty list: print('\\n'.join([])) would write a blank line."""
    return ''.join(line + '\n' for line in lines)


def target_files(meta, root, package, args):
    """The source files (normalised absolute paths) of the targets that `args` select in `package`:
    `--lib`, `--bin NAME`, `--test NAME`; an unknown package or target selects nothing."""
    chosen = {p['name']: p for p in meta['packages'] if p['id'] in meta['workspace_members']}.get(package)
    wanted, i = set(), 0
    while i < len(args):
        if args[i] == '--lib':
            wanted.add(('lib', None))
        elif args[i] in ('--bin', '--test') and i + 1 < len(args):
            wanted.add((args[i][2:], args[i + 1]))
            i += 1
        i += 1
    files = set()
    for t in (chosen['targets'] if chosen else []):
        if (LIB_KINDS & set(t['kind']) and ('lib', None) in wanted) or any(
                k in t['kind'] and (k, t['name']) in wanted for k in ('bin', 'test')):
            files |= set(closure(t['src_path']))
    return files


def skips(allow, root, listing=None, files=None):
    """The KNOWN DEBT tests for `--skip ... --exact`; helpers are not skipped. With a libtest
    listing (names without the `: test` suffix) the result is full test paths from it, so a debt
    name never matches a longer name or a test of another module; without one, bare names. With
    `files` (target_files), only debt entries whose file is among them count."""
    names = set()
    for raw in open(allow, errors='replace').read().split('\n'):
        if not raw.strip() or raw.startswith('#') or '\t' not in raw:
            continue
        key, reason = raw.split('\t', 1)
        if 'KNOWN DEBT' not in reason or '::' not in key:
            continue
        path, rest = key.split('::', 1)
        name = rest.split(':', 1)[0]
        file = os.path.join(root, path)
        if name == '-' or not os.path.isfile(file):
            continue
        if files is not None and os.path.normpath(file) not in files:
            continue
        m = re.search(r'((?:[ \t]*#\[[^\]]*\][ \t]*\n)+)[ \t]*(?:pub(?:\([^)]*\))? +)?(?:async +)?fn +'
                      + re.escape(name) + r'\b', open(file, errors='replace').read())
        if m and re.search(r'#\[[\w:]*test\b', m.group(1)):
            if listing is None:
                names.add(name)
                continue
            # the exact libtest paths: last segment is the name; the modules above it come from
            # the file's path (a file stem or directory) or are an inline `tests` module
            known = set(re.split(r'[/.]', path)) | {'tests'}
            names |= {full for full in listing
                      if full.rsplit('::', 1)[-1] == name and set(full.split('::')[:-1]) <= known}
        else:
            print(f'not skipped (not a test fn): {path}::{name}', file=sys.stderr)
    return sorted(names)


def self_test():
    import json
    import os
    import pathlib
    import tempfile
    failed = []
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        for f, body in {
            'crates/a/src/lib.rs': '#[cfg(test)]\nmod t {}\n',
            'crates/a/src/plain.rs': 'pub fn f() {}\n',
            'crates/a/tests/one.rs': 'mod sub;\nmod support;\nuse support::locks as gate;\nfn t() { gate::wait(); }\n',
            'crates/a/tests/one/sub.rs': '',
            'crates/a/tests/two.rs': 'mod support;\n#[test]\nfn dup() {}\n',
            'crates/a/tests/support/mod.rs': 'pub mod locks;\npub mod cancel;\nmod legacy;\npub use legacy::Fixture;\n',
            'crates/a/tests/support/locks.rs': '',
            'crates/a/tests/support/cancel.rs': '',
            'crates/a/tests/support/legacy.rs': '',
            'crates/a/tests/shared.rs': 'fn shared() {}\n#[test]\nfn t() {}\n',
            'crates/b/src/main.rs': '#[test]\nfn t() {}\n',
            'crates/b/tests/solo/main.rs': '#[path = "../../../a/tests/shared.rs"]\nmod shared;\n',
            'crates/b/tests/solo/helper.rs': '',
            'crates/b/tests/two.rs': '#[test]\nfn dup() {}\n',
            'crates/c/src/lib.rs': '',
            'tests_file.rs': (
                '#[sqlx::test(migrations = "./migrations")]\nasync fn slow_one(pool: P) {}\n'
                '#[test]\n#[ignore]\nfn slow_two() {}\n'
                'fn helper_not_a_test() {}\n'),
        }.items():
            path = root / f
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body)

        def pkg(name, kinds):
            return {'id': f'{name} 1', 'name': name, 'manifest_path': f'{root}/crates/{name}/Cargo.toml',
                    'dependencies': [], 'targets': [
                        {'name': n, 'kind': [k], 'src_path': f'{root}/crates/{name}/{src}'}
                        for n, k, src in kinds]}
        meta = {'workspace_root': str(root), 'workspace_members': ['a 1', 'b 1', 'c 1'], 'packages': [
            pkg('a', [('a', 'lib', 'src/lib.rs'), ('one', 'test', 'tests/one.rs'),
                      ('two', 'test', 'tests/two.rs')]),
            pkg('b', [('b', 'bin', 'src/main.rs'), ('solo', 'test', 'tests/solo/main.rs'),
                      ('two', 'test', 'tests/two.rs')]),
            pkg('c', [('c', 'lib', 'src/lib.rs')])]}

        def want(paths, expected):
            got = targets(paths, meta, str(root))
            if got != expected:
                failed.append(f'{paths}: got {got}, wanted {expected}')
        want(['crates/a/tests/two.rs'], ['a --test two'])
        want(['crates/a/tests/one/sub.rs'], ['a --test one'])
        want(['crates/a/tests/one.rs', 'crates/a/tests/two.rs'], ['a --test one', 'a --test two'])
        want(['crates/a/tests/support/mod.rs'], ['a --test one', 'a --test two'])
        want(['crates/a/tests/support/locks.rs'], ['a --test one'])
        want(['crates/a/tests/support/cancel.rs'], [])
        # reached through a private `mod legacy;` and a re-export
        want(['crates/a/tests/support/legacy.rs'], ['a --test one', 'a --test two'])
        # reached from another crate through #[path]
        want(['crates/a/tests/shared.rs'], ['b --test solo'])
        # an empty list prints nothing, not a blank line
        if render([]) != '' or render(['a x']) != 'a x\n':
            failed.append(f'render: got {render([])!r} and {render(["a x"])!r}')
        want(['crates/a/src/lib.rs'], ['a --lib'])
        want(['crates/a/src/plain.rs'], [])
        want(['crates/a/src/gone.rs'], [])
        want(['crates/b/src/main.rs'], ['b --bin b'])
        want(['crates/b/tests/solo/helper.rs'], ['b --test solo'])
        want(['crates/c/src/lib.rs', 'README.md', 'scripts/x.sh', 'web/a.ts'], [])
        want(['crates/c/Cargo.toml'], ['c --lib'])
        want(['Cargo.lock'], ['a --lib', 'a --test one', 'a --test two', 'b --bin b', 'b --test solo',
                        'b --test two', 'c --lib'])
        want(['crates/gone/tests/x.rs'], [])
        allow = root / 'allow.txt'
        allow.write_text(
            '# comment\n'
            'tests_file.rs::slow_one:Duration::from_secs(1)\tKNOWN DEBT: x\n'
            'tests_file.rs::slow_two:+ interval \'1 second\'\tKNOWN DEBT: x\n'
            'tests_file.rs::helper_not_a_test:Duration::from_secs(1)\tKNOWN DEBT: x\n'
            'tests_file.rs::fine:Duration::from_secs(1)\tshort pause between polls\n'
            'tests_file.rs::slow_one:load-only\tKNOWN DEBT (load only): y\n'
            'tests_file.rs::-:Duration::from_secs(1)\tKNOWN DEBT: top level\n')
        # the libtest listing of the run: exact full paths, never a longer or foreign name
        listing = ['slow_one', 'slow_one_after_retry', 'sub::slow_one', 'tests::slow_two', 'other::tests::slow_two']
        got = skips(str(allow), str(root), listing)
        if got != ['slow_one', 'tests::slow_two']:
            failed.append(f'skips: got {got}, wanted exact paths')
        # a debt entry belongs to the package and target that compile its file: the same libtest
        # path listed by another package or target is not skipped
        keyed = root / 'keyed.txt'
        keyed.write_text('crates/a/tests/two.rs::dup:Duration::from_secs(1)\tKNOWN DEBT: x\n')
        for package, args, expected in [('a', ['--test', 'two'], ['dup']), ('a', ['--test', 'one'], []),
                                        ('a', ['--lib'], []), ('b', ['--test', 'solo'], []),
                                        ('b', ['--bin', 'b'], [])]:
            got = skips(str(keyed), str(root), ['dup'], target_files(meta, str(root), package, args))
            if got != expected:
                failed.append(f'skips for {package} {args}: got {got}, wanted {expected}')
        # the package key alone: package b has a target `two` with the same `dup` test, and only
        # package a's file carries the debt
        got = skips(str(keyed), str(root), ['dup'], target_files(meta, str(root), 'b', ['--test', 'two']))
        if got != []:
            failed.append(f"skips for b --test two: got {got}, wanted []")
        # each plan line is one target, so one skip list never spans two test binaries
        plan = targets(['Cargo.lock'], meta, str(root))
        for line in plan:
            package, *args = line.split()
            got = skips(str(keyed), str(root), ['dup'], target_files(meta, str(root), package, args))
            if got != (['dup'] if line == 'a --test two' else []):
                failed.append(f'plan line {line!r}: got skips {got}')
        if any(line.count('--') > 1 for line in plan):
            failed.append(f'a plan line names several targets: {plan}')
    if failed:
        print('ci-load-plan self-test FAILED:', file=sys.stderr)
        for f in failed:
            print('  ' + f, file=sys.stderr)
        sys.exit(1)
    print('ci-load-plan self-test ok')


if __name__ == '__main__':
    here = os.path.dirname(os.path.abspath(__file__))
    if sys.argv[1:] == ['--self-test']:
        self_test()
    elif sys.argv[1:] == ['targets']:
        if os.environ.get('METADATA_FILE'):
            meta = json.load(open(os.environ['METADATA_FILE']))
        else:
            meta = json.loads(subprocess.run(['cargo', 'metadata', '--no-deps', '--format-version', '1', '--locked'],
                                             check=True, capture_output=True, text=True).stdout)
        sys.stdout.write(render(targets(sys.stdin.read().split('\n'), meta, meta['workspace_root'])))
    elif sys.argv[1:2] == ['skips'] and len(sys.argv) >= 4:
        if os.environ.get('METADATA_FILE'):
            meta = json.load(open(os.environ['METADATA_FILE']))
        else:
            meta = json.loads(subprocess.run(['cargo', 'metadata', '--no-deps', '--format-version', '1', '--locked'],
                                             check=True, capture_output=True, text=True).stdout)
        root = os.environ.get('ROOT', os.path.dirname(here))
        files = target_files(meta, root, sys.argv[3], sys.argv[4:])
        names = [line.removesuffix(': test') for line in open(sys.argv[2]).read().split('\n') if line.endswith(': test')]
        sys.stdout.write(render(skips(os.path.join(here, 'test-timing-allow.txt'), root, names, files)))
    else:
        sys.exit(__doc__)
