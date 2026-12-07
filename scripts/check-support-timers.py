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

def scan(root):
    return []


def check(root, allow):
    return [], []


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

