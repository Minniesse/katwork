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

    failed = []
    for case in CASES:
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = pathlib.Path(tmp)
                text = toml
                for old, new in case.get('toml', []):
                    if old not in text:
                        raise AssertionError(f'fixture bug: {old!r} not in the world TOML')
                    text = text.replace(old, new)
                for path, body in {**files, **case.get('files', {})}.items():
                    (root / path).parent.mkdir(parents=True, exist_ok=True)
                    (root / path).write_text(body)
                ctx = build_context(str(root), meta_of(root), parse_config(text))
                want, op, problems = case['want'], case['op'], []
                if op == 'plan':
                    got = plan(ctx, case['paths'], case.get('labels', ()), case.get('event', ''))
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
                    for key, value in want.items():
                        if not checks[key](value):
                            problems.append(f'{key} {value!r}: got {json.dumps(got)}')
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
