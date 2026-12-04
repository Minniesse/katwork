#!/usr/bin/env bash
# Fails on new timing-sensitive test code: a wait or deadline of 2 s or less
# (Duration::from_millis/from_secs/from_micros/from_nanos/from_secs_f*), or an
# elapsed() compared with a bound. Such tests pass on an idle host and fail on a busy
# shared runner. Fix a hit by waiting on the condition (a notify, a row, a lock
# waiter) instead of a clock, or by pausing tokio's clock and calling advance().
#
# Scanned: every .rs file under a tests/ directory of crates/, and everything from the
# first #[cfg(test)] line of every other .rs file under crates/. Lines that call
# advance( are skipped: they move a paused virtual clock and wait for nothing.
#
# Known hits live in scripts/test-timing-allow.txt, one per line:
#   <path>:<the offending line, trimmed><TAB><reason>
# An entry covers one occurrence of that exact line in that file, so a copied line or a
# reworded one is a new hit. Entries are reviewed like code: a reason is required.
#
# Usage: scripts/check-test-timing.sh [--self-test]
# Environment (for the self-test): TIMING_ROOT (default: the repository root),
# TIMING_ALLOW (default: scripts/test-timing-allow.txt).
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export TIMING_ROOT=${TIMING_ROOT:-$(cd "$here/.." && pwd)}
export TIMING_ALLOW=${TIMING_ALLOW:-$here/test-timing-allow.txt}
export TIMING_SELF=${1:-}
exec python3 -I - "$0" <<'PY'
import os, re, sys, tempfile, pathlib, subprocess

DURATION = re.compile(
    r'Duration::(?:from_millis\(\s*(\d[\d_]*)\s*\)|from_secs\(\s*(\d[\d_]*)\s*\)'
    r'|from_micros\(|from_nanos\(|from_secs_f(?:32|64)\()'
)
ELAPSED = re.compile(
    r'elapsed\(\)\s*(?:<=|>=|==|<|>)|(?:<=|>=|==|<|>)\s*[\w.:]*(?:\(\))?\s*\.?elapsed\(\)'
)


def hit(line):
    if 'advance(' in line:
        return False
    for m in DURATION.finditer(line):
        millis, secs = m.group(1), m.group(2)
        if millis is not None and int(millis.replace('_', '')) > 2000:
            continue
        if secs is not None and int(secs.replace('_', '')) > 2:
            continue
        return True
    return bool(ELAPSED.search(line))


def scan(root):
    out = []
    crates = pathlib.Path(root, 'crates')
    for path in sorted(crates.rglob('*.rs')):
        rel = path.relative_to(root).as_posix()
        if '/target/' in rel:
            continue
        lines = path.read_text(errors='replace').split('\n')
        start = 0
        if '/tests/' not in '/' + rel:
            marks = [i for i, l in enumerate(lines) if l.strip() == '#[cfg(test)]']
            if not marks:
                continue
            start = marks[0]
        for i in range(start, len(lines)):
            if hit(lines[i]):
                out.append((rel, i + 1, lines[i].strip()))
    return out


def load_allow(path):
    allowed = {}
    problems = []
    if not os.path.exists(path):
        return allowed, problems
    for n, raw in enumerate(open(path, errors='replace').read().split('\n'), 1):
        if not raw.strip() or raw.startswith('#'):
            continue
        if '\t' not in raw or not raw.split('\t', 1)[1].strip():
            problems.append(f'{path}:{n}: entry needs <path>:<line><TAB><reason>')
            continue
        key = raw.split('\t', 1)[0]
        allowed[key] = allowed.get(key, 0) + 1
    return allowed, problems


def check(root, allow):
    allowed, problems = load_allow(allow)
    new = []
    for rel, n, text in scan(root):
        key = f'{rel}:{text}'
        if allowed.get(key, 0) > 0:
            allowed[key] -= 1
        else:
            new.append(f'{rel}:{n}: {text}')
    return new, problems

# Fixtures for the first review round: (name, {path: text}, number of hits expected).
CASES = [
    ('named const argument', {'crates/x/tests/t.rs':
        'const MS: u64 = 50;\nfn t() {\n    sleep(Duration::from_millis(MS)).await;\n}\n'}, 1),
    ('typed literal', {'crates/x/tests/t.rs':
        'fn t() {\n    sleep(Duration::from_secs(1u64)).await;\n}\n'}, 1),
    ('Duration::new', {'crates/x/tests/t.rs':
        'fn t() {\n    sleep(Duration::new(0, 500_000_000)).await;\n}\n'}, 1),
    ('Duration::ZERO', {'crates/x/tests/t.rs':
        'fn t() {\n    timeout(Duration::ZERO, work).await;\n}\n'}, 1),
    ('product of literals', {'crates/x/tests/t.rs':
        'fn t() {\n    sleep(Duration::from_millis(50 * 2)).await;\n}\n'}, 1),
    ('from_secs_f64 above the cutoff is fine', {'crates/x/tests/t.rs':
        'fn t() {\n    sleep(Duration::from_secs_f64(30.0)).await;\n}\n'}, 0),
    ('elapsed bound to a name, compared later', {'crates/x/tests/t.rs':
        'fn t() {\n    let took = started.elapsed();\n    assert!(took < limit);\n}\n'}, 1),
    ('assert_eq on elapsed', {'crates/x/tests/t.rs':
        'fn t() {\n    assert_eq!(started.elapsed(), bound);\n}\n'}, 1),
    ('comparison split across lines', {'crates/x/tests/t.rs':
        'fn t() {\n    assert!(\n        started.elapsed()\n            < bound\n    );\n}\n'}, 1),
    ('elapsed converted before the comparison', {'crates/x/tests/t.rs':
        'fn t() {\n    assert!(started.elapsed().as_millis() < 50);\n}\n'}, 1),
    ('cfg(all(test, unix)) module', {'crates/x/src/lib.rs':
        '#[cfg(all(test, unix))]\nmod tests {\n    fn t() { sleep(Duration::from_millis(5)); }\n}\n'}, 1),
    ('one-line cfg(test) module', {'crates/x/src/lib.rs':
        '#[cfg(test)] mod tests { fn t() { sleep(Duration::from_millis(5)); } }\n'}, 1),
    ('mod tests; in a separate file', {'crates/x/src/a.rs': '#[cfg(test)]\nmod tests;\n',
        'crates/x/src/a/tests.rs': 'fn t() { sleep(Duration::from_millis(5)); }\n'}, 1),
    ('production code after the test module is not scanned', {'crates/x/src/lib.rs':
        '#[cfg(test)]\nmod tests {\n    fn t() {}\n}\nfn prod() { sleep(Duration::from_millis(5)); }\n'}, 0),
    ('advance in a comment does not hide a sleep', {'crates/x/tests/t.rs':
        'fn t() {\n    // advance( the clock\n    sleep(Duration::from_millis(50)).await;\n}\n'}, 1),
    ('advance on the same line does not hide a sleep', {'crates/x/tests/t.rs':
        'fn t() {\n    advance(d); sleep(Duration::from_millis(50)).await;\n}\n'}, 1),
    ('the operand of advance is skipped', {'crates/x/tests/t.rs':
        'fn t() {\n    tokio::time::advance(Duration::from_millis(50)).await;\n}\n'}, 0),
]


def self_test():
    bad = [
        'tokio::time::sleep(Duration::from_millis(50)).await;',
        'let r = tokio::time::timeout(Duration::from_secs(1), work).await;',
        'let r = tokio::time::timeout(std::time::Duration::from_secs(2), work).await;',
        'std::thread::sleep(Duration::from_micros(500));',
        'assert!(started.elapsed() < Duration::from_secs(5));',
        'assert!(Duration::from_secs(5) > started.elapsed());',
        'assert!(start.elapsed() >= limit);',
        'config.lock_timeout = Duration::from_millis(100);',
        'let wait = Duration::from_secs_f32(0.5);',
    ]
    good = [
        'tokio::time::advance(Duration::from_millis(50)).await;',
        'let r = tokio::time::timeout(Duration::from_secs(30), work).await;',
        'tokio::time::sleep(Duration::from_millis(2_001)).await;',
        'println!("took {:?}", started.elapsed());',
        'let ttl = Duration::from_secs(60);',
        'fn elapsed() -> bool { true }',
    ]
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        (root / 'crates/x/tests').mkdir(parents=True)
        (root / 'crates/x/src').mkdir(parents=True)
        allow = root / 'allow.txt'
        allow.write_text('')

        def put(tests_body, src_body=None):
            (root / 'crates/x/tests/t.rs').write_text(tests_body)
            (root / 'crates/x/src/lib.rs').write_text(src_body or '')

        for snippet in bad:
            put(f'fn t() {{\n    {snippet}\n}}\n')
            new, _ = check(root, allow)
            if len(new) != 1:
                failures.append(f'bad snippet not flagged in tests/: {snippet}')
        for snippet in good:
            put(f'fn t() {{\n    {snippet}\n}}\n')
            new, _ = check(root, allow)
            if new:
                failures.append(f'good snippet flagged in tests/: {snippet}')
        # A #[cfg(test)] module in src is scanned; code above it is not.
        put('', 'fn prod() { sleep(Duration::from_millis(5)); }\n'
                '#[cfg(test)]\nmod tests {\n    fn t() { sleep(Duration::from_millis(5)); }\n}\n')
        new, _ = check(root, allow)
        if [x.split(':')[1] for x in new] != ['4']:
            failures.append(f'cfg(test) scope wrong: {new}')
        # An allow-list entry covers exactly one occurrence.
        line = 'sleep(Duration::from_millis(50)).await;'
        put(f'fn t() {{\n    {line}\n}}\n')
        allow.write_text(f'crates/x/tests/t.rs:{line}\tpoll between two reads\n')
        if check(root, allow)[0]:
            failures.append('allow-listed line was flagged')
        put(f'fn t() {{\n    {line}\n    {line}\n}}\n')
        if len(check(root, allow)[0]) != 1:
            failures.append('a copied allow-listed line was not flagged')
        put(f'fn t() {{\n    {line.replace("50", "60")}\n}}\n')
        if len(check(root, allow)[0]) != 1:
            failures.append('a changed allow-listed line was not flagged')
        # An entry with no reason is rejected.
        allow.write_text(f'crates/x/tests/t.rs:{line}\n')
        if not check(root, allow)[1]:
            failures.append('an entry without a reason was accepted')
    with tempfile.TemporaryDirectory() as tmp:
        for name, files, expected in CASES:
            root = pathlib.Path(tmp, str(abs(hash(name))))
            for rel, text in files.items():
                path = root / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
            new, _ = check(root, root / 'none.txt')
            if len(new) != expected:
                failures.append(f'{name}: expected {expected} hits, got {len(new)}')
    if failures:
        print('check-test-timing self-test FAILED:', file=sys.stderr)
        for f in failures:
            print('  ' + f, file=sys.stderr)
        return 1
    print(f'check-test-timing self-test ok ({len(bad)} bad, {len(good)} good snippets, allow-list rules)')
    return 0


def main():
    if os.environ.get('TIMING_SELF') == '--self-test':
        return self_test()
    new, problems = check(os.environ['TIMING_ROOT'], os.environ['TIMING_ALLOW'])
    for p in problems:
        print(p, file=sys.stderr)
    if new:
        print('New timing-sensitive test code (a wait or deadline of 2 s or less, or an elapsed()\n'
              'bound). It passes on an idle host and fails on a busy one. Wait on the condition\n'
              '(notify, row, lock waiter) or pause the clock and advance() it. If it truly is\n'
              'load-independent, add it to scripts/test-timing-allow.txt with a reason:', file=sys.stderr)
        for n in new:
            print('  ' + n, file=sys.stderr)
    if new or problems:
        return 1
    print('check-test-timing ok: no new timing-sensitive test code')
    return 0


sys.exit(main())
PY
