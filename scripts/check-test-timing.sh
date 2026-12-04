#!/usr/bin/env bash
# Fails on new timing-sensitive test code. Such tests pass on an idle host and fail on a busy
# shared runner. Fix a hit by waiting on the condition (a notify, a row, a lock waiter)
# instead of a clock, by pausing tokio's clock and calling advance(), or by bounding work with
# a counter or CPU time instead of wall time.
#
# A hit is, in test code:
#   - a Duration::from_millis/secs/micros/nanos/secs_f32/secs_f64/new or Duration::ZERO whose
#     value is 2 s or less, or whose argument cannot be resolved to a number (a named const or
#     `let` holding a literal is resolved; a function parameter or a field is not);
#   - an elapsed() compared with a bound: directly, after .as_*(), across lines, inside an
#     assert macro, or through a name bound from elapsed() and compared later.
#   - a SQL `+ interval '<n> seconds'` (or milliseconds) of 2 s or less: a lease or deadline set that
#     close fails when the test is delayed past it before it reaches the check.
# Operands of advance( are skipped: they move a paused virtual clock and wait for nothing.
#
# Test code is every file under a tests/ directory of crates/, and every item gated by
# #[cfg(...test...)] or marked #[test]-like in other files (a `mod x;` item pulls in its file).
# Comments and string literals are ignored.
#
# Known hits live in scripts/test-timing-allow.txt, one per line:
#   <path>::<enclosing fn, or - outside a fn>:<the matched code, whitespace collapsed><TAB><reason>
# An entry covers one occurrence in that fn, so a copied line, a reworded one or the same line
# in another test is a new hit. An entry that matches nothing fails the check, so the list
# shrinks when debt is paid. A `<path>::<fn>:load-only` entry names a test that fails under CPU
# load with no timing hit to flag; it is never matched or reported unused (scripts/ci-load-plan.py
# skips it in the load job). Entries are reviewed like code: a reason is required.
#
# shortcut: a Duration derived by arithmetic from a named Duration (LIMIT / 10) and a value
# returned by a function are not resolved; upgrade to a syn-based scan if they show up.
#
# Usage: scripts/check-test-timing.sh [--self-test | --print-hits]
# Environment (for the self-test): TIMING_ROOT (default: the repository root),
# TIMING_ALLOW (default: scripts/test-timing-allow.txt).
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export TIMING_ROOT=${TIMING_ROOT:-$(cd "$here/.." && pwd)}
export TIMING_ALLOW=${TIMING_ALLOW:-$here/test-timing-allow.txt}
export TIMING_MODE=${1:-}
exec python3 -I - <<'PY'
import os, re, sys, tempfile, pathlib

UNIT = {'from_millis': 1e-3, 'from_secs': 1.0, 'from_micros': 1e-6, 'from_nanos': 1e-9,
        'from_secs_f32': 1.0, 'from_secs_f64': 1.0}
CUTOFF = 2.0
DUR = re.compile(r'\bDuration::(from_millis|from_secs_f32|from_secs_f64|from_secs|from_micros'
                 r'|from_nanos|new)\s*\(')
ZERO = re.compile(r'\bDuration::ZERO\b')
AHEAD = re.compile(r"\+\s*interval\s*'\s*(\d+(?:\.\d+)?)\s*(milliseconds?|ms|seconds?|secs?|s)\s*'", re.I)
ADVANCE = re.compile(r'\badvance(?:_by)?\s*\(')
CMP = r'(?:<=|>=|==|!=|<|>)'
E_DIRECT = re.compile(r'\belapsed\(\)(?:\s*\.\s*(?:as_\w+|subsec_\w+)\(\s*\))?\s*' + CMP + r'(?![>=])')
E_BEFORE = re.compile(r'(?<=\s)' + CMP + r'(?=\s)[^;{}]{0,200}?\belapsed\(\)')
E_BIND = re.compile(r'\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=;]+)?=\s*[^;]*?\belapsed\(\)[^;]*;')
E_MACRO = re.compile(r'\bassert(?:_eq|_ne|_matches)?!\s*\(')
BIND = re.compile(r'\b(?:const|static|let(?:\s+mut)?)\s+(\w+)\s*(?::[^=;]+)?=\s*([^;]+);')
TEST_ATTR = re.compile(r'#!?\[\s*(?:cfg\s*\(([^\]]*)\)|((?:\w+::)*test)\b[^\]]*)\s*\]')
FN = re.compile(r'\bfn\s+(\w+)')


def strip(src):
    """Blank comments, string and char literals, keeping every newline and offset."""
    out = list(src)
    n, i = len(src), 0

    def blank(a, b):
        for k in range(a, b):
            if out[k] != '\n':
                out[k] = ' '

    while i < n:
        c = src[i]
        if src.startswith('//', i):
            j = src.find('\n', i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif src.startswith('/*', i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith('/*', j):
                    depth += 1
                    j += 2
                elif src.startswith('*/', j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c == 'r' and re.match(r'r#*"', src[i:i + 40]) and not (i and (src[i - 1].isalnum() or src[i - 1] == '_')):
            hashes = len(re.match(r'r(#*)"', src[i:i + 40]).group(1))
            end = src.find('"' + '#' * hashes, i + 2 + hashes)
            end = n if end < 0 else end + 1 + hashes
            blank(i, end)
            i = end
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == '\\' else 1
            blank(i, min(j + 1, n))
            i = j + 1
        elif c == "'":
            m = re.match(r"'(?:\\.[^']*|[^'\\])'", src[i:i + 12])
            if m:
                blank(i, i + m.end())
                i += m.end()
            else:
                i += 1
        else:
            i += 1
    return ''.join(out)


def match_close(code, open_at, open_ch, close_ch):
    depth = 0
    for k in range(open_at, len(code)):
        if code[k] == open_ch:
            depth += 1
        elif code[k] == close_ch:
            depth -= 1
            if depth == 0:
                return k
    return len(code) - 1


def split_args(text):
    args, depth, cur = [], 0, ''
    for ch in text:
        if ch in '([{':
            depth += 1
        elif ch in ')]}':
            depth -= 1
        if ch == ',' and depth == 0:
            args.append(cur)
            cur = ''
        else:
            cur += ch
    if cur.strip():
        args.append(cur)
    return args


def number(expr, env):
    """The value of a numeric expression of literals and known names, or None."""
    def sub(m):
        return repr(env[m.group(0)]) if m.group(0) in env else m.group(0)
    e = re.sub(r'\b[A-Za-z_]\w*\b', sub, expr)
    e = re.sub(r'(?<=[\d.)])\s*as\s+\w+', '', e)
    e = re.sub(r'(?<=\d)_?(?:[iu](?:8|16|32|64|128|size)|f(?:32|64))\b', '', e)
    e = re.sub(r'(?<=\d)_(?=\d)', '', e)
    if not re.fullmatch(r'[\d\s.+\-*/()eE]+', e) or not e.strip():
        return None
    try:
        # Safe: the fullmatch above admits only digits, operators and parentheses.
        return float(eval(e, {'__builtins__': {}}, {}))
    except Exception:
        return None


def item_end(code, start):
    """The end of the item that starts at `start`: its closing brace, or its `;`."""
    depth = 0
    for k in range(start, len(code)):
        c = code[k]
        if c in '([':
            depth += 1
        elif c in ')]':
            depth -= 1
        elif depth == 0 and c == ';':
            return k
        elif depth == 0 and c == '{':
            return match_close(code, k, '{', '}')
    return len(code) - 1


def test_spans(rel, code):
    """Spans of test-gated items, and the `mod x;` names among them."""
    spans, mods = [], []
    for m in TEST_ATTR.finditer(code):
        pred = m.group(1)
        if pred is not None:
            if not re.search(r'\btest\b', pred) or re.search(r'\bnot\s*\([^)]*\btest\b', pred):
                continue
        if m.group(0).startswith('#!'):
            return [(0, len(code))], mods
        k = m.end()
        while True:
            skip = re.match(r'\s*#\[', code[k:])
            if not skip:
                break
            k = match_close(code, k + skip.end() - 1, '[', ']') + 1
        end = item_end(code, k)
        spans.append((m.start(), end))
        mod = re.match(r'\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;', code[k:end + 1])
        if mod:
            mods.append(mod.group(1))
    return spans, mods


def fn_spans(code):
    out = []
    for m in FN.finditer(code):
        end = item_end(code, m.end())
        out.append((m.start(), end, m.group(1)))
    return out


def collapse(text):
    return re.sub(r'\s+', ' ', text).strip()


def statement(code, pos):
    a = max(code.rfind(';', 0, pos), code.rfind('{', 0, pos), code.rfind('}', 0, pos)) + 1
    ends = [e for e in (code.find(';', pos), code.find('{', pos), code.find('}', pos)) if e >= 0]
    return a, (min(ends) if ends else len(code))


def call_name(code, pos):
    """The name of the innermost call whose argument list holds `pos`."""
    depth = 0
    for k in range(pos - 1, max(pos - 400, -1), -1):
        c = code[k]
        if c in ')]}':
            depth += 1
        elif c in '([{':
            if depth == 0:
                m = re.search(r'([\w:]+)\s*\Z', code[:k])
                return m.group(1) if (c == '(' and m) else ''
            depth -= 1
    return ''


def hits_in(rel, raw):
    """(position, kind, key text, span) for every hit of this file's code, test-gated or not."""
    code = strip(raw)
    fns = [(m.start(), item_end(code, m.start())) for m in FN.finditer(code)]

    def owner(p):  # the innermost fn containing p, or None outside any fn
        inside = [f for f in fns if f[0] <= p <= f[1]]
        return max(inside, key=lambda f: f[0]) if inside else None
    binds = [(m.start(), owner(m.start()), m) for m in BIND.finditer(code)]
    env_cache = {}

    def env_at(p):
        """Names usable at p: file-level const/static, and the `let`/const bindings of the same fn
        before p (the last one wins). A `let mut` is unresolved. shortcut: block scopes inside a
        fn are not tracked, so a binding in a closed inner block still resolves after it."""
        here = owner(p)
        if (here, p) in env_cache:
            return env_cache[(here, p)]
        env = {}
        for pos, own, m in binds:
            if own is None or (own == here and pos < p):
                v = None if re.match(r'let\s+mut\b', m.group(0)) else number(m.group(2), env)
                if v is None:
                    env.pop(m.group(1), None)
                else:
                    env[m.group(1)] = v
        env_cache[(here, p)] = env
        return env
    skip = []
    for m in ADVANCE.finditer(code):
        skip.append((m.start(), match_close(code, m.end() - 1, '(', ')')))
    skipped = lambda p: any(a <= p <= b for a, b in skip)
    found, stmts = [], {}
    for m in DUR.finditer(code):
        if skipped(m.start()):
            continue
        close = match_close(code, m.end() - 1, '(', ')')
        args = split_args(code[m.end():close])
        env = env_at(m.start())
        values = [number(a, env) for a in args]
        kind = m.group(1)
        if None in values or not values:
            value = None
        elif kind == 'new':
            value = values[0] + (values[1] / 1e9 if len(values) > 1 else 0)
        else:
            value = values[0] * UNIT[kind]
        if value is None or value <= CUTOFF:
            found.append((m.start(), 'duration', collapse(code[m.start():close + 1]), (m.start(), close)))
    for m in ZERO.finditer(code):
        if not skipped(m.start()):
            found.append((m.start(), 'duration', 'Duration::ZERO', (m.start(), m.end())))
    for m in AHEAD.finditer(raw):
        value = float(m.group(1)) * (1e-3 if m.group(2).lower().startswith('m') else 1.0)
        line_start = raw.rfind('\n', 0, m.start()) + 1
        if value <= CUTOFF and '//' not in raw[line_start:m.start()] and not skipped(m.start()):
            found.append((m.start(), 'interval', collapse(m.group(0)), (m.start(), m.end())))
    elapsed = []
    for m in E_DIRECT.finditer(code):
        elapsed.append(m.start())
    for m in E_BEFORE.finditer(code):
        elapsed.append(m.start())
    for m in E_MACRO.finditer(code):
        close = match_close(code, m.end() - 1, '(', ')')
        if re.search(r'\belapsed\(\)', code[m.end():close]):
            elapsed.append(m.start())
    for m in E_BIND.finditer(code):
        name, after = m.group(1), m.end()
        pat = re.compile(
            r'(?<![\w.])' + name + r'\b(?:\s*\.\s*as_\w+\(\s*\))?\s*' + CMP + r'(?![>=])'
            r'|(?<=\s)' + CMP + r'(?=\s)\s*&?' + name + r'\b'
            r'|\bassert(?:_eq|_ne)?!\s*\([^;]*?\b' + name + r'\b')
        for use in pat.finditer(code, after):
            elapsed.append(use.start())
    for pos in elapsed:
        a, b = statement(code, pos)
        stmts[a] = (a, b)
    for a, b in stmts.values():
        found.append((a, 'elapsed', collapse(code[a:b + 1] if code[b] == ';' else code[a:b])[:160], (a, b)))
    # An elapsed statement already holds the Durations inside it.
    keep = [h for h in found if h[1] == 'elapsed' or not any(
        e[1] == 'elapsed' and e[3][0] <= h[0] <= e[3][1] for e in found)]
    return code, keep


def scan(root):
    root = pathlib.Path(root)
    files = [p for p in sorted((root / 'crates').rglob('*.rs')) if '/target/' not in p.as_posix()]
    rels = {p.relative_to(root).as_posix(): p for p in files}
    whole, partial = set(), {}
    for rel in rels:
        if '/tests/' in '/' + rel:
            whole.add(rel)
    for rel, p in rels.items():
        if rel in whole:
            continue
        code = strip(p.read_text(errors='replace'))
        spans, mods = test_spans(rel, code)
        if spans:
            partial[rel] = spans
        parent = pathlib.PurePosixPath(rel).parent
        stem = pathlib.PurePosixPath(rel).stem
        base = parent if stem in ('lib', 'main', 'mod') else parent / stem
        for mod in mods:
            for cand in (base / f'{mod}.rs', base / mod / 'mod.rs'):
                if cand.as_posix() in rels:
                    whole.add(cand.as_posix())
    out = []
    for rel in sorted(set(whole) | set(partial)):
        raw = rels[rel].read_text(errors='replace')
        code, hits = hits_in(rel, raw)
        fns = fn_spans(code)
        for pos, kind, text, span in hits:
            if rel not in whole and not any(a <= pos <= b for a, b in partial[rel]):
                continue
            inside = [(b - a, name) for a, b, name in fns if a <= pos <= b]
            fn = min(inside)[1] if inside else '-'
            line = code.count('\n', 0, pos) + 1
            out.append((rel, line, fn, kind, text, call_name(code, pos)))
    return out


def key(h):
    return f'{h[0]}::{h[2]}:{h[4]}'


def load_allow(path):
    allowed, problems = {}, []
    if os.path.exists(path):
        for n, raw in enumerate(open(path, errors='replace').read().split('\n'), 1):
            if not raw.strip() or raw.startswith('#'):
                continue
            if '\t' not in raw or not raw.split('\t', 1)[1].strip():
                problems.append(f'{path}:{n}: entry needs <key><TAB><reason>')
                continue
            k = raw.split('\t', 1)[0]
            if k.endswith(':load-only'):
                continue  # names a test for the load job's skip list; matches no hit
            allowed[k] = allowed.get(k, 0) + 1
    return allowed, problems


def check(root, allow):
    allowed, problems = load_allow(allow)
    new = []
    for h in scan(root):
        k = key(h)
        if allowed.get(k, 0) > 0:
            allowed[k] -= 1
        else:
            new.append(f'{h[0]}:{h[1]}: {h[4]}  (in {h[2]})')
    unused = [f'unused allow-list entry (remove it): {k}' for k, n in sorted(allowed.items()) if n > 0]
    return new, problems + unused


def reason(h):
    rel, line, fn, kind, text, call = h
    if kind == 'elapsed':
        if re.search(r'assert_eq', text):
            return 'elapsed time on a paused tokio clock, exact by construction'
        if not re.match(r'(?:if|while)\b', text) and re.search(
                r'elapsed\(\)(?:\s*\.\s*\w+\(\s*\))?\s*(>=|>)|(<=|<)\s*\S*elapsed\(\)', text):
            return 'lower bound on elapsed time; a busy host only lengthens it'
        return 'KNOWN DEBT: upper bound or loop bound on elapsed time; fails on a busy host'
    if kind == 'interval':
        return 'KNOWN DEBT: lease or deadline set 2 s or less ahead in SQL; fails when the test is delayed past it'
    if not re.search(r'Duration::(?:from_\w+|new)\(\s*\d', text) and 'ZERO' not in text:
        return 'KNOWN DEBT: duration from a name or expression that is not a literal; value unchecked'
    name = call.split('::')[-1]
    if name in ('timeout', 'timeout_at'):
        return 'KNOWN DEBT: 2 s or less bound on an awaited event; short for a busy host'
    if name in ('sleep', 'sleep_until', 'interval'):
        return 'short pause between polls or to yield, not a deadline an assertion depends on'
    if name == 'sleep' or 'thread::sleep' in text:
        return 'blocking pause inside a deliberately slow test double'
    return 'short Duration used as a configured value or poll interval; review if it flakes'


def self_test(cases):
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        for n, (name, files, expected) in enumerate(cases):
            root = pathlib.Path(tmp, f'c{n}')
            for rel, text in files.items():
                path = root / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
            new, _ = check(root, root / 'none.txt')
            if len(new) != expected:
                failures.append(f'{name}: expected {expected} hits, got {len(new)}: {new}')
        # An allow-list entry covers one occurrence in one fn.
        root = pathlib.Path(tmp, 'allow')
        (root / 'crates/x/tests').mkdir(parents=True)
        allow = root / 'allow.txt'
        line = 'sleep(Duration::from_millis(50)).await;'
        entry = 'crates/x/tests/t.rs::t:Duration::from_millis(50)\tpoll between two reads\n'

        def put(body):
            (root / 'crates/x/tests/t.rs').write_text(body)

        put(f'fn t() {{\n    {line}\n}}\n')
        allow.write_text(entry)
        if check(root, allow) != ([], []):
            failures.append('an allow-listed hit was flagged or the entry reported unused')
        allow.write_text(entry + 'crates/x/tests/t.rs::other:load-only\tKNOWN DEBT (load only): fails under load\n')
        if check(root, allow) != ([], []):
            failures.append('a load-only entry matches no hit by design and must not be reported unused')
        allow.write_text(entry)
        put(f'fn t() {{\n    {line}\n    {line}\n}}\n')
        if len(check(root, allow)[0]) != 1:
            failures.append('a copied allow-listed hit was not flagged')
        put(f'fn t() {{\n    {line.replace("50", "60")}\n}}\n')
        new, problems = check(root, allow)
        if len(new) != 1 or len(problems) != 1:
            failures.append('a reworded hit must be new and its old entry unused')
        put(f'fn t() {{\n    {line}\n}}\nfn u() {{\n    {line}\n}}\n')
        if len(check(root, allow)[0]) != 1:
            failures.append('the same line in another test was not flagged')
        put('fn t() {}\n')
        if len(check(root, allow)[1]) != 1:
            failures.append('an unused allow-list entry was not reported')
        put(f'fn t() {{\n    {line}\n}}\n')
        allow.write_text(entry.split('\t')[0] + '\n')
        if not check(root, allow)[1]:
            failures.append('an entry without a reason was accepted')
    if failures:
        print('check-test-timing self-test FAILED:', file=sys.stderr)
        for f in failures:
            print('  ' + f, file=sys.stderr)
        return 1
    print(f'check-test-timing self-test ok ({len(cases)} fixtures, allow-list rules)')
    return 0


def snippet(body):
    return {'crates/x/tests/t.rs': 'fn t() {\n    ' + body + '\n}\n'}


CASES = [
    ('a later binding of the same name in another fn does not hide a short wait', {'crates/x/tests/t.rs':
        'fn short() { let delay = 50; sleep(Duration::from_millis(delay)); }\n'
        'fn long() { let delay = 5000; sleep(Duration::from_millis(delay)); }\n'}, 1),
    ('a long binding alone is not a hit', {'crates/x/tests/t.rs':
        'fn long() { let delay = 5000; sleep(Duration::from_millis(delay)); }\n'}, 0),
    ('a mutable binding is unresolved', snippet('let mut delay = 5000; delay = 50; sleep(Duration::from_millis(delay));'), 1),
    ('a shadowing binding wins', snippet('let d = 5000; let d = 50; sleep(Duration::from_millis(d));'), 1),
    ('a binding of another fn does not resolve a parameter', {'crates/x/tests/t.rs':
        'fn a() { let d = 5000; }\nfn b(d: u64) { sleep(Duration::from_millis(d)); }\n'}, 1),
    ('named const argument', {'crates/x/tests/t.rs':
        'const MS: u64 = 50;\nfn t() {\n    sleep(Duration::from_millis(MS)).await;\n}\n'}, 1),
    ('let-bound argument', snippet('let ms = 50; sleep(Duration::from_millis(ms)).await;'), 1),
    ('argument from a parameter', {'crates/x/tests/t.rs':
        'fn t(ms: u64) {\n    sleep(Duration::from_millis(ms)).await;\n}\n'}, 1),
    ('typed literal', snippet('sleep(Duration::from_secs(1u64)).await;'), 1),
    ('Duration::new', snippet('sleep(Duration::new(0, 500_000_000)).await;'), 1),
    ('Duration::new above the cutoff', snippet('sleep(Duration::new(5, 0)).await;'), 0),
    ('Duration::ZERO', snippet('timeout(Duration::ZERO, work).await;'), 1),
    ('product of literals', snippet('sleep(Duration::from_millis(50 * 2)).await;'), 1),
    ('from_secs_f64 below the cutoff', snippet('sleep(Duration::from_secs_f64(0.5)).await;'), 1),
    ('from_secs_f64 above the cutoff', snippet('sleep(Duration::from_secs_f64(30.0)).await;'), 0),
    ('literals above the cutoff', snippet('sleep(Duration::from_millis(2_001)); sleep(Duration::from_secs(60));'), 0),
    ('literal 2 s', snippet('sleep(Duration::from_secs(2)).await;'), 1),
    ('elapsed compared directly', snippet('assert!(started.elapsed() < Duration::from_secs(5));'), 1),
    ('elapsed on the right of the comparison', snippet('assert!(Duration::from_secs(5) > started.elapsed());'), 1),
    ('elapsed bound to a name, compared later', snippet('let took = started.elapsed();\n    assert!(took < limit);'), 1),
    ('elapsed bound to a name, in assert_eq', snippet('let took = started.elapsed();\n    assert_eq!(took, limit);'), 1),
    ('elapsed bound to a name, only printed', snippet('let took = started.elapsed();\n    println!("{took:?}");'), 0),
    ('assert_eq on elapsed', snippet('assert_eq!(started.elapsed(), bound);'), 1),
    ('comparison split across lines', snippet('assert!(\n        started.elapsed()\n            < bound\n    );'), 1),
    ('elapsed converted before the comparison', snippet('assert!(started.elapsed().as_millis() < 50);'), 1),
    ('elapsed only printed', snippet('println!("took {:?}", started.elapsed());'), 0),
    ('a fn named elapsed', snippet('fn elapsed() -> bool { true }'), 0),
    ('generics near elapsed', snippet('let v: Vec<u8> = f(started.elapsed());'), 0),
    ('cfg(test) module', {'crates/x/src/lib.rs':
        '#[cfg(test)]\nmod tests {\n    fn t() { sleep(Duration::from_millis(5)); }\n}\n'}, 1),
    ('cfg(all(test, unix)) module', {'crates/x/src/lib.rs':
        '#[cfg(all(test, unix))]\nmod tests {\n    fn t() { sleep(Duration::from_millis(5)); }\n}\n'}, 1),
    ('cfg(not(test)) is production', {'crates/x/src/lib.rs':
        '#[cfg(not(test))]\nfn p() { sleep(Duration::from_millis(5)); }\n'}, 0),
    ('inner #![cfg(test)] makes the whole file test code', {'crates/x/src/lib.rs':
        '#![cfg(test)]\nfn t() { sleep(Duration::from_millis(5)); }\nfn u() { sleep(Duration::from_millis(6)); }\n'}, 2),
    ('one-line cfg(test) module', {'crates/x/src/lib.rs':
        '#[cfg(test)] mod tests { fn t() { sleep(Duration::from_millis(5)); } }\n'}, 1),
    ('a #[test] fn outside a test module', {'crates/x/src/lib.rs':
        '#[test]\nfn t() { sleep(Duration::from_millis(5)); }\n'}, 1),
    ('mod tests; in a separate file', {'crates/x/src/a.rs': '#[cfg(test)]\nmod tests;\n',
        'crates/x/src/a/tests.rs': 'fn t() { sleep(Duration::from_millis(5)); }\n'}, 1),
    ('mod tests; in lib.rs', {'crates/x/src/lib.rs': '#[cfg(test)]\nmod tests;\n',
        'crates/x/src/tests.rs': 'fn t() { sleep(Duration::from_millis(5)); }\n'}, 1),
    ('production code after the test module is not scanned', {'crates/x/src/lib.rs':
        '#[cfg(test)]\nmod tests {\n    fn t() {}\n}\nfn prod() { sleep(Duration::from_millis(5)); }\n'}, 0),
    ('production code before the test module is not scanned', {'crates/x/src/lib.rs':
        'fn prod() { sleep(Duration::from_millis(5)); }\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n'}, 0),
    ('a hit in a comment', snippet('// sleep(Duration::from_millis(5));'), 0),
    ('a hit in a string', snippet('let s = "Duration::from_millis(5)";'), 0),
    ('advance in a comment does not hide a sleep', {'crates/x/tests/t.rs':
        'fn t() {\n    // advance( the clock\n    sleep(Duration::from_millis(50)).await;\n}\n'}, 1),
    ('advance on the same line does not hide a sleep', snippet('advance(d); sleep(Duration::from_millis(50)).await;'), 1),
    ('SQL lease set 1 s ahead', snippet("""sqlx::query("UPDATE l SET e=clock_timestamp()+interval '1 second'");"""), 1),
    ('SQL lease set 2 s ahead, spaced', snippet("""sqlx::query("UPDATE l SET e = now() + interval '2 seconds'");"""), 1),
    ('SQL lease set 500 milliseconds ahead', snippet("""sqlx::query("UPDATE l SET e=now()+interval '500 milliseconds'");"""), 1),
    ('SQL lease set 3 s ahead', snippet("""sqlx::query("UPDATE l SET e=now()+interval '3 seconds'");"""), 0),
    ('SQL lease set 60 s ahead', snippet("""sqlx::query("UPDATE l SET e=now()+interval '60 seconds'");"""), 0),
    ('SQL lease put 1 s in the past', snippet("""sqlx::query("UPDATE l SET e=now()-interval '1 second'");"""), 0),
    ('SQL interval in a comment', snippet("// e=now()+interval '1 second'"), 0),
    ('the operand of advance is skipped', snippet('tokio::time::advance(Duration::from_millis(50)).await;'), 0),
]


def main():
    mode = os.environ.get('TIMING_MODE', '')
    if mode == '--self-test':
        return self_test(CASES)
    root, allow = os.environ['TIMING_ROOT'], os.environ['TIMING_ALLOW']
    if mode == '--print-hits':
        for h in scan(root):
            print(f'{key(h)}\t{reason(h)}')
        return 0
    new, problems = check(root, allow)
    for p in problems:
        print(p, file=sys.stderr)
    if new:
        print('New timing-sensitive test code (a wait or deadline of 2 s or less, a duration that\n'
              'cannot be checked, or an elapsed() bound). It passes on an idle host and fails on a\n'
              'busy one. Wait on the condition (notify, row, lock waiter), pause the clock and\n'
              'advance() it, or bound work by a counter or CPU time. If it truly is load-independent,\n'
              'add it to scripts/test-timing-allow.txt with a reason (see --print-hits):', file=sys.stderr)
        for n in new:
            print('  ' + n, file=sys.stderr)
    if new or problems:
        return 1
    print('check-test-timing ok: no new timing-sensitive test code')
    return 0


sys.exit(main())
PY
