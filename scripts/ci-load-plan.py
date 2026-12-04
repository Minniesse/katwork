#!/usr/bin/env python3
"""Plan for the test-under-load job. Stub: the self-test is written first and fails."""
import sys


def targets(paths, meta, root):
    raise NotImplementedError


def skips(allow, root):
    raise NotImplementedError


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
            'crates/a/tests/one.rs': 'mod sub;\n',
            'crates/a/tests/one/sub.rs': '',
            'crates/a/tests/two.rs': '',
            'crates/a/tests/support/mod.rs': '',
            'crates/b/src/main.rs': '#[test]\nfn t() {}\n',
            'crates/b/tests/solo/main.rs': '',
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
    if sys.argv[1:] == ['--self-test']:
        self_test()
