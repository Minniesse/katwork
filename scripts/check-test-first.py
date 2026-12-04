#!/usr/bin/env python3
"""Check Git history with python3 -IB scripts/check-test-first.py BASE HEAD.

Fails a commit that adds a test (a new test file, a new Rust test function, a new web test case or
a new script self-test fixture) together with non-test changes. A merge commit is judged by what its
author typed: its diff against the automatic merge of its parents. Moves and renames add no test.

Limit: the check sees each commit alone, not the order of commits. Code in one commit followed by
its test in the next passes, so a green check does not prove that the test failed first (A-070 is
still a review rule). To repair a pushed mixed commit, revert it and replay the tests and the fix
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


WEB_CASE = re.compile(r"\b(?:it|test)(?:\.(?:only|skip|todo|concurrent))?\s*\(\s*(['\"`])(.*?)\1", re.S)
DEV_SECTION = re.compile(r"\[(?:target\..+\.)?dev-dependencies(?:\.[^\]]+)?\]")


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
            return (blob,), Counter("web:" + case[1] for case in WEB_CASE.finditer(source))
        if path.endswith(".rs"):
            return rust_sections(git("cat-file", "blob", blob).decode("utf-8", "surrogateescape"))
        if path.startswith("scripts/") and path.endswith((".py", ".sh")):
            source = git("cat-file", "blob", blob).decode("utf-8", "surrogateescape")
            matches = list(SELF_TEST.finditer(source))
            fixtures = Counter(line.strip() for match in matches for line in match[0].splitlines()[1:]
                               if line.strip() and not line.lstrip().startswith("#"))
            return (outside(source, (match.span() for match in matches)),
                    Counter("fixture:" + line for line in fixtures.elements()))
    return (blob,), Counter()


def classify(diff):
    tests, code = [], []
    seen = {path: (sections(old_path, *old), sections(path, *new))
            for path, (old, new, old_path) in diff.items()}
    # A test counts as added when its name occurs more often after the commit than before,
    # over all files: moving a test between files adds none.
    grown = (sum((after[1] for _, after in seen.values()), Counter())
             - sum((before[1] for before, _ in seen.values()), Counter()))
    manifests = [path for path, (before, after) in seen.items()
                 if path.endswith("Cargo.toml") and diff[path][0] != diff[path][1]]
    dev_only = bool(manifests) and all(seen[path][0][0] == seen[path][1][0] for path in manifests)
    for path, (old, new, _) in diff.items():
        (before, _), (after, names) = seen[path]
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
        if path.endswith("Cargo.lock") and dev_only:
            continue
        if added:
            tests.append(path)
        if before != after or (before and after and old[0] != new[0]):
            code.append(path)
    return tests, code


def undoes(commit, diff, earlier, original):
    # A repair must occur on a descendant and undo both sides of the mixed commit.
    paths = touched(original)
    if not paths <= touched(diff):
        return False
    ancestry = subprocess.run(["git", "merge-base", "--is-ancestor", earlier, f"{commit}^"])
    if ancestry.returncode == 1:
        return False
    ancestry.check_returncode()
    if all(state(commit, path) == state(f"{earlier}^", path) for path in paths):
        return True
    # A clean Git revert can keep unrelated edits in the same file. Reconstruct its
    # tree with the original commit as the merge base and verify the stored result.
    if touched(diff) != paths:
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
    """The diff of a commit that its author made: for a merge, against the automatic merge."""
    parents = git("rev-list", "--parents", "-n", "1", commit).split()[1:]
    if len(parents) < 2:
        return changes(f"{commit}^", commit), False
    if len(parents) == 2:
        merged = subprocess.run(["git", "merge-tree", "--write-tree", "--no-messages", *parents],
                                capture_output=True)
        if merged.returncode > 1:  # 1 means conflicts, which the author resolved by hand
            merged.check_returncode()
        return changes(merged.stdout.split()[0].decode(), commit), True
    return changes(f"{commit}^", commit), True  # shortcut: octopus merges are judged whole


def check(base, head):
    base, head = (git("rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}").decode().strip()
                  for ref in (base, head))
    # This set excludes everything reachable from the base even for criss-cross merges.
    commits = git("rev-list", "--topo-order", "--reverse", f"{base}..{head}").split()
    violations = {}
    repaired = 0
    for commit in map(bytes.decode, commits):
        diff, merge = authored(commit)
        restored = set()
        for earlier, (original, _, _) in list(() if merge else violations.items()):
            if undoes(commit, diff, earlier, original):
                restored.update(original)
                del violations[earlier]
                repaired += 1
        message = git("show", "-s", "--format=%B", commit).decode("utf-8", "replace")
        if any((waiver := WAIVER.fullmatch(line)) and waived(waiver[1])
               for line in message.splitlines()):
            continue
        tests, code = classify({path: states for path, states in diff.items() if path not in restored})
        if tests and code:
            violations[commit] = (diff, tests, code)
    for commit, (_, tests, code) in violations.items():
        subject = git("show", "-s", "--format=%s", commit).decode("utf-8", "replace").strip()
        print(f"{commit[:12]} {subject!r} adds tests {tests!r} and changes non-test code {code!r}")
    if violations:
        print(f"test-first: FAIL ({len(violations)} mixed, {repaired} reverted)")
        print("Commit the failing tests first. To repair a pushed commit, revert it and replay "
              "the tests and fix separately. For an exception, use test-first: n/a (<reason>).")
        return 1
    print(f"test-first: OK ({len(commits)} commits checked, {repaired} reverted)")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(check(*sys.argv[1:]))
