#!/usr/bin/env python3
"""Check Git history with python3 -IB scripts/check-test-first.py BASE HEAD."""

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


def git(*args):
    return subprocess.check_output(["git", *args])


def changes(before, after):
    """Map each changed path to its (mode, blob) pair before and after."""
    fields = git("diff-tree", "-r", "--raw", "--no-commit-id", "--no-abbrev", "--no-renames", "-z",
                 before, after).split(b"\0")
    result = {}
    for header, path in zip(fields[::2], fields[1::2]):
        old_mode, new_mode, old_blob, new_blob, _ = header[1:].decode("ascii").split()
        result[os.fsdecode(path)] = ((old_mode, old_blob), (new_mode, new_blob))
    return result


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


def is_test_path(path):
    return "tests" in path.split("/")[:-1] or path.endswith("/tests.rs") or (
        path.startswith("web/") and re.search(r"\.(?:test|spec)\.[cm]?[jt]sx?$", path)
    )


def sections(path, mode, blob):
    if mode == "000000":
        return (), Counter()
    if mode.startswith("100"):
        if path.endswith(".rs"):
            return rust_sections(git("cat-file", "blob", blob).decode("utf-8", "surrogateescape"))
        if path.startswith("scripts/") and path.endswith((".py", ".sh")):
            source = git("cat-file", "blob", blob).decode("utf-8", "surrogateescape")
            matches = list(SELF_TEST.finditer(source))
            fixtures = Counter(line.strip() for match in matches for line in match[0].splitlines()[1:]
                               if line.strip() and not line.lstrip().startswith("#"))
            return outside(source, (match.span() for match in matches)), fixtures
    return (blob,), Counter()


def classify(diff):
    tests, code = [], []
    removed_tests = {old for path, (old, new) in diff.items()
                     if is_test_path(path) and new[0] == "000000"}
    for path, (old, new) in diff.items():
        if is_test_path(path):
            if old[0] == "000000":
                if new not in removed_tests:
                    tests.append(path)
            elif path.endswith(".rs") and new[0].startswith("100"):
                _, old_tests = sections(path, *old)
                _, new_tests = sections(path, *new)
                if new_tests - old_tests:
                    tests.append(path)
            continue
        if path.endswith((".md", ".rst", ".adoc")):
            continue
        before, old_tests = sections(path, *old)
        after, new_tests = sections(path, *new)
        if new_tests - old_tests:
            tests.append(path)
        if before != after or (before and after and old[0] != new[0]):
            code.append(path)
    return tests, code


def undoes(commit, diff, earlier, original):
    # A repair must occur on a descendant and undo both sides of the mixed commit.
    if not original.keys() <= diff.keys():
        return False
    ancestry = subprocess.run(["git", "merge-base", "--is-ancestor", earlier, f"{commit}^"])
    if ancestry.returncode == 1:
        return False
    ancestry.check_returncode()
    if all(diff[path][1] == old for path, (old, _) in original.items()):
        return True
    # A clean Git revert can keep unrelated edits in the same file. Reconstruct its
    # tree with the original commit as the merge base and verify the stored result.
    if diff.keys() != original.keys():
        return False
    reverse = subprocess.run(
        ["git", "merge-tree", "--write-tree", "--no-messages", f"--merge-base={earlier}",
         f"{commit}^", f"{earlier}^"], capture_output=True,
    )
    if reverse.returncode == 1:
        return False
    reverse.check_returncode()
    return reverse.stdout.strip() == git("rev-parse", f"{commit}^{{tree}}").strip()


def check(base, head):
    base, head = (git("rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}").decode().strip()
                  for ref in (base, head))
    # This set excludes everything reachable from the base even for criss-cross merges.
    commits = git("rev-list", "--no-merges", "--topo-order", "--reverse", f"{base}..{head}").split()
    violations = {}
    repaired = 0
    for commit in map(bytes.decode, commits):
        diff = changes(f"{commit}^", commit)
        restored = set()
        for earlier, (original, _, _) in list(violations.items()):
            if undoes(commit, diff, earlier, original):
                restored.update(original)
                del violations[earlier]
                repaired += 1
        message = git("show", "-s", "--format=%B", commit).decode("utf-8", "replace")
        if any((waiver := WAIVER.fullmatch(line)) and waiver[1].strip()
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
    print(f"test-first: OK ({len(commits)} non-merge commits checked, {repaired} reverted)")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(check(*sys.argv[1:]))
