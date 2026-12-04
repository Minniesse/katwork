#!/usr/bin/env python3
"""Plan for the test-under-load job.

  git diff --name-only BASE...HEAD | ci-load-plan.py targets   one line per package: `<package> <cargo target args>`
  ci-load-plan.py skips                                        test names to pass as `--skip`
  ci-load-plan.py --self-test

targets: only the test targets whose source files the paths change run, not the whole crate.
skips: the KNOWN DEBT tests of scripts/test-timing-allow.txt (the normal test job still runs
them). libtest matches a skip by substring, so a name must stay specific.
Environment: METADATA_FILE replaces `cargo metadata`; ROOT replaces the repository root.
"""
import json
import os
import re
import subprocess
import sys


LIB_KINDS = {'lib', 'rlib', 'cdylib', 'dylib', 'staticlib', 'proc-macro'}
SHARED = {'Cargo.toml', 'Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml', 'deny.toml'}


def targets(paths, meta, root):
    """One line per package: `<package> <cargo target args>`, for the tests the paths change."""
    root = root.rstrip('/') + '/'
    members = {p['name']: p for p in meta['packages'] if p['id'] in meta['workspace_members']}
    by_dir = {os.path.dirname(p['manifest_path']).removeprefix(root): n for n, p in members.items()}

    def all_tests(package):
        return {f'--test {t["name"]}' for t in package['targets'] if 'test' in t['kind']}

    def unit_tests(package):
        found = set()
        for t in package['targets']:
            if LIB_KINDS & set(t['kind']):
                found.add('--lib')
            elif 'bin' in t['kind']:
                found.add(f'--bin {t["name"]}')
        return found

    def owner(package, rel):
        """The integration test target whose source files include crate-relative `rel`."""
        for t in package['targets']:
            if 'test' not in t['kind']:
                continue
            src = t['src_path'].removeprefix(root)
            crate = os.path.dirname(package['manifest_path']).removeprefix(root) + '/'
            src = src.removeprefix(crate)
            if rel == src:
                return t
            folder = os.path.dirname(src) + '/' if os.path.basename(src) == 'main.rs' \
                else src.removesuffix('.rs') + '/'
            if rel.startswith(folder):
                return t
        return None

    def users(package, rel):
        """Test targets that reference tests/support/<stem>.rs as `<stem>::`; all of them for any
        other file outside a target (support/mod.rs, fixtures, data)."""
        m = re.fullmatch(r'tests/support/(\w+)\.rs', rel)
        if not m or m.group(1) == 'mod':
            return all_tests(package)
        found = set()
        crate = os.path.dirname(package['manifest_path'])
        for t in package['targets']:
            if 'test' not in t['kind']:
                continue
            src = t['src_path']
            folder = os.path.dirname(src) if os.path.basename(src) == 'main.rs' else src.removesuffix('.rs')
            files = [src] + [os.path.join(d, f) for d, _, fs in os.walk(folder) for f in fs if f.endswith('.rs')]
            if any(re.search(rf'\b{m.group(1)}::', open(f, errors='replace').read()) for f in files if os.path.isfile(f)):
                found.add(f'--test {t["name"]}')
        return found

    chosen = {}
    for line in paths:
        path = line.strip()
        if not path:
            continue
        if path in SHARED or path.startswith('.cargo/'):
            for name, package in members.items():
                chosen.setdefault(name, set()).update(all_tests(package) | unit_tests(package))
            continue
        parts = path.split('/')
        if len(parts) < 3 or parts[0] != 'crates' or '/'.join(parts[:2]) not in by_dir:
            continue
        name = by_dir['/'.join(parts[:2])]
        package, rel = members[name], '/'.join(parts[2:])
        if rel in ('Cargo.toml', 'build.rs'):
            chosen.setdefault(name, set()).update(all_tests(package) | unit_tests(package))
        elif rel.startswith('tests/'):
            t = owner(package, rel)
            if t:
                chosen.setdefault(name, set()).add(f'--test {t["name"]}')
            else:
                chosen.setdefault(name, set()).update(users(package, rel) or set())
        elif rel.startswith('src/'):
            # shortcut: any #[cfg(test)] or #[test] in a changed src file runs the crate's whole
            # unit-test set; narrow it to the module path if that proves too slow.
            file = os.path.join(root, path)
            if os.path.isfile(file) and re.search(r'#\[(?:cfg\([^\]]*\btest\b|[\w:]*test\b)',
                                                open(file, errors='replace').read()):
                chosen.setdefault(name, set()).update(unit_tests(package))
    return [f'{n} ' + ' '.join(sorted(a, key=lambda x: (x != '--lib', x))) for n, a in sorted(chosen.items()) if a]


def skips(allow, root):
    """Test function names of the KNOWN DEBT entries, for `--skip`; helpers are not skipped."""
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
        m = re.search(r'((?:[ \t]*#\[[^\]]*\][ \t]*\n)+)[ \t]*(?:pub(?:\([^)]*\))? +)?(?:async +)?fn +'
                      + re.escape(name) + r'\b', open(file, errors='replace').read())
        if m and re.search(r'#\[[\w:]*test\b', m.group(1)):
            names.add(name)
        else:
            print(f'not skipped (not a test fn): {path}::{name}', file=sys.stderr)
    return sorted(names)


def render(lines):
    return '\n'.join(lines) + '\n'  # what print('\n'.join(lines)) did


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
            'crates/a/tests/two.rs': 'mod support;\n',
            'crates/a/tests/support/mod.rs': 'pub mod locks;\nmod cancel;\nmod legacy;\npub use legacy::Fixture;\n',
            'crates/a/tests/support/locks.rs': '',
            'crates/a/tests/support/cancel.rs': '',
            'crates/a/tests/support/legacy.rs': '',
            'crates/a/tests/shared.rs': 'fn shared() {}\n#[test]\nfn t() {}\n',
            'crates/b/src/main.rs': '#[test]\nfn t() {}\n',
            'crates/b/tests/solo/main.rs': '#[path = "../../../a/tests/shared.rs"]\nmod shared;\n',
            'crates/b/tests/solo/helper.rs': '',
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
            pkg('b', [('b', 'bin', 'src/main.rs'), ('solo', 'test', 'tests/solo/main.rs')]),
            pkg('c', [('c', 'lib', 'src/lib.rs')])]}

        def want(paths, expected):
            got = targets(paths, meta, str(root))
            if got != expected:
                failed.append(f'{paths}: got {got}, wanted {expected}')
        want(['crates/a/tests/two.rs'], ['a --test two'])
        want(['crates/a/tests/one/sub.rs'], ['a --test one'])
        want(['crates/a/tests/one.rs', 'crates/a/tests/two.rs'], ['a --test one --test two'])
        want(['crates/a/tests/support/mod.rs'], ['a --test one --test two'])
        want(['crates/a/tests/support/locks.rs'], ['a --test one'])
        want(['crates/a/tests/support/cancel.rs'], [])
        # reached through a private `mod legacy;` and a re-export
        want(['crates/a/tests/support/legacy.rs'], ['a --test one --test two'])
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
        want(['Cargo.lock'], ['a --lib --test one --test two', 'b --bin b --test solo', 'c --lib'])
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
        got = skips(str(allow), str(root))
        if got != ['slow_one', 'slow_two']:
            failed.append(f'skips: got {got}')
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
        print('\n'.join(targets(sys.stdin.read().split('\n'), meta, meta['workspace_root'])))
    elif sys.argv[1:] == ['skips']:
        root = os.environ.get('ROOT', os.path.dirname(here))
        print('\n'.join(skips(os.path.join(here, 'test-timing-allow.txt'), root)))
    else:
        sys.exit(__doc__)
