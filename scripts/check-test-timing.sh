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
#   - a real-time wait of ANY length: tokio::time::sleep/sleep_until/timeout/timeout_at (also renamed by
#     `use ... as`, bare, or with a turbofish), thread::sleep, thread::park_timeout, .recv_timeout /
#     .wait_timeout / .wait_timeout_while / .park_timeout, or a deadline built from Instant::now()
#     (`+`, `.checked_add(`, one pair of parentheses, or through a `let` binding of the clock). A long
#     deadline that "only bounds a hang" is a wait too: it fails when startup or a worker is slow under
#     load (#315, #328, #329). A Tokio wait or Tokio Instant deadline is excused in a fn with
#     `start_paused = true` in its own attributes, or with tokio's pause() before it in its own body
#     (an unconditional statement of a block that holds the wait; not in an async block, closure, or
#     other match arm or branch), and no resume() between: start_paused sets the clock's starting
#     state, pause() and resume() change it. A `use` applies in the block that holds it (the innermost wins). std waits and std Instant deadlines
#     are never excused: a paused Tokio clock does not move them. Nested fns are judged on their own.
#     A call whose whole argument is a short Duration is reported under that Duration's entry; a composite
#     such as `Duration::from_millis(50) + Duration::from_secs(120)` is reported as its own wait.
#   Known limits: a helper fn that only paused tests call (tests/common) is flagged: list it with a
#   reason saying so. Not seen: a runtime built inside a start_paused test, a pause()/Instant behind
#   a macro or a returned value, arithmetic
#   on an Instant through more than one binding (one binding, in its block, is tracked) or two
#   parentheses, waits in macro_rules bodies are reported only where the macro is defined.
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
export TIMING_SCRIPTS="$here"
export TIMING_MODE=${1:-}
exec python3 -IB - <<'PY'
import os, re, sys, tempfile, pathlib

sys.path.insert(0, os.environ["TIMING_SCRIPTS"])
from rust_test_source import item_end, match_close, strip

UNIT = {'from_millis': 1e-3, 'from_secs': 1.0, 'from_micros': 1e-6, 'from_nanos': 1e-9,
        'from_secs_f32': 1.0, 'from_secs_f64': 1.0}
CUTOFF = 2.0
DUR = re.compile(r'\bDuration::(from_millis|from_secs_f32|from_secs_f64|from_secs|from_micros'
                 r'|from_nanos|new)\s*\(')
ZERO = re.compile(r'\bDuration::ZERO\b')
AHEAD = re.compile(r"\+\s*interval\s*'\s*(\d+(?:\.\d+)?)\s*(milliseconds?|ms|seconds?|secs?|s)\s*'", re.I)
# A real-time wait: a clock-bound call that only a paused Tokio clock (or the allow list) excuses.
RT_TOKIO = {'sleep', 'sleep_until', 'timeout', 'timeout_at'}
VALID = {'tokio': RT_TOKIO | {'pause', 'resume'}, 'std': {'sleep', 'park_timeout'}}
CALL = re.compile(r'(?<![\w.:])((?:[A-Za-z_]\w*::)*)([A-Za-z_]\w*)\s*(?:::\s*<[^()]*>\s*)?\(')
METHOD = re.compile(r'\.\s*(?:recv_timeout|wait_timeout|wait_timeout_while|park_timeout)\s*(?:::\s*<[^()]*>\s*)?\(')
INSTANT = re.compile(r'(?<![\w.:])((?:[A-Za-z_]\w*::)*)([A-Za-z_]\w*)::now\s*\(\s*\)')
DEADLINE = re.compile(r'\s*\)?\s*(?:\+(?!=)|\.\s*checked_add\s*\()')
PAUSED_ATTR = re.compile(r'start_paused\s*=\s*true')
ASYNC_BLOCK = re.compile(r'\basync\s+(?:move\s+)?\{')
ADVANCE = re.compile(r'\badvance(?:_by)?\s*\(')
CMP = r'(?:<=|>=|==|!=|<|>)'
E_DIRECT = re.compile(r'\belapsed\(\)(?:\s*\.\s*(?:as_\w+|subsec_\w+)\(\s*\))?\s*' + CMP + r'(?![>=])')
E_BEFORE = re.compile(r'(?<=\s)' + CMP + r'(?=\s)[^;{}]{0,200}?\belapsed\(\)')
E_BIND = re.compile(r'\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=;]+)?=\s*[^;]*?\belapsed\(\)[^;]*;')
E_MACRO = re.compile(r'\bassert(?:_eq|_ne|_matches)?!\s*\(')
BIND = re.compile(r'(?=(\b(?:const|static|let(?:\s+mut)?)\s+(\w+)\s*(?::[^=;]+)?=\s*([^;]+);))')
USE = re.compile(r'\buse\s[^;]*;')
TEST_ATTR = re.compile(r'#!?\[\s*(?:cfg\s*\(([^\]]*)\)|((?:\w+::)*test)\b[^\]]*)\s*\]')
FN = re.compile(r'\bfn\s+(\w+)')


CLOSURE = re.compile(r'(?:(?<=[(,={;])|(?<=\bmove)|(?<=\breturn))\s*(?:move\s+)?\|([^|{}();]*)\|')


def delimiter_spans(code):
    """(open, close) offsets of every balanced (), [] and {} pair."""
    out, stack = [], []
    for i, ch in enumerate(code):
        if ch in '([{':
            stack.append((ch, i))
        elif ch in ')]}' and stack:
            out.append((stack.pop()[1], i))
    return out


def closure_end(code, k):
    """The end of a closure body that starts at k: its block, or the expression up to the first
    `;` or `,` outside brackets, or the bracket that closes the enclosing call."""
    m = re.match(r'\s*(?:->[^{;]*)?', code[k:])
    k += m.end()
    if code[k:k + 1] == '{':
        return match_close(code, k, '{', '}')
    depth = 0
    for i in range(k, len(code)):
        c = code[i]
        if c in '([{':
            depth += 1
        elif c in ')]}':
            if depth == 0:
                return i
            depth -= 1
        elif c in ';,' and depth == 0:
            return i
    return len(code)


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


CANON = {'sleep_until', 'sleep', 'timeout_at', 'timeout', 'park_timeout', 'pause', 'resume', 'Instant'}


def use_paths(tree):
    """(path segments, alias or None) for every leaf of a `use` tree; `self` stands for its parent."""
    tree = tree.strip()
    if '{' not in tree:
        m = re.fullmatch(r'(.+?)(?:\s+as\s+(\w+))?', tree, re.S)
        segs = [x.strip() for x in m.group(1).split('::') if x.strip()]
        return [(segs, m.group(2))] if segs else []
    head, rest = tree.split('{', 1)
    prefix = [x.strip() for x in head.split('::') if x.strip()]
    out = []
    for item in split_args(rest[:rest.rindex('}')]):
        out += [(prefix + segs, alias) for segs, alias in use_paths(item)]
    return out


def imports(code, scope_of):
    """lookup(name, pos) -> (canonical name, clock), or None, for a timer name a `use` brought into
    scope at pos, with `as` renames; ('mod', name) looks up a `time` or `thread` module the same way.
    A `use` counts in the block that holds it; the innermost visible one wins. The clock is tokio,
    std, or other (never a hit). A module is registered only when the tree binds it as a leaf or
    through `self`, so `use tokio::time::sleep` does not make `time` tokio's."""
    out = {}
    for m in USE.finditer(code):
        scope = scope_of(m.start())
        for segs, alias in use_paths(m.group(0)[3:-1]):
            if segs and segs[-1] == 'self':
                segs = segs[:-1]
            if not segs or segs[-1] == '*':
                continue
            clock = 'tokio' if 'tokio' in segs else 'std' if 'std' in segs else 'other'
            leaf = segs[-1]
            if leaf in CANON:
                out.setdefault(alias or leaf, []).append((leaf, clock, scope))
            if leaf in ('time', 'thread'):
                out.setdefault(('mod', alias or leaf), []).append((leaf, clock, scope))

    def lookup(name, pos):
        found, best = None, None
        for canon, clock, scope in out.get(name, ()):
            if scope[0] <= pos <= scope[1] and (best is None or scope[1] - scope[0] <= best):
                found, best = (canon, clock), scope[1] - scope[0]
        return found
    return lookup


def module_of(path, pos, lookup):
    """(module, clock) for a path such as tokio::time:: or an imported alias; the clock is None
    for a bare `time::` that no `use` explains."""
    segs = [x for x in path.split('::') if x]
    if segs[-2:] == ['tokio', 'time']:
        return 'time', 'tokio'
    if segs[-2:] == ['std', 'time']:
        return 'time', 'std'
    if segs[-2:] == ['std', 'thread']:
        return 'thread', 'std'
    if len(segs) == 1:
        found = lookup(('mod', segs[0]), pos)
        if found:
            return found
        if segs[0] == 'time':
            return 'time', None
        if segs[0] == 'thread':
            return 'thread', 'std'
    return None


def resolve(path, name, pos, lookup, local):
    """(canonical name, clock) for a call to a timer, or None. A path must lead to tokio's time
    module or std's thread module (also through a `use` alias); a bare name is a timer when a `use`
    brought it in from tokio or std, or it is a Tokio wait that no fn of the file shadows."""
    if path == '':
        found = lookup(name, pos)
        if found:
            canon, clock = found
        elif name in RT_TOKIO and name not in local:
            canon, clock = name, 'tokio'
        else:
            return None
    else:
        mod = module_of(path, pos, lookup)
        if not mod:
            return None
        module, clock = mod
        if module == 'time' and clock in (None, 'tokio'):
            canon, clock = name, 'tokio'
        elif module == 'thread' and clock == 'std':
            canon = name
        else:
            return None
    return (canon, clock) if canon in VALID.get(clock, ()) else None


def attributes(code, start, ends):
    """The text of the attributes written directly before the fn item that starts at `start`."""
    j = start
    text = []
    first = True
    while True:
        j = len(code[:j].rstrip())
        if first:
            quals = re.search(r'(?:\b(?:pub(?:\s*\([^)]*\))?|async|const|unsafe|extern)\s+)+\Z', code[max(0, j - 80):j] + ' ')
            if quals:
                j = len(code[:max(0, j - 80) + quals.start()].rstrip())
            first = False
        if j - 1 in ends:
            text.append(code[ends[j - 1]:j])
            j = ends[j - 1]
        else:
            return ' '.join(text)


def real_time_hits(code, found, owner, scope_of):
    """Real-time waits: (position, 'realtime', text, span). A Tokio wait or a Tokio Instant deadline
    is excused in a fn that has `start_paused = true` or calls tokio's pause() (not undone by a
    resume()) before it, outside any async block or closure; std waits never are. Nested fns are
    judged on their own attributes and body."""
    lookup = imports(code, scope_of)
    braces = [(o, c) for o, c in delimiter_spans(code) if code[o] == '{']
    local = {m.group(1) for m in FN.finditer(code)}
    ends = {}
    for m in re.finditer(r'#\s*!?\s*\[', code):
        ends[match_close(code, m.end() - 1, '[', ']')] = m.start()
    waits, events = [], []  # (pos, clock, end, args start or None); (pos, 'pause' | 'resume')
    for m in CALL.finditer(code):
        if re.search(r'\bfn\s+\Z', code[max(0, m.start() - 8):m.start()]):
            continue
        r = resolve(m.group(1), m.group(2), m.start(), lookup, local)
        if not r:
            continue
        if r[0] in ('pause', 'resume'):
            events.append((m.start(), r[0]))
        else:
            waits.append((m.start(), r[1], match_close(code, m.end() - 1, '(', ')'), m.end()))
    for m in METHOD.finditer(code):
        waits.append((m.start(), 'std', match_close(code, m.end() - 1, '(', ')'), m.end()))
    for m in INSTANT.finditer(code):
        name, path = m.group(2), m.group(1)
        if path:
            mod = module_of(path, m.start(), lookup)
            if name != 'Instant' or not mod or mod[0] != 'time':
                continue
            clock = mod[1] or 'std'
        else:
            imp = lookup(name, m.start())
            if name != 'Instant' and not (imp and imp[0] == 'Instant'):
                continue
            clock = imp[1] if imp else 'std'
        if clock == 'other':
            continue
        before = code[:m.start()].rstrip()
        grouped = before.endswith('(') and not re.search(r'[\w>]\s*\Z', before[:-1])
        a, end = statement(code, m.start())
        if DEADLINE.match(code, m.end()) and (not code[m.end():].lstrip().startswith(')') or grouped):
            waits.append((m.start(), clock, end, None))
            continue
        bind = re.match(r'\s*let\s+(?:mut\s+)?(\w+)\s*(?::[^=]+)?=', code[a:end])
        if bind:
            fn = owner(m.start())
            stop = min(fn[1] if fn else len(code), scope_of(m.start())[1])
            # a later `let` of the same name hides the Instant from its statement's end to its block's end
            hidden = [(statement(code, q.start())[1], scope_of(q.start())[1]) for q in
                      re.compile(r'\blet\s+(?:mut\s+)?' + bind.group(1) + r'\b').finditer(code, end, stop)]
            use = re.compile(r'(?<![\w.])' + bind.group(1) + r'\s*\)?\s*(?:\+(?!=)|\.\s*checked_add\s*\()')
            for u in use.finditer(code, end, stop):
                if any(a <= u.start() <= b for a, b in hidden):
                    continue
                waits.append((u.start(), clock, statement(code, u.start())[1], None))
    deferred = [(m.start(), match_close(code, m.end() - 1, '{', '}')) for m in ASYNC_BLOCK.finditer(code)]
    deferred += [(m.start(), closure_end(code, m.end())) for m in CLOSURE.finditer(code)]

    def unconditional(p, pos):
        """A pause that runs before `pos` on every path: a statement of a block that holds `pos`."""
        before = code[:p].rstrip()
        if before and before[-1] not in ';{}':
            return False
        block = min((b for b in braces if b[0] < p < b[1]), key=lambda b: b[1] - b[0], default=None)
        return block is None or block[0] < pos < block[1]

    def paused(fn, pos):
        state = bool(PAUSED_ATTR.search(attributes(code, fn[0], ends)))
        for p, kind in sorted(events):
            if p < pos and owner(p) == fn and not any(a <= p <= b and not (a <= pos <= b) for a, b in deferred):
                if kind == 'resume':
                    state = False
                elif unconditional(p, pos):
                    state = True
        return state

    def whole_argument(args, end, h):  # the Duration hit is a complete argument of the call
        text = re.escape(code[h[3][0]:h[3][1] + 1])
        return any(re.fullmatch(r'(?:\w+::)*' + text, a.strip()) for a in split_args(code[args:end]))
    out = []
    for pos, clock, end, args in waits:
        fn = owner(pos)
        if clock == 'tokio' and fn and paused(fn, pos):
            continue
        # a short Duration that is an argument of this very call has its own entry and covers it
        if args is not None and any(h[1] == 'duration' and args <= h[0] <= end and whole_argument(args, end, h) for h in found):
            continue
        out.append((pos, 'realtime', collapse(code[pos:end + 1])[:160], (pos, end)))
    return out


def hits_in(rel, raw):
    """(position, kind, key text, span) for every hit of this file's code, test-gated or not."""
    code = strip(raw)
    fns = [(m.start(), item_end(code, m.start())) for m in FN.finditer(code)]

    def owner(p):  # the innermost fn containing p, or None outside any fn
        inside = [f for f in fns if f[0] <= p <= f[1]]
        return max(inside, key=lambda f: f[0]) if inside else None
    spans = delimiter_spans(code)

    def scope_of(p):  # the (open, close) of the innermost (), [] or {} holding p; the whole file outside any
        inside = [(o, c) for o, c in spans if o < p < c]
        return min(inside, key=lambda oc: oc[1] - oc[0]) if inside else (-1, len(code))
    # (visible from, owner fn, name, resolvable initializer or None, visible until)
    binds = []
    for m in BIND.finditer(code):
        init = None if re.match(r'let\s+mut\b', m.group(1)) else m.group(3)
        binds.append((m.start() + len(m.group(1)), owner(m.start()), m.group(2), init, scope_of(m.start())[1]))
    for m in USE.finditer(code):
        # an imported name can shadow an outer binding of the same name and is not resolved
        # shortcut: `use` items are visible in their whole block; the value behind the name is unknown
        o, c = scope_of(m.start())
        for name in re.findall(r'\b(?!self\b|as\b)([A-Za-z_]\w*)\s*(?=[,;}])', m.group(0)):
            binds.append((o, owner(m.start()), name, None, c))
    for m in CLOSURE.finditer(code):
        # a closure parameter shadows an outer name inside the closure body and nothing after it
        end = closure_end(code, m.end())
        for arg in split_args(m.group(1)):
            for name in re.findall(r'\b(?!mut\b|ref\b)[A-Za-z_]\w*\b', arg.split(':', 1)[0]):
                binds.append((m.end(), owner(m.start()), name, None, end))
    binds.sort(key=lambda b: b[0])
    env_cache = {}

    def env_at(p):
        """Names usable at p: the const/static/`let` bindings whose block (or macro body, or closure
        body) holds p, declared before it, and those of the same fn; the last one wins. A `let mut`
        and a closure parameter are unresolved. shortcut: a binding is visible from its end to the
        end of its block, so `let` inside a loop body is read as straight-line code."""
        here = owner(p)
        if (here, p) in env_cache:
            return env_cache[(here, p)]
        env = {}
        for pos, own, name, init, until in binds:
            if pos < p <= until and (own is None or own == here):
                v = None if init is None else number(init, env)
                if v is None:
                    env.pop(name, None)
                else:
                    env[name] = v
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
    if os.environ.get('TIMING_REALTIME', '1') != '0':
        found += real_time_hits(code, found, owner, scope_of)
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
    if kind == 'realtime':
        return 'real-time wait without a paused clock (#334 baseline), not yet shown to be load-independent; stays in the load job'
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
    os.environ['TIMING_REALTIME'] = '0'  # the fixtures of the duration rules test them alone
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
    os.environ['TIMING_REALTIME'] = '1'
    for name, files, expected in SELF_TEST_CASES:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            for rel, text in files.items():
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_text(text)
            new, _ = check(root, root / 'none.txt')
            if len(new) != expected:
                failures.append(f'{name}: expected {expected} hits, got {len(new)}: {new}')
    if failures:
        print('check-test-timing self-test FAILED:', file=sys.stderr)
        for f in failures:
            print('  ' + f, file=sys.stderr)
        return 1
    print(f'check-test-timing self-test ok ({len(cases) + len(SELF_TEST_CASES)} fixtures, allow-list rules)')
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
    ('a block-scoped shadow does not hide a short wait after the block', snippet(
        'let d = 50; { let d = 5000; } sleep(Duration::from_millis(d)).await;'), 1),
    ('an unrelated inner binding leaves a long outer one resolved', snippet(
        'let d = 5000; { let e = 1; } sleep(Duration::from_millis(d)).await;'), 0),
    ('a short shadow inside a block is a hit', snippet(
        'let d = 5000; { let d = 50; sleep(Duration::from_millis(d)).await; }'), 1),
    ('an immediately invoked closure shadow does not hide a short wait', snippet(
        'let d = 50; (|| { let d = 5000; })(); sleep(Duration::from_millis(d)).await;'), 1),
    ('a closure parameter shadows a long outer binding', snippet(
        'let d = 5000; let f = |d: u64| sleep(Duration::from_millis(d)); f(1);'), 1),
    ('a closure parameter does not hide a short wait after the closure', snippet(
        'let d = 50; let f = |d: u64| d + 1; f(1); sleep(Duration::from_millis(d)).await;'), 1),
    ('a macro_rules body shadow does not hide a short wait', snippet(
        'let d = 50; macro_rules! m { () => { let d = 5000; }; } m!(); sleep(Duration::from_millis(d)).await;'), 1),
    ('a macro_rules body in parentheses does not hide a short wait', snippet(
        'let d = 50; macro_rules! m { () => ( let d = 5000; ); } m!(); sleep(Duration::from_millis(d)).await;'), 1),
    ('a const in a nested module does not resolve outside it', {'crates/x/tests/t.rs':
        'mod a { const MS: u64 = 5000; }\nfn t() {\n    sleep(Duration::from_millis(MS)).await;\n}\n'}, 1),
    ('an import shadows a long outer const with a short one', {'crates/x/tests/t.rs':
        'const MS: u64 = 5000;\nmod nested { pub const MS: u64 = 50; }\n'
        'fn t() {\n    use nested::MS;\n    sleep(Duration::from_millis(MS)).await;\n}\n'}, 1),
    ('an aliased import shadows a long outer const', {'crates/x/tests/t.rs':
        'const D: u64 = 5000;\nmod nested { pub const SHORT: u64 = 50; }\n'
        'fn t() {\n    use nested::SHORT as D;\n    sleep(Duration::from_millis(D)).await;\n}\n'}, 1),
    ('a grouped import shadows a long outer const', {'crates/x/tests/t.rs':
        'const MS: u64 = 5000;\nmod nested { pub const MS: u64 = 50; pub const X: u64 = 1; }\n'
        'fn t() {\n    use nested::{X, MS};\n    sleep(Duration::from_millis(MS)).await;\n}\n'}, 1),
    ('an import of another name leaves a long const resolved', {'crates/x/tests/t.rs':
        'const MS: u64 = 5000;\nmod nested { pub const X: u64 = 50; }\n'
        'fn t() {\n    use nested::X;\n    sleep(Duration::from_millis(MS)).await;\n}\n'}, 0),
    ('a block assigned to a local hides no shadow', snippet(
        'let d = 5000; let v = { let d = 50; sleep(Duration::from_millis(d)); };'), 1),
    ('a closure assigned to a local hides no shadow', snippet(
        'let d = 5000; let f = || { let d = 50; sleep(Duration::from_millis(d)); };'), 1),
    ('a block in a macro call assigned to a local hides no shadow', snippet(
        'let d = 5000; let v = m!({ let d = 50; sleep(Duration::from_millis(d)); });'), 1),
    ('an assigned block of other names leaves a long binding resolved', snippet(
        'let d = 5000; let v = { let e = 1; e }; sleep(Duration::from_millis(d)).await;'), 0),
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


# Real-time waits (#334): run with the rule on; the fixtures above test the duration rules alone.
SELF_TEST_CASES = [
    ('the original #315 hold waits (recv_timeout of 120 s) are flagged', {'crates/x/tests/t.rs': '#[test]\nfn held_retry() {\n    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();\n    hook(move || {\n        let _ = held_tx.send(());\n        let _ = job_release.recv_timeout(std::time::Duration::from_secs(120));\n    });\n    let held = tokio::task::spawn_blocking(move || {\n        held_rx.recv_timeout(std::time::Duration::from_secs(120))\n    });\n}\n'}, 2),
    ('a long tokio timeout without a paused clock is flagged', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::timeout(Duration::from_secs(60), rx).await.unwrap();\n}\n'}, 1),
    ('a long tokio sleep without a paused clock is flagged', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::sleep(Duration::from_secs(30)).await;\n}\n'}, 1),
    ('a thread sleep is flagged', {'crates/x/tests/t.rs': 'fn t() {\n    std::thread::sleep(Duration::from_secs(30));\n}\n'}, 1),
    ('a deadline built from Instant::now is flagged', {'crates/x/tests/t.rs': 'fn t() {\n    let deadline = Instant::now() + LIMIT;\n}\n'}, 1),
    ('a bare timeout call is flagged', {'crates/x/tests/t.rs': 'fn t() {\n    timeout(LIMIT, rx).await.unwrap();\n}\n'}, 1),
    ('a builder method named timeout is not a wait', {'crates/x/tests/t.rs': 'fn t() {\n    let c = Client::builder().timeout(LIMIT);\n}\n'}, 0),
    ('start_paused excuses the tokio waits of its test', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    tokio::time::timeout(LIMIT, rx).await.unwrap();\n}\n'}, 0),
    ('tokio::time::pause in the body excuses the tokio waits after it', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::pause();\n    tokio::time::timeout(LIMIT, rx).await.unwrap();\n}\n'}, 0),
    ('start_paused on another test does not excuse this one', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn a() {}\n#[tokio::test]\nasync fn b() {\n    tokio::time::timeout(LIMIT, rx).await.unwrap();\n}\n'}, 1),
    ('a wait in production code is not scanned', {'crates/x/src/lib.rs': 'fn p() { tokio::time::timeout(LIMIT, rx); }\n'}, 0),
    ('a wait with a short literal is one hit, not two', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::timeout(Duration::from_millis(50), rx).await.unwrap();\n}\n'}, 1),
    ('a wait in a comment', {'crates/x/tests/t.rs': 'fn t() {\n    // tokio::time::timeout(LIMIT, rx)\n}\n'}, 0),
    ('a renamed sleep import is a wait', {'crates/x/tests/t.rs': 'use tokio::time::{sleep as s};\nfn t() {\n    s(LIMIT).await;\n}\n'}, 1),
    ('a renamed timeout import is a wait', {'crates/x/tests/t.rs': 'use tokio::time::timeout as with_deadline;\nfn t() {\n    with_deadline(LIMIT, rx).await.unwrap();\n}\n'}, 1),
    ('a turbofish timeout is a wait', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::timeout::<_>(LIMIT, rx).await.unwrap();\n    time::timeout::<_>(LIMIT, rx).await.unwrap();\n}\n'}, 2),
    ('std::thread::park_timeout is a wait', {'crates/x/tests/t.rs': 'fn t() {\n    std::thread::park_timeout(LIMIT);\n    thread::park_timeout(LIMIT);\n}\n'}, 2),
    ('an imported park_timeout is a wait', {'crates/x/tests/t.rs': 'use std::thread::park_timeout;\nfn t() {\n    park_timeout(LIMIT);\n}\n'}, 1),
    ('a deadline through a local binding is a wait', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    let started_at = Instant::now();\n    let deadline = started_at + LIMIT;\n}\n'}, 1),
    ('a deadline through checked_add is a wait', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    let d = Instant::now().checked_add(LIMIT);\n}\n'}, 1),
    ('a parenthesised deadline is a wait', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    let d = (Instant::now()) + LIMIT;\n}\n'}, 1),
    ('a bare clock read and an Instant argument are not deadlines', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    let started = Instant::now();\n    log(Instant::now());\n}\n'}, 0),
    ('a long timeout around a short fixture wait is its own hit', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::timeout(Duration::from_secs(120), async {\n        sleep(Duration::from_millis(50)).await;\n    }).await.unwrap();\n}\n'}, 2),
    ('start_paused does not excuse a thread sleep', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    std::thread::sleep(LIMIT);\n}\n'}, 1),
    ('start_paused does not excuse recv_timeout', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    rx.recv_timeout(LIMIT).unwrap();\n}\n'}, 1),
    ('start_paused does not excuse a std Instant deadline', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    let d = std::time::Instant::now() + LIMIT;\n}\n'}, 1),
    ('start_paused excuses a tokio Instant deadline', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    let d = tokio::time::Instant::now() + LIMIT;\n}\n'}, 0),
    ('start_paused behind a long doc comment still excuses', {'crates/x/tests/t.rs': '/// a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test a long explanation of the test \n#[tokio::test(start_paused = true)]\nasync fn t() {\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 0),
    ('an imported pause under another name excuses', {'crates/x/tests/t.rs': 'use tokio::time::pause as freeze;\nfn t() {\n    freeze();\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 0),
    ('a pause in a nested helper does not excuse the enclosing test', {'crates/x/tests/t.rs': 'fn t() {\n    fn h() {\n        tokio::time::pause();\n    }\n    tokio::time::sleep(LIMIT).await;\n    h();\n}\n'}, 1),
    ('start_paused of the outer test does not excuse a nested fn', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    fn h() {\n        tokio::time::timeout(LIMIT, f);\n    }\n}\n'}, 1),
    ('a resume before the wait ends the exemption', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::pause();\n    tokio::time::resume();\n    tokio::time::timeout(LIMIT, f).await;\n}\n'}, 1),
    ('a wait before the pause is not excused', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::timeout(LIMIT, f).await;\n    tokio::time::pause();\n}\n'}, 1),
    ('a pause method of another type does not excuse', {'crates/x/tests/t.rs': 'fn t() {\n    worker.pause();\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 1),
    ('a local named start_paused does not excuse', {'crates/x/tests/t.rs': 'fn t() {\n    let start_paused = true;\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 1),
    ('a pause inside an async block that may never run does not excuse', {'crates/x/tests/t.rs': 'fn t() {\n    let f = async {\n        tokio::time::pause();\n    };\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 1),
    ('a tokio wait inside an async block of a paused test is excused', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    tokio::spawn(async {\n        tokio::time::sleep(LIMIT).await;\n    });\n}\n'}, 0),
    ('a shared helper is flagged unless allow-listed', {'crates/x/tests/t.rs': 'pub async fn settle() {\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 1),
    ('a timeout from another path is not a wait', {'crates/x/tests/t.rs': 'fn t() {\n    let m = fixtures::timeout();\n}\n'}, 0),
    ('a local fn named timeout is not a wait', {'crates/x/tests/t.rs': 'fn timeout() -> u8 {\n    1\n}\nfn t() {\n    let m = timeout();\n}\n'}, 0),
    ('waits in module-level test macros are flagged', {'crates/x/tests/t.rs': 'macro_rules! recv {\n    ($r:expr) => {\n        $r.recv_timeout(LIMIT)\n    };\n}\nmacro_rules! within {\n    ($f:expr) => {\n        tokio::time::timeout(LIMIT, $f)\n    };\n}\n'}, 2),
    ('start_paused then resume leaves the clock running', {'crates/x/tests/t.rs': '#[tokio::test(start_paused = true)]\nasync fn t() {\n    tokio::time::resume();\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 1),
    ('a module-qualified Tokio Instant under start_paused is a virtual deadline', {'crates/x/tests/t.rs': 'use tokio::time;\n#[tokio::test(start_paused = true)]\nasync fn t() {\n    let a = tokio::time::Instant::now() + LIMIT;\n    let b = time::Instant::now() + LIMIT;\n}\n'}, 0),
    ('a module-qualified std Instant under start_paused is still a wall deadline', {'crates/x/tests/t.rs': 'use std::time;\n#[tokio::test(start_paused = true)]\nasync fn t() {\n    let b = time::Instant::now() + LIMIT;\n}\n'}, 1),
    ('a module-qualified Tokio sleep without a pause is a wait', {'crates/x/tests/t.rs': 'use tokio::time;\nfn t() {\n    time::sleep(LIMIT).await;\n}\n'}, 1),
    ('a std module import resolves thread::sleep', {'crates/x/tests/t.rs': 'use std::thread;\nfn t() {\n    thread::sleep(LIMIT);\n}\n'}, 1),
    ('a composite duration is not covered by the entry of its short part', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::timeout(Duration::from_millis(50) + Duration::from_secs(120), pending::<()>()).await;\n}\n'}, 2),
    ('a short duration as the whole argument still covers its call', {'crates/x/tests/t.rs': 'fn t() {\n    tokio::time::sleep(Duration::from_millis(50)).await;\n}\n'}, 1),
    ('an Instant binding ends with its block', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    {\n        let start = Instant::now();\n        log(start);\n    }\n    let start = 2;\n    assert_eq!(start + 3, 5);\n}\n'}, 0),
    ('a shadowing let ends the Instant binding', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    let start = Instant::now();\n    let start = 2;\n    assert_eq!(start + 3, 5);\n}\n'}, 0),
    ('a shadowing let that reads the Instant still builds a deadline', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    let start = Instant::now();\n    let start = start + LIMIT;\n}\n'}, 1),
    ('a pause in another match arm does not excuse a wait', {'crates/x/tests/t.rs': 'async fn t(x: Option<()>) {\n    match x {\n        None => {\n            tokio::time::pause();\n        }\n        Some(()) => {\n            tokio::time::sleep(LIMIT).await;\n        }\n    }\n}\n'}, 1),
    ('a pause as an arm expression does not excuse a wait in another arm', {'crates/x/tests/t.rs': 'async fn t(x: Option<()>) {\n    match x {\n        None => tokio::time::pause(),\n        Some(()) => tokio::time::sleep(LIMIT).await,\n    }\n}\n'}, 1),
    ('an unconditional pause excuses a wait in a nested branch', {'crates/x/tests/t.rs': 'async fn t(c: bool) {\n    tokio::time::pause();\n    if c {\n        tokio::time::sleep(LIMIT).await;\n    }\n}\n'}, 0),
    ('a pause import local to one test does not rename a helper of another', {'crates/x/tests/t.rs': 'fn a() {\n    use tokio::time::pause as reset_clock;\n    reset_clock();\n}\nfn reset_clock() {}\nfn b() {\n    reset_clock();\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 1),
    ('a pause import local to its own test excuses that test', {'crates/x/tests/t.rs': 'fn a() {\n    use tokio::time::pause as freeze;\n    freeze();\n    tokio::time::sleep(LIMIT).await;\n}\n'}, 0),
    ('a block-local Tokio Instant import does not hide a later std deadline', {'crates/x/tests/t.rs': 'use std::time::{Duration, Instant};\n#[tokio::test(start_paused = true)]\nasync fn t() {\n    {\n        use tokio::time::Instant;\n        let a = Instant::now() + LIMIT;\n    }\n    let b = Instant::now() + Duration::from_secs(30);\n}\n'}, 1),
    ('an inner-block let does not make the outer Instant binding forgotten', {'crates/x/tests/t.rs': 'use std::time::Instant;\nfn t() {\n    let start = Instant::now();\n    {\n        let start = 2;\n        assert_eq!(start + 3, 5);\n    }\n    let d = start + LIMIT;\n}\n'}, 1),
    ("importing a Tokio fn does not turn std::time into Tokio's", {'crates/x/tests/t.rs': 'use std::time;\nuse tokio::time::sleep;\n#[tokio::test(start_paused = true)]\nasync fn t() {\n    sleep(LIMIT).await;\n    let d = time::Instant::now() + LIMIT;\n}\n'}, 1),
    ('importing tokio::time through self makes time:: the Tokio module', {'crates/x/tests/t.rs': 'use tokio::time::{self, sleep};\n#[tokio::test(start_paused = true)]\nasync fn t() {\n    sleep(LIMIT).await;\n    let d = time::Instant::now() + LIMIT;\n}\n'}, 0),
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
