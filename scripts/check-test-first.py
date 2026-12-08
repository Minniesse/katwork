#!/usr/bin/env python3
"""Check Git history with python3 -IB scripts/check-test-first.py BASE HEAD.

Fails a commit that adds a test (a new test file, a new Rust test function, a new web test case or
a new script self-test fixture) together with non-test changes. A merge commit is judged by what its
author typed: its diff against the automatic merge of its parents. Moves and renames add no test.

For a conflict the author resolved by hand, code counts only if the result matches neither parent.

Limits: test names are counted without their module path, so deleting a test and adding another of
the same name elsewhere looks like a move. The check sees each commit alone, not the order of
commits: code in one commit followed by its test in the next passes, so a green check does not
prove that the test failed first (A-070 is still a review rule).

A commit that removes a Rust test function (a name that occurs less often after the commit, over
all files, so a move or rename is no removal) fails unless its message has a line
`test-removed: <name> (<reason>)` for each removed name. `test-first: n/a` does not cover this. To repair a pushed mixed commit,
restore its paths (for a merge: to the automatic merge) and replay the tests and the fix
separately; to waive one, put `test-first: n/a (<reason>)` on a line of its own in the message.
"""

from collections import Counter
import os
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from rust_test_source import item_end, match_close, strip

WAIVER = re.compile(r"test-first: n/a \((.*)\)")
REMOVAL = re.compile(r"test-removed: (\w+) \((.*)\)")
TEST_ATTRIBUTE = re.compile(r"\s*(?:(?:tokio|sqlx)\s*::\s*)?test(?:\s*\(.*\))?\s*", re.S)
CFG_TEST = re.compile(r"\s*cfg\s*\(\s*test\s*\)\s*")
ATTR_START = re.compile(r"#(!?)\s*\[")
NEXT_ATTR = re.compile(r"\s*(?=#!?\s*\[)")
FUNCTION = re.compile(r"\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(?:r#)?(\w+)")
TEST_FIELD = re.compile(r"\s*(?:pub(?:\([^)]*\))?\s+)?\w+\s*:(?!:)")
# shortcut: recognize the self-test sections used by the CI scripts. Add a case when
# another fixture layout is introduced.
SELF_TEST = re.compile(
    r"^self_?test[ \t]*\(\)[ \t]*\{[ \t]*\n.*?^\}[ \t]*$"
    r"|^def self_?test\([^\n]*\):[^\n]*\n(?:[ \t]+[^\n]*\n|\n)*"
    r"|^(?:CASES|SELF_TEST_CASES)[ \t]*=[ \t]*\[.*?^\][ \t]*$",
    re.M | re.S,
)


def waived(reason):
    # The failure hint prints `<reason>`; copying it verbatim must not waive.
    reason = reason.strip()
    return bool(reason) and not (reason.startswith("<") and reason.endswith(">"))


def git(*args):
    return subprocess.check_output(["git", *args])


ZERO = ("000000", "0" * 40)


def changes(before, after):
    """Map each changed path to its (mode, blob) before and after, and its path before."""
    fields = git("diff-tree", "-r", "--raw", "--no-commit-id", "--no-abbrev", "-M", "-z",
                 before, after).split(b"\0")
    result = {}
    position = 0
    while position < len(fields) and fields[position]:
        old_mode, new_mode, old_blob, new_blob, status = fields[position][1:].decode("ascii").split()
        paths = 2 if status.startswith("R") else 1
        old_path, path = (os.fsdecode(fields[position + 1]), os.fsdecode(fields[position + paths]))
        result[path] = ((old_mode, old_blob), (new_mode, new_blob), old_path)
        position += 1 + paths
    return result


def touched(diff):
    return set(diff) | {old_path for _, _, old_path in diff.values()}


def state(commit, path):
    entry = git("ls-tree", "-z", commit, "--", path).split(b"\0")[0]
    if not entry:
        return ZERO
    mode, _, rest = entry.decode("ascii", "replace").partition(" ")
    return mode, rest.split()[1]


def rust_sections(source):
    code = strip(source)
    test_spans = []
    names = Counter()
    position = 0
    while first := ATTR_START.search(code, position):
        attribute = first
        test = gated = False
        while attribute:
            end = match_close(code, attribute.end() - 1, "[", "]")
            text = code[attribute.end():end]
            test |= bool(TEST_ATTRIBUTE.fullmatch(text))
            gated |= bool(CFG_TEST.fullmatch(text))
            position = end + 1
            adjacent = NEXT_ATTR.match(code, position)
            attribute = ATTR_START.match(code, adjacent.end()) if adjacent else None
        function = FUNCTION.match(code, position) if test else None
        if function:
            names[function[1]] += 1
        if gated and first[1]:
            test_spans.append((0, len(code)))
        elif gated or function:
            field = TEST_FIELD.match(code, position) if gated else None
            end = item_end(code, position, field=field is not None)
            test_spans.append((first.start(), end + 1))
    return outside(source, test_spans), names


def outside(source, spans):
    pieces = []
    end = 0
    for start, stop in spans:
        if start >= end:
            pieces.append(source[end:start])
        end = max(end, stop)
    pieces.append(source[end:])
    return tuple(line for line in "".join(pieces).splitlines() if line.strip())


WEB_TEST_SUFFIXES = tuple(f".{kind}.{ext}" for kind in ("test", "spec")
                          for ext in ("js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts"))


def is_test_path(path):
    return "tests" in path.split("/")[:-1] or path.endswith("/tests.rs") or (
        path.startswith("web/") and path.endswith(WEB_TEST_SUFFIXES)
    )


WEB_CASE = re.compile(
    r"(?<![.\w])(?:it|test)(?:\.(?:only|skip|todo|concurrent))*(\.each)?\s*([(`])", re.S)
WEB_TITLE = re.compile(r"\s*\(\s*(['\"`])(.*?)\1", re.S)
DEV_SECTION = re.compile(r"\[(?:target\..+\.)?dev-dependencies(?:\.[^\]]+)?\]")


def web_cases(source):
    """Count test titles; a table-driven case is keyed by its title and its table."""
    names = Counter()
    for case in WEB_CASE.finditer(source):
        start = case.end() - 1
        table = ""
        if case[1]:
            # shortcut: a plain depth count, so a lone bracket inside a table string breaks it;
            # upgrade to a TS parser if that ever occurs.
            end = match_close(source, start, "(", ")") if case[2] == "(" else source.find("`", start + 1)
            table, start = source[start:end + 1], end + 1
            title = WEB_TITLE.match(source, start)
        else:
            title = WEB_TITLE.match(source, start)
        if title:
            names["web:" + title[2] + "#" + table] += 1
    return names


def lock_packages(source):
    return frozenset(re.findall(r'^name = "(.*)"\nversion = "(.*)"', source, re.M))


def manifest_lines(source):
    """The lines of a Cargo.toml outside its dev-dependency tables."""
    lines, dev = [], False
    for line in source.splitlines():
        text = line.strip()
        if text.startswith("["):
            dev = bool(DEV_SECTION.fullmatch(text))
        if text and not text.startswith("#") and not dev:
            lines.append(text)
    return tuple(lines)


def sections(path, mode, blob):
    if mode == "000000":
        return (), Counter()
    if mode.startswith("100"):
        if path.endswith("Cargo.toml"):
            return manifest_lines(git("cat-file", "blob", blob).decode("utf-8", "surrogateescape")), Counter()
        if path.startswith("web/") and path.endswith(WEB_TEST_SUFFIXES):
            source = git("cat-file", "blob", blob).decode("utf-8", "surrogateescape")
            return (blob,), web_cases(source)
        if path.endswith(".rs"):
            return rust_sections(git("cat-file", "blob", blob).decode("utf-8", "surrogateescape"))
        if path.startswith("scripts/") and path.endswith((".py", ".sh")):
            source = git("cat-file", "blob", blob).decode("utf-8", "surrogateescape")
            matches = list(SELF_TEST.finditer(source))
            fixtures = Counter(line.strip() for match in matches for line in match[0].splitlines()[1:]
                               if line.strip() and not line.lstrip().startswith("#"))
            lines = outside(source, (match.span() for match in matches))
            return (tuple(line for line in lines if line.startswith("#!") or not line.lstrip().startswith("#")),
                    Counter("fixture:" + line for line in fixtures.elements()))
    return (blob,), Counter()


def classify(diff, conflicts=None):
    """List the paths that add tests and the paths that change non-test code.

    `conflicts` maps each path a merge author resolved by hand to its two parents' states; such a
    path is compared with those parents, never with the conflict-marker text.
    """
    conflicts = conflicts or {}
    tests, code = [], []
    seen = {}
    for path, (old, new, old_path) in diff.items():
        if path in conflicts:
            parents = [sections(path, *state) for state in conflicts[path]]
            before = ([lines for lines, _ in parents], Counter() | parents[0][1] | parents[1][1])
        else:
            before = sections(old_path, *old)
        seen[path] = (before, sections(path, *new))
    # A test counts as added when its name occurs more often after the commit than before,
    # over all files: moving a test between files adds none.
    grown = (sum((after[1] for _, after in seen.values()), Counter())
             - sum((before[1] for before, _ in seen.values()), Counter()))

    def changed(path):
        (before, _), (after, _) = seen[path]
        old, new, _ = diff[path]
        if path in conflicts:
            return all(after != lines for lines in before)  # a parent's code taken whole is no edit
        return before != after or bool(before and after and old[0] != new[0])

    manifests = [path for path in diff if path.endswith("Cargo.toml") and diff[path][0] != diff[path][1]]
    dev_only = bool(manifests) and not any(changed(path) for path in manifests)
    for path, (old, new, _) in diff.items():
        if path in conflicts:
            old = next((state for state in conflicts[path] if state != ZERO), ZERO)
        _, (_, names) = seen[path]
        added = any(grown[name] > 0 for name in names)
        if is_test_path(path):
            if old[0] == "000000" and new[0] != "000000":
                # A new .rs file with test names is a new test only if a name grew.
                if added or not (path.endswith(".rs") and names):
                    tests.append(path)
            elif added:
                tests.append(path)
            continue
        if path.endswith((".md", ".rst", ".adoc")) or path == "scripts/test-timing-allow.txt":
            continue
        # A dev-dependency adds packages to the lock; a changed or removed package is shipped code.
        if path.endswith("Cargo.lock") and dev_only and path not in conflicts and (
                lock_packages(blob_text(old)) <= lock_packages(blob_text(new))):
            continue
        if added:
            tests.append(path)
        if changed(path):
            code.append(path)
    return tests, code


def removed_tests(diff, conflicts=None):
    """Rust test names that occur less often after the commit than before, over all files."""
    conflicts = conflicts or {}
    before, after = Counter(), Counter()
    for path, (old, new, old_path) in diff.items():
        if path in conflicts:
            parents = [sections(path, *state)[1] for state in conflicts[path]]
            before |= parents[0] | parents[1]
        else:
            before += sections(old_path, *old)[1]
        after += sections(path, *new)[1]
    return sorted(name for name in (before - after) if not name.startswith(("web:", "fixture:")))


def blob_text(state):
    return "" if state[0] == "000000" else git("cat-file", "blob", state[1]).decode("utf-8", "surrogateescape")


def undoes(commit, diff, earlier, original, base_tree, merge):
    # A repair must occur on a descendant and undo both sides of the mixed commit.
    paths = touched(original)
    if not paths <= touched(diff):
        return False
    ancestry = subprocess.run(["git", "merge-base", "--is-ancestor", earlier, f"{commit}^"])
    if ancestry.returncode == 1:
        return False
    ancestry.check_returncode()
    if all(state(commit, path) == state(base_tree, path) for path in paths):
        return True
    # A clean Git revert can keep unrelated edits in the same file. Reconstruct its
    # tree with the original commit as the merge base and verify the stored result.
    if merge or touched(diff) != paths:
        return False
    reverse = subprocess.run(
        ["git", "merge-tree", "--write-tree", "--no-messages", f"--merge-base={earlier}",
         f"{commit}^", f"{earlier}^"], capture_output=True,
    )
    if reverse.returncode == 1:
        return False
    reverse.check_returncode()
    return reverse.stdout.strip() == git("rev-parse", f"{commit}^{{tree}}").strip()


def authored(commit):
    """What the author of a commit made: its diff, whether it is a merge, the tree it is compared
    with and, for a conflicted merge, the parents' states of each path resolved by hand."""
    parents = git("rev-list", "--parents", "-n", "1", commit).split()[1:]
    if len(parents) == 2:
        merged = subprocess.run(["git", "merge-tree", "--write-tree", "--name-only", "-z",
                                 "--no-messages", *parents], capture_output=True)
        if merged.returncode > 1:  # 1 means conflicts, which the author resolved by hand
            merged.check_returncode()
        tree, *names = merged.stdout.split(b"\0")
        tree = tree.decode()
        conflicts = {path: (state(parents[0].decode(), path), state(parents[1].decode(), path))
                     for path in map(os.fsdecode, filter(None, names))}
        return changes(tree, commit), True, tree, conflicts
    # shortcut: an octopus merge is judged whole against its first parent, so a clean one
    # that brings in a mixed commit of the base is flagged; upgrade if octopus merges appear.
    return changes(f"{commit}^", commit), len(parents) > 2, f"{commit}^", {}


def check(base, head):
    base, head = (git("rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}").decode().strip()
                  for ref in (base, head))
    # This set excludes everything reachable from the base even for criss-cross merges.
    commits = git("rev-list", "--topo-order", "--reverse", f"{base}..{head}").split()
    violations = {}
    removals = []
    repaired = 0
    for commit in map(bytes.decode, commits):
        diff, merge, base_tree, conflicts = authored(commit)
        restored = set()
        for earlier, (original, _, _, earlier_base, earlier_merge) in list(() if merge else violations.items()):
            if undoes(commit, diff, earlier, original, earlier_base, earlier_merge):
                restored.update(original)
                del violations[earlier]
                repaired += 1
        message = git("show", "-s", "--format=%B", commit).decode("utf-8", "replace")
        # The n/a waiver below never covers a removal: each one needs its own test-removed line.
        named = {line[1] for text in message.splitlines()
                 if (line := REMOVAL.fullmatch(text)) and waived(line[2])}
        missing = [name for name in removed_tests(
            {path: states for path, states in diff.items() if path not in restored}, conflicts)
            if name not in named]
        if missing:
            subject = message.splitlines()[0] if message else ""
            removals.append(f"{commit[:12]} {subject!r} removes tests {missing!r} without a test-removed line")
        if any((waiver := WAIVER.fullmatch(line)) and waived(waiver[1])
               for line in message.splitlines()):
            continue
        tests, code = classify({path: states for path, states in diff.items() if path not in restored},
                               conflicts)
        if tests and code:
            violations[commit] = (diff, tests, code, base_tree, merge)
    for commit, (_, tests, code, _, _) in violations.items():
        subject = git("show", "-s", "--format=%s", commit).decode("utf-8", "replace").strip()
        print(f"{commit[:12]} {subject!r} adds tests {tests!r} and changes non-test code {code!r}")
    for removal in removals:
        print(removal)
    if violations or removals:
        print(f"test-first: FAIL ({len(violations)} mixed, {len(removals)} removing, {repaired} reverted)")
        if violations:
            print("Commit the failing tests first. To repair a pushed commit, revert it and replay "
                  "the tests and fix separately. For an exception, use test-first: n/a (<reason>).")
        if removals:
            print("Name each removed test on a line of the commit message: "
                  "test-removed: <name> (<reason>). test-first: n/a does not cover removals.")
        return 1
    print(f"test-first: OK ({len(commits)} commits checked, {repaired} reverted)")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(check(*sys.argv[1:]))
