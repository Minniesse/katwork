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
from rust_test_source import item_end, strip

TIMERS = ('sleep', 'sleep_until', 'timeout', 'timeout_at', 'interval', 'interval_at')
ANY = '|'.join(TIMERS)
USE = re.compile(r'\buse\s[^;]*;')
IMPL = re.compile(r'\bmod\s+(\w+)\s*\{|(?:^|(?<=[;{}\]]))\s*(?:unsafe\s+)?impl\b([^{;]*)\{', re.M)
FN = re.compile(r'\bfn\s+(\w+)')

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
    ('a module alias of tokio::time', ('clock::sleep(D).await;', 'use tokio::time as clock;\n'), '', 1, 0),
    ('a module alias, timeout', ('clock::timeout(D, w).await;', 'use tokio::time as clock;\n'), '', 1, 0),
    ('a self alias in a group', ('tt::sleep(D).await;', 'use tokio::time::{self as tt};\n'), '', 1, 0),
    ('self and a function in one group', ('time::timeout(D, w).await; sleep(D);', 'use tokio::time::{self, sleep};\n'), '', 2, 0),
    ('an alias of the tokio crate', ('tk::time::sleep(D).await;', 'use tokio as tk;\n'), '', 1, 0),
    ('a leading :: path', ('::tokio::time::sleep(D).await;', ''), '', 1, 0),
    ('a wall-clock wrapper named time::sleep is accepted', ('wall::time::sleep(D);', ''), '', 0, 0),
    ('a wall-clock wrapper is accepted next to a tokio::time import', ('wall::time::sleep(D);', 'use tokio::time;\n'), '', 0, 0),
    ('a wall-clock wrapper is accepted next to a tokio::time alias', ('wall::clock::sleep(D); clock::sleep(D);', 'use tokio::time as clock;\n'), '', 1, 0),
    ('a time module that is not tokio is accepted', ('time::sleep(D);', 'use crate::wall::time;\n'), '', 0, 0),
    ('a std time module is accepted', ('time::sleep(D);', 'use std::time;\n'), '', 0, 0),
    ('an exception for a free fn does not allow a method of the same name', {'crates/x/tests/support/h.rs':
        'fn run() { tokio::time::timeout(D, w); }\nimpl Fake { async fn run() { tokio::time::sleep(D).await; } }\n'},
     'crates/x/tests/support/h.rs'+'::run\tthe runtime owner\n', 1, 0),
    ('an exception names a method by its impl', {'crates/x/tests/support/h.rs':
        'impl Fake { async fn run() { tokio::time::sleep(D).await; } }\n'}, 'crates/x/tests/support/h.rs'+'::Fake::run\treviewed\n', 0, 0),
    ('an exception for the bare name does not match a method', {'crates/x/tests/support/h.rs':
        'impl Fake { async fn run() { tokio::time::sleep(D).await; } }\n'}, 'crates/x/tests/support/h.rs'+'::run\treviewed\n', 1, 1),
    ('an exception names a fn of a module by the module', {'crates/x/tests/support/h.rs':
        'mod inner { fn run() { tokio::time::sleep(D); } }\n'}, 'crates/x/tests/support/h.rs'+'::inner::run\treviewed\n', 0, 0),
    ('a trait impl is keyed by its type', {'crates/x/tests/support/h.rs':
        'impl Probe for Fake { fn run() { tokio::time::sleep(D); } }\n'}, 'crates/x/tests/support/h.rs'+'::Fake::run\treviewed\n', 0, 0),
    ('a timer outside any fn is keyed with a dash', {'crates/x/tests/support/h.rs': 'static T: u8 = tokio::time::sleep(D);\n'}, 'crates/x/tests/support/h.rs::-\treviewed\n', 0, 0),
]


def use_paths(text):
    """(path, alias or None) for every leaf of one `use` statement's tree."""
    toks = re.findall(r'::|[{},*;]|\w+', text)[1:]  # without `use`
    pos = 0

    def tree(prefix):
        nonlocal pos
        path, out = list(prefix), []
        while pos < len(toks):
            t = toks[pos]
            if t == '::':
                pos += 1
            elif t == '{':
                pos += 1
                while True:
                    out += tree(path)
                    if pos < len(toks) and toks[pos] == ',':
                        pos += 1
                        continue
                    break
                if pos < len(toks) and toks[pos] == '}':
                    pos += 1
                return out
            elif t in (',', '}', ';'):
                break
            elif t == 'as' and pos + 1 < len(toks):
                out.append((tuple(path), toks[pos + 1]))
                pos += 2
                return out
            else:
                path.append(t)
                pos += 1
        if len(path) > len(prefix):
            out.append((tuple(path), None))
        return out
    return tree([])


def imported(code):
    """(functions, modules): {local name: timer} and the local names of the tokio::time module,
    from the file's `use` statements. shortcut: a re-export (`pub use tokio::time::sleep as nap;`
    in one file, `use super::nap;` in another) and a timer function bound to a local are not
    followed; upgrade to a syn-based scan if they show up."""
    funcs, mods, roots = {}, set(), {'tokio'}
    leaves = [leaf for u in USE.finditer(code) if 'tokio' in u.group(0) for leaf in use_paths(u.group(0))]
    for path, alias in leaves:  # `use tokio as tk;`
        if path == ('tokio',) and alias:
            roots.add(alias)
    for path, alias in leaves:
        if not path or path[0] not in roots:
            continue
        rest = path[1:]
        if rest == ('time',) or rest == ('time', 'self'):
            mods.add(alias or 'time')
        elif rest == ('*',):
            mods.add('time')
        elif len(rest) == 2 and rest[0] == 'time' and rest[1] in TIMERS:
            funcs[alias or rest[1]] = rest[1]
        elif rest == ('time', '*'):
            funcs.update({t: t for t in TIMERS})
    return funcs, mods, roots


def owners(code):
    """(start, end, name) of every `mod x {}` and `impl [Trait for] Type {}` block."""
    out = []
    for m in IMPL.finditer(code):
        name = m.group(1)
        if name is None:
            head = re.sub(r'^\s*<[^{]*?>(?=\s)', '', m.group(2))
            head = head.split(' for ', 1)[-1]
            paths = re.findall(r'[A-Za-z_]\w*(?:::\w+)*', re.sub(r'\b(?:dyn|mut|where)\b.*', '', head))
            name = paths[0].split('::')[-1] if paths else '?'
        out.append((m.start(), item_end(code, m.start()), name))
    return out


def scan(root):
    """(relative path, line, key of the enclosing fn, matched text) for every timer in a support file.
    The key is `Owner::fn` inside a module or impl (outermost first), `fn` at file level, and `-`
    outside any fn."""
    root = pathlib.Path(root)
    out = []
    for path in sorted((root / 'crates').rglob('*.rs')):
        rel = path.relative_to(root).as_posix()
        if '/tests/support/' not in '/' + rel or '/target/' in rel:
            continue
        code = strip(path.read_text(errors='replace'))
        funcs, mods, roots = imported(code)
        body = USE.sub(lambda m: ' ' * len(m.group(0)), code)
        head = r'(?<![\w:])(?:::)?(?:(?:' + '|'.join(map(re.escape, roots)) + r')\s*::\s*time'
        if mods:
            head += '|' + '|'.join(map(re.escape, sorted(mods)))
        qualified = re.compile(head + r')\s*::\s*(' + ANY + r')\b')
        hits = [(m.start(), m.group(0)) for m in qualified.finditer(body)]
        for local in funcs:
            for m in re.finditer(r'(?<![\w:.])' + local + r'\s*\(', body):
                if not re.search(r'\bfn\s*\Z', body[:m.start()]):
                    hits.append((m.start(), local))
        fns = [(m.start(), item_end(code, m.start()), m.group(1)) for m in FN.finditer(code)]
        blocks = owners(code)
        for pos, text in sorted(hits):
            inside = [(b - a, name) for a, b, name in fns if a <= pos <= b]
            fn = min(inside)[1] if inside else '-'
            chain = [name for a, b, name in sorted(blocks) if a <= pos <= b]
            out.append((rel, code.count('\n', 0, pos) + 1, '::'.join(chain + [fn]), re.sub(r'\s+', '', text)))
    return out


def load_allow(path):
    allowed, problems = set(), []
    if os.path.exists(path):
        for n, raw in enumerate(open(path, errors='replace').read().split('\n'), 1):
            if not raw.strip() or raw.startswith('#'):
                continue
            key, _, reason = raw.partition('\t')
            if not reason.strip() or '::' not in key:
                problems.append(f'{path}:{n}: entry needs <path>::<fn> TAB <reason>')
            else:
                allowed.add(key)
    return allowed, problems


def check(root, allow):
    allowed, problems = load_allow(allow)
    used, new = set(), []
    for rel, line, fn, text in scan(root):
        if f'{rel}::{fn}' in allowed:
            used.add(f'{rel}::{fn}')
        else:
            new.append(f'{rel}:{line}: {text} (in {fn}) waits on tokio\'s clock in a shared test helper')
    problems += [f'unused allow-list entry (remove it): {k}' for k in sorted(allowed - used)]
    return new, problems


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
