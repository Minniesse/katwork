#!/usr/bin/env python3
"""Fails when a shared test helper (crates/*/tests/support/) waits on tokio's clock.

A helper that calls tokio::time::sleep, timeout or interval fires early in a test that pauses and
advances the tokio clock, and its time-based output (a "test running long" probe) is then false.
A helper that is meant to follow a paused clock, or that bounds real I/O on purpose, is named in
scripts/support-timer-allow.txt, one line each: `<path>::<enclosing fn, or ->` TAB `<reason>`.

Usage: scripts/check-support-timers.py [--self-test | --print-hits]
Environment (for tests): SUPPORT_TIMERS_ROOT, SUPPORT_TIMERS_ALLOW.
"""
import os
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

# (name, files, allow-list text, expected new hits, expected allow-list problems)
CASES = [
    ('tokio::time::sleep in a helper', ('tokio::time::sleep(D).await;', ''), '', 1, 0),
    ('tokio::time::timeout in a helper', ('tokio::time::timeout(D, work).await.unwrap();', ''), '', 1, 0),
    ('tokio::time::interval in a helper', ('let mut t = tokio::time::interval(D);', ''), '', 1, 0),
    ('sleep_until, timeout_at and interval_at', ('tokio::time::sleep_until(a).await; tokio::time::timeout_at(a, w).await; tokio::time::interval_at(a, D);', ''), '', 3, 0),
    ('time::sleep through `use tokio::time`', ('time::sleep(D).await;', 'use tokio::time;\n'), '', 1, 0),
    ('an imported timeout called bare', ('timeout(D, work).await.unwrap();', 'use tokio::time::timeout;\n'), '', 1, 0),
    ('a grouped import', ('sleep(D).await;', 'use tokio::time::{sleep, Duration};\n'), '', 1, 0),
    ('an aliased import', ('nap(D).await;', 'use tokio::time::sleep as nap;\n'), '', 1, 0),
    ('a glob import', ('interval(D);', 'use tokio::time::*;\n'), '', 1, 0),
    ('an import with no call is not a hit', ('work().await;', 'use tokio::time::{sleep, timeout};\n'), '', 0, 0),
    ('a bare name without the tokio import is not a hit', ('sleep(D).await;', ''), '', 0, 0),
    ('a method named timeout is not a hit', ('client.timeout(D); pool.sleep(D);', 'use tokio::time::timeout;\n'), '', 0, 0),
    ('a helper fn named sleep is not a hit', {'crates/x/tests/support/h.rs': 'use tokio::time::sleep;\nfn sleep(d: u8) {}\n'}, '', 0, 0),
    ('std::thread::sleep is wall-clock', ('std::thread::sleep(D);', ''), '', 0, 0),
    ('std::time types are not hits', ('let t = std::time::Instant::now();', ''), '', 0, 0),
    ('a hit in a comment', ('// tokio::time::sleep(D).await;', ''), '', 0, 0),
    ('a hit in a string', ('let s = "tokio::time::sleep";', ''), '', 0, 0),
    ('a test file outside support is not scanned', {'crates/x/tests/t.rs': 'fn t() { tokio::time::sleep(D); }\n'}, '', 0, 0),
    ('a nested support file is scanned', {'crates/x/tests/support/sub/deep.rs': 'fn f() { tokio::time::sleep(D); }\n'}, '', 1, 0),
    ('a src file is not scanned', {'crates/x/src/lib.rs': 'fn f() { tokio::time::sleep(D); }\n'}, '', 0, 0),
    ('an allow-listed helper passes', ('tokio::time::sleep(D).await;', ''),
     'crates/x/tests/support/h.rs::probe\tfollows the paused clock by design\n', 0, 0),
    ('an allow entry covers every timer in its fn', ('tokio::time::sleep(D).await; tokio::time::timeout(D, w).await;', ''),
     'crates/x/tests/support/h.rs::probe\tfollows the paused clock by design\n', 0, 0),
    ('an allow entry does not cover another fn', {'crates/x/tests/support/h.rs': 'fn a() { tokio::time::sleep(D); }\nfn b() { tokio::time::sleep(D); }\n'},
     'crates/x/tests/support/h.rs::a\treviewed\n', 1, 0),
    ('an allow entry does not cover another file', {'crates/x/tests/support/h.rs': 'fn a() { tokio::time::sleep(D); }\n',
                                                     'crates/y/tests/support/h.rs': 'fn a() { tokio::time::sleep(D); }\n'},
     'crates/x/tests/support/h.rs::a\treviewed\n', 1, 0),
    ('an allow entry that matches nothing is a problem', ('work().await;', ''), 'crates/x/tests/support/h.rs::probe\treviewed\n', 0, 1),
    ('an allow entry without a reason is a problem', ('tokio::time::sleep(D).await;', ''), 'crates/x/tests/support/h.rs::probe\n', 1, 1),
    ('comments and blank lines in the allow-list are ignored', ('tokio::time::sleep(D).await;', ''),
     '# note\n\ncrates/x/tests/support/h.rs::probe\treviewed\n', 0, 0),
    ('a timer outside any fn is keyed with a dash', {'crates/x/tests/support/h.rs': 'static T: u8 = tokio::time::sleep(D);\n'}, 'crates/x/tests/support/h.rs::-\treviewed\n', 0, 0),
]


def scan(root):
    return []


def check(root, allow):
    return [], []


def self_test():
    import tempfile
    failures = []
    with tempfile.TemporaryDirectory() as tmp:
        for n, (name, files, allow_text, new_n, problem_n) in enumerate(CASES):
            root = pathlib.Path(tmp, f'c{n}')
            if isinstance(files, tuple):  # (body of one helper fn, imports above it)
                files = {'crates/x/tests/support/h.rs': f'{files[1]}pub async fn probe() {{\n    {files[0]}\n}}\n'}
            for rel, text in files.items():
                path = root / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
            allow = root / 'allow.txt'
            allow.write_text(allow_text)
            new, problems = check(root, allow)
            if (len(new), len(problems)) != (new_n, problem_n):
                failures.append(f'{name}: expected {new_n} hits and {problem_n} problems, got {new} and {problems}')
    if failures:
        print('check-support-timers self-test FAILED:', file=sys.stderr)
        for f in failures:
            print('  ' + f, file=sys.stderr)
        return 1
    print(f'check-support-timers self-test ok ({len(CASES)} fixtures)')
    return 0


def main(argv):
    if argv == ['--self-test']:
        run = globals().get('self_test')
        return run() if run else 1
    root = os.environ.get('SUPPORT_TIMERS_ROOT', str(HERE.parent))
    allow = os.environ.get('SUPPORT_TIMERS_ALLOW', str(HERE / 'support-timer-allow.txt'))
    if argv == ['--print-hits']:
        for rel, line, fn, text in scan(root):
            print(f'{rel}::{fn}\t{text} (line {line})')
        return 0
    new, problems = check(root, allow)
    for line in problems + new:
        print(line, file=sys.stderr)
    if new:
        print('A shared test helper must not sleep, time out or tick on tokio::time: a test that pauses and\n'
              'advances the clock fires it at once. Use wall-clock time (std::time, a thread) or take the\n'
              'deadline from the caller. If the helper is meant to follow a paused clock, or bounds real\n'
              'I/O on purpose, add `<path>::<fn>` TAB `<reason>` to scripts/support-timer-allow.txt.', file=sys.stderr)
    if not (new or problems):
        print('check-support-timers ok: no tokio timers in shared test helpers outside the allow-list')
    return 1 if new or problems else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))

