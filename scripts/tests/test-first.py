"""Exercise the check against real commit ranges in disposable Git repositories."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CHECK = Path(__file__).resolve().parents[1] / "check-test-first.py"
SOURCE = "src/lib.rs"
PRODUCTION = "pub fn value() -> u8 { 1 }\n"
FIX = "pub fn value() -> u8 { 2 }\n"
TEST = "#[test]\nfn checks_value() { assert_eq!(value(), 2); }\n"
TEST_PATH = "tests/value.rs"
OPT_OUT = "test-first: n/a (The dependency upgrade breaks the old test API.)"


class TestFirst(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.git("init", "-q", "--template=", "--initial-branch=main")
        self.write(SOURCE, PRODUCTION)
        self.base = self.commit("Base")

    def git(self, *args, check=True):
        return subprocess.run(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
             "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null", *args],
            cwd=self.root, check=check, capture_output=True, text=True,
        ).stdout.strip()

    def write(self, path, content):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(content, encoding="utf-8")

    def commit(self, message):
        self.git("add", "-A")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def expect(self, status, *, violation=None, path=None, base=None):
        result = subprocess.run(
            [sys.executable, "-IB", str(CHECK), base or self.base, "HEAD"],
            cwd=self.root, capture_output=True, text=True,
        )
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, status, output)
        if violation is not None:
            self.assertIn(violation[:12], output)
            self.assertIn(path, output)
        return output

    def mixed(self, message="Add code and its test"):
        self.write(SOURCE, FIX)
        self.write(TEST_PATH, TEST)
        return self.commit(message)

    def test_file_and_code_fail_in_the_same_commit(self):
        mixed = self.mixed()
        self.expect(1, violation=mixed, path=TEST_PATH)

    def test_test_commit_then_code_passes(self):
        self.write(TEST_PATH, TEST)
        self.commit("Add failing test")
        self.write(SOURCE, FIX)
        self.commit("Fix return value")
        self.expect(0)

    def test_opt_out_requires_a_standalone_line_with_nonempty_reason(self):
        self.mixed(f"Upgrade dependency\n\n{OPT_OUT}")
        self.expect(0)

    def test_empty_opt_out_does_not_waive_violation(self):
        mixed = self.mixed("Add code and test\n\ntest-first: n/a ( )")
        self.expect(1, violation=mixed, path=TEST_PATH)

    def test_opt_out_quoted_in_prose_does_not_waive_violation(self):
        mixed = self.mixed(f"Add code and test\n\nFor a waiver, write {OPT_OUT}")
        self.expect(1, violation=mixed, path=TEST_PATH)

    def diverge(self):
        """Leave the PR branch `side` and the current base `main` with independent work."""
        self.git("branch", "side")
        self.write("README.md", "Main branch\n")
        current_base = self.commit("Advance the base branch")
        self.git("switch", "-q", "side")
        self.write("notes.md", "Side branch\n")
        self.commit("Advance the PR branch")
        return current_base

    def test_clean_merge_of_the_base_passes(self):
        current_base = self.diverge()
        self.git("merge", "--no-ff", "--no-edit", "main")
        self.expect(0, base=current_base)

    def test_clean_merge_of_base_work_with_tests_and_code_passes(self):
        self.git("branch", "side")
        self.mixed("Base work with its own test (waived upstream)\n\ntest-first: n/a (Fixture.)")
        current_base = self.git("rev-parse", "HEAD")
        self.git("switch", "-q", "side")
        self.write("notes.md", "Side branch\n")
        self.commit("Advance the PR branch")
        self.git("merge", "--no-ff", "--no-edit", "main")
        self.expect(0, base=current_base)

    def test_merge_that_adds_a_test_and_code_fails(self):
        current_base = self.diverge()
        self.git("merge", "--no-ff", "--no-commit", "main")
        merge = self.mixed("Resolve the merge with code and test")
        self.expect(1, violation=merge, path=TEST_PATH, base=current_base)

    def test_merge_side_commits_are_checked(self):
        current_base = self.diverge()
        self.git("switch", "-qc", "nested")
        self.write(SOURCE, FIX)
        self.write("tests/second.rs", "#[test]\nfn second() {}\n")
        mixed = self.commit("Add another test with a code edit")
        self.git("switch", "-q", "side")
        self.git("merge", "--no-ff", "--no-commit", "nested")
        self.commit("Merge nested branch")
        self.expect(1, violation=mixed, path="tests/second.rs", base=current_base)

    MODULE = ("pub fn f() -> u8 { 1 }\n#[cfg(test)]\nmod tests {\n    #[test]\n"
              "    fn base() {\n        assert_eq!(1, 1);\n    }\n}\npub fn after() -> u8 { 0 }\n")

    def add_test(self, name):
        body = f"    #[test]\n    fn {name}() {{\n        assert!(true);\n    }}\n"
        return self.MODULE.replace("}\npub fn after", body + "}\npub fn after")

    def conflict(self, other):
        """Start a merge of `other` that stops on conflicts, as a builder's merge does."""
        self.git("merge", "--no-ff", "--no-commit", other, check=False)

    def test_conflicting_tests_kept_by_a_merge_are_not_new(self):
        self.write(SOURCE, self.MODULE)
        base = self.commit("Add module with a test")
        self.git("branch", "side")
        self.write(SOURCE, self.add_test("main_t"))
        current_base = self.commit("Main adds a test")
        self.git("switch", "-q", "side")
        self.write(SOURCE, self.add_test("pr_t"))
        self.commit("PR adds a test")
        self.conflict("main")
        self.write(SOURCE, self.add_test("main_t").replace("}\npub fn after", "    #[test]\n"
                   "    fn pr_t() {\n        assert!(true);\n    }\n}\npub fn after"))
        self.commit("Merge main")
        self.expect(0, base=current_base)

    def test_conflicting_test_files_and_code_resolved_from_parents_pass(self):
        self.write(SOURCE, PRODUCTION)
        self.write("tests/it.rs", "#[test]\nfn base() {}\n")
        base = self.commit("Add test file")
        self.git("branch", "side")
        self.write("tests/it.rs", "#[test]\nfn base() {}\n#[test]\nfn main_t() {}\n")
        self.write(SOURCE, "pub fn value() -> u8 { 5 }\n")
        current_base = self.commit("Main adds a test and edits the code")
        self.git("switch", "-q", "side")
        self.write("tests/it.rs", "#[test]\nfn base() {}\n#[test]\nfn pr_t() {}\n")
        self.write(SOURCE, "pub fn value() -> u8 { 6 }\n")
        self.commit("PR adds a test and edits the code\n\ntest-first: n/a (Fixture: a conflict needs both edits.)")
        self.conflict("main")
        self.write("tests/it.rs", "#[test]\nfn base() {}\n#[test]\nfn main_t() {}\n"
                   "#[test]\nfn pr_t() {}\n")
        self.write(SOURCE, "pub fn value() -> u8 { 5 }\n")
        self.commit("Merge main")
        self.expect(0, base=current_base)

    def test_conflicted_merge_that_adds_a_test_and_new_code_fails(self):
        base = self.base
        self.git("branch", "side")
        self.write(SOURCE, "pub fn value() -> u8 { 5 }\n")
        current_base = self.commit("Main edits the code")
        self.git("switch", "-q", "side")
        self.write(SOURCE, "pub fn value() -> u8 { 6 }\n")
        self.commit("PR edits the code")
        self.conflict("main")
        self.write(SOURCE, "pub fn value() -> u8 { 9 }\n")
        self.write("tests/v.rs", "#[test]\nfn v() {}\n")
        merge = self.commit("Merge main with a new test and new code")
        self.expect(1, violation=merge, path="tests/v.rs", base=current_base)

    def test_mixed_merge_is_repaired_against_the_automatic_merge(self):
        self.git("branch", "side")
        self.write("src/other.rs", "pub fn other() -> u8 { 1 }\n")
        current_base = self.commit("Main adds a module")
        self.git("switch", "-q", "side")
        self.write("notes.md", "Side branch\n")
        self.commit("Advance the PR branch")
        self.git("merge", "--no-ff", "--no-commit", "main")
        self.write("src/other.rs", "pub fn other() -> u8 { 2 }\n")
        self.write(TEST_PATH, TEST)
        self.commit("Merge main with hand edits")
        self.write("src/other.rs", "pub fn other() -> u8 { 1 }\n")
        (self.root / TEST_PATH).unlink()
        self.commit("Undo the hand edits of the merge\n\ntest-removed: checks_value (Fixture: the revert drops it.)")
        self.write(TEST_PATH, TEST)
        self.commit("Add failing test")
        self.write("src/other.rs", "pub fn other() -> u8 { 2 }\n")
        self.commit("Fix return value")
        self.expect(0, base=current_base)

    def test_revert_of_a_test_swap_with_code_is_clean(self):
        self.write(TEST_PATH, "#[test]\nfn old_one() {}\n")
        base = self.commit("Add test")
        self.write(TEST_PATH, "#[test]\nfn new_one() {}\n")
        self.write(SOURCE, FIX)
        mixed = self.commit("Swap the test and change the code\n\ntest-removed: old_one (Fixture: the swap drops it.)")
        self.git("revert", "--no-commit", mixed)
        self.commit("Revert the swap\n\ntest-removed: new_one (Fixture: the revert drops it.)")
        self.expect(0, base=base)

    def test_lock_bump_hidden_behind_a_dev_dependency_fails(self):
        manifest = '[package]\nname = "x"\n\n[dev-dependencies]\n'
        lock = '[[package]]\nname = "serde"\nversion = "1.0.1"\n'
        self.write("Cargo.toml", manifest)
        self.write("Cargo.lock", lock)
        base = self.commit("Add manifest")
        self.write("Cargo.toml", manifest + 'helper = "1"\n')
        self.write("Cargo.lock", lock.replace("1.0.1", "1.0.9") + '[[package]]\nname = "helper"\nversion = "1.0.0"\n')
        self.write(TEST_PATH, TEST)
        mixed = self.commit("Add a test, a dev-dependency and a serde bump")
        self.expect(1, violation=mixed, path="Cargo.lock", base=base)

    def test_lock_change_without_a_manifest_change_is_code(self):
        self.write("Cargo.lock", '[[package]]\nname = "serde"\nversion = "1.0.1"\n')
        base = self.commit("Add lock")
        self.write("Cargo.lock", '[[package]]\nname = "serde"\nversion = "1.0.9"\n')
        self.write(TEST_PATH, TEST)
        mixed = self.commit("Add a test and bump the lock")
        self.expect(1, violation=mixed, path="Cargo.lock", base=base)

    def test_lock_package_added_without_a_manifest_change_is_code(self):
        lock = '[[package]]\nname = "serde"\nversion = "1.0.1"\n'
        self.write("Cargo.lock", lock)
        base = self.commit("Add lock")
        self.write("Cargo.lock", lock + '[[package]]\nname = "extra"\nversion = "1.0.0"\n')
        self.write(TEST_PATH, TEST)
        mixed = self.commit("Add a test and a locked package")
        self.expect(1, violation=mixed, path="Cargo.lock", base=base)

    def test_comment_in_a_script_is_not_code(self):
        original = "def check():\n    return 1\n\nCASES = [\n]\n"
        self.write("scripts/check.py", original)
        base = self.commit("Install checker")
        self.write("scripts/check.py", "# Fixtures for the first review round.\n" + original.replace(
            "CASES = [\n", "CASES = [\n    ('empty input', 0),\n"))
        self.commit("Add a fixture and a comment")
        self.expect(0, base=base)

    def test_helper_code_in_a_script_still_counts(self):
        original = "def check():\n    return 1\n\nCASES = [\n]\n"
        self.write("scripts/check.py", original)
        base = self.commit("Install checker")
        self.write("scripts/check.py", "def helper():\n    return 2\n\n" + original.replace(
            "CASES = [\n", "CASES = [\n    ('empty input', 0),\n"))
        mixed = self.commit("Add a fixture and a helper")
        self.expect(1, violation=mixed, path="scripts/check.py", base=base)

    def test_new_each_case_in_a_web_test_is_a_new_test(self):
        suite = "it.each([[1, 2]])('adds %i', (a, b) => {});\n"
        self.write("web/src/value.test.ts", suite)
        self.write("web/src/value.ts", "export const value = 1;\n")
        base = self.commit("Add web table test")
        self.write("web/src/value.test.ts", suite.replace("[[1, 2]]", "[[1, 2], [3, 4]]"))
        self.write("web/src/value.ts", "export const value = 2;\n")
        mixed = self.commit("Add a table row with a code edit")
        self.expect(1, violation=mixed, path="web/src/value.test.ts", base=base)

    def test_regex_test_call_in_a_web_test_is_not_a_case(self):
        suite = "it('one', () => { expect(1); });\n"
        self.write("web/src/value.test.ts", suite)
        self.write("web/src/value.ts", "export const value = 1;\n")
        base = self.commit("Add web test")
        self.write("web/src/value.test.ts", suite.replace("expect(1);", "expect(/a/.test('abc'));"))
        self.write("web/src/value.ts", "export const value = 2;\n")
        self.commit("Add a regex check and edit the code")
        self.expect(0, base=base)

    def test_moving_a_file_with_a_test_module_is_not_a_new_test(self):
        self.write("src/a.rs", "pub fn a() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n"
                   "    fn t_a() {}\n}\n")
        self.write(SOURCE, "mod a;\n")
        base = self.commit("Add module a")
        self.git("mv", "src/a.rs", "src/b.rs")
        self.write(SOURCE, "mod b;\n")
        self.commit("Rename module a to b")
        self.expect(0, base=base)

    def test_moving_an_existing_test_to_a_new_module_is_not_a_new_test(self):
        module = "pub fn a() {}\n"
        test = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t_a() {}\n}\n"
        self.write("src/a.rs", module + test)
        self.write(SOURCE, "mod a;\n")
        base = self.commit("Add module a")
        self.write("src/a.rs", module)
        self.write("src/b.rs", test)
        self.write(SOURCE, "mod a;\nmod b;\n")
        self.commit("Split the tests out of module a")
        self.expect(0, base=base)

    def test_renamed_nameless_test_file_is_not_a_new_test(self):
        self.write("tests/data.json", "{}\n")
        base = self.commit("Add test data")
        self.git("mv", "tests/data.json", "tests/moved.json")
        self.write(SOURCE, FIX)
        self.commit("Move the test data and change the code")
        self.expect(0, base=base)

    def test_new_test_in_a_new_module_still_fails(self):
        self.write("src/b.rs", "pub fn b() {}\n" + TEST)
        self.write(SOURCE, "mod b;\n")
        mixed = self.commit("Add module b with a test")
        self.expect(1, violation=mixed, path="src/b.rs")

    def test_dev_dependency_and_lock_are_test_side(self):
        manifest = '[package]\nname = "x"\n\n[dependencies]\n\n[dev-dependencies]\n'
        self.write("Cargo.toml", manifest)
        self.write("Cargo.lock", "# lock\n")
        base = self.commit("Add manifest")
        self.write("Cargo.toml", manifest + 'helper = "1"\n')
        self.write("Cargo.lock", "# lock\nhelper\n")
        self.write(TEST_PATH, TEST)
        self.commit("Add a test and its dev-dependency")
        self.expect(0, base=base)

    def test_runtime_dependency_with_a_test_fails(self):
        manifest = '[package]\nname = "x"\n\n[dependencies]\n\n[dev-dependencies]\n'
        self.write("Cargo.toml", manifest)
        base = self.commit("Add manifest")
        self.write("Cargo.toml", manifest.replace("[dependencies]\n", '[dependencies]\nhelper = "1"\n'))
        self.write(TEST_PATH, TEST)
        mixed = self.commit("Add a test and a runtime dependency")
        self.expect(1, violation=mixed, path="Cargo.toml", base=base)

    def test_timing_allow_entry_is_test_side(self):
        self.write("scripts/test-timing-allow.txt", "existing::test\n")
        base = self.commit("Add allow list")
        self.write("scripts/test-timing-allow.txt", "existing::test\nnew::test\n")
        self.write(TEST_PATH, TEST)
        self.commit("Add a test and its allow entry")
        self.expect(0, base=base)

    def test_failure_hint_placeholder_does_not_waive(self):
        mixed = self.mixed("Add code and test\n\ntest-first: n/a (<reason>)")
        self.expect(1, violation=mixed, path=TEST_PATH)

    def test_new_case_in_an_existing_web_test_file_is_a_new_test(self):
        suite = "it('one', () => {});\n"
        self.write("web/src/value.test.ts", suite)
        self.write("web/src/value.ts", "export const value = 1;\n")
        base = self.commit("Add web test")
        self.write("web/src/value.test.ts", suite + "it('two', () => {});\n")
        self.write("web/src/value.ts", "export const value = 2;\n")
        mixed = self.commit("Add a web case with a code edit")
        self.expect(1, violation=mixed, path="web/src/value.test.ts", base=base)

    def test_editing_a_web_test_case_body_is_not_a_new_test(self):
        suite = "it('one', () => { expect(1); });\n"
        self.write("web/src/value.test.ts", suite)
        self.write("web/src/value.ts", "export const value = 1;\n")
        base = self.commit("Add web test")
        self.write("web/src/value.test.ts", suite.replace("1", "2"))
        self.write("web/src/value.ts", "export const value = 2;\n")
        self.commit("Edit a web case and its code")
        self.expect(0, base=base)

    def test_renamed_test_file_with_an_edit_is_not_a_new_test(self):
        self.write(TEST_PATH, TEST)
        base = self.commit("Add test")
        self.git("mv", TEST_PATH, "tests/renamed.rs")
        self.write("tests/renamed.rs", TEST + "// moved\n")
        self.write(SOURCE, FIX)
        self.commit("Rename the test file and change the code")
        self.expect(0, base=base)

    def test_revert_that_leaves_other_code_is_not_a_repair(self):
        mixed = self.mixed()
        self.write(SOURCE, "pub fn value() -> u8 { 3 }\n")
        (self.root / TEST_PATH).unlink()
        self.commit("Drop the test and change the code again")
        self.expect(1, violation=mixed, path=TEST_PATH)

    def test_cfg_test_file_with_helper_and_test_is_test_only(self):
        support = "#![cfg(test)]\nuse std::fmt;\npub fn fixture() {}\n" + TEST
        self.write("src/support.rs", support)
        self.write(SOURCE, FIX)
        mixed = self.commit("Add test-only module and change code")
        self.expect(1, violation=mixed, path="src/support.rs")
        self.git("reset", "-q", "--hard", "HEAD~1")
        self.write("src/support.rs", support)
        self.commit("Add test-only module")
        self.expect(0)

    def test_forward_revert_then_test_then_code_passes(self):
        context = "".join(f"pub fn other_{n}() {{}}\n" for n in range(6))
        self.write(SOURCE, PRODUCTION + context)
        self.commit("Set up independent functions")
        self.write(SOURCE, FIX + context)
        self.write(TEST_PATH, TEST)
        mixed = self.commit("Add code and its test")
        context += "pub fn unrelated() {}\n"
        self.write(SOURCE, FIX + context)
        self.commit("Add unrelated function in the same source file")
        self.git("revert", "--no-commit", mixed)
        self.commit("Revert the mixed commit\n\ntest-removed: checks_value (Fixture: the revert drops it.)")
        self.write(TEST_PATH, TEST)
        self.commit("Restore failing test")
        self.write(SOURCE, FIX + context)
        self.commit("Restore fix")
        self.expect(0)

    def test_manual_range_revert_then_test_then_code_passes(self):
        mixed = self.mixed()
        self.write(SOURCE, "pub fn value() -> u8 { 3 }\n")
        self.commit("Revise the fix")
        self.write(SOURCE, PRODUCTION)
        (self.root / TEST_PATH).unlink()
        self.commit(f"Revert {mixed[:7]} and its follow-up\n\ntest-removed: checks_value (Fixture: the revert drops it.)")
        self.write(TEST_PATH, TEST)
        self.commit("Restore failing test")
        self.write(SOURCE, FIX)
        self.commit("Restore fix")
        self.expect(0)

    def test_revert_message_alone_does_not_clear_violation(self):
        mixed = self.mixed()
        (self.root / TEST_PATH).unlink()
        self.commit(f"Revert {mixed}\n\nThis reverts commit {mixed}.")
        self.expect(1, violation=mixed, path=TEST_PATH)

    def test_mixed_replay_is_a_new_violation(self):
        mixed = self.mixed()
        self.git("revert", "--no-edit", mixed)
        replay = self.mixed("Replay code and test together")
        output = self.expect(1, violation=replay, path=TEST_PATH)
        self.assertNotIn(mixed[:12], output)

    def test_rust_test_attributes_in_existing_files(self):
        for attribute in ("#[test]", "#[tokio::test(start_paused = true)]",
                          '#[sqlx::test(migrations = "migrations")]'):
            with self.subTest(attribute=attribute):
                before = self.git("rev-parse", "HEAD")
                self.write(SOURCE, FIX + f"\n#[ignore]\n{attribute}\nasync fn inline_probe() {{}}\n")
                mixed = self.commit(f"Add inline probe with {attribute}")
                self.expect(1, violation=mixed, path=SOURCE, base=before)
                self.git("revert", "--no-edit", mixed)

    def test_inline_test_and_test_only_support_can_land_together(self):
        self.write(SOURCE, PRODUCTION + "\n#[cfg(test)]\nmod tests {\n"
                   "    use super::*;\n    " + TEST.replace("\nfn", "\n    fn") + "}\n")
        self.write("src/support.rs", "#![cfg(test)]\npub fn fixture() {}\n")
        self.commit("Add tests and test-only support")
        self.expect(0)

    def test_editing_an_existing_test_is_not_a_new_test(self):
        self.write(SOURCE, PRODUCTION + TEST)
        base = self.commit("Add inline test")
        self.write(SOURCE, FIX + TEST.replace("2", "3"))
        self.commit("Edit production code and an existing test")
        self.expect(0, base=base)

    def test_rust_attribute_text_in_literals_and_comments_is_not_a_test(self):
        self.write(SOURCE, FIX + 'const EXAMPLE: &str = r#"\n' + TEST + '"#;\n'
                   "/* example only\n" + TEST + "*/\n")
        self.commit("Document test syntax in a string and comment")
        self.expect(0)

    def test_self_test_fixtures_can_land_before_shell_and_python_changes(self):
        for path, original, fixture in (
            ("scripts/check.sh", "check() { return 1; }\nself_test() {\n}\n",
             "check() { return 1; }\nself_test() {\n  case_ 0 'empty input'\n}\n"),
            ("scripts/check.py", "def check():\n    return 1\n\nCASES = [\n]\n",
             "def check():\n    return 1\n\nCASES = [\n    ('empty input', 0),\n]\n"),
        ):
            with self.subTest(path=path):
                self.write(path, original)
                base = self.commit("Install checker")
                self.write(path, fixture)
                self.commit("Add self-test fixture")
                self.write(path, fixture.replace("return 1", "return 0"))
                self.commit("Fix checker")
                self.expect(0, base=base)
                self.write(path, fixture.replace("return 1", "return 0")
                           .replace("empty input", "invalid input"))
                self.write(SOURCE, FIX if path.endswith(".sh") else PRODUCTION)
                mixed = self.commit("Add another fixture with production code")
                self.expect(1, violation=mixed, path=path, base=base)

    def test_readme_changes_can_land_with_new_tests(self):
        self.write(TEST_PATH, TEST)
        self.write("README.md", "How to run the tests\n")
        self.commit("Add tests and document the command")
        self.expect(0)

    THREE = "".join(f"#[test]\nfn dropped_{n}() {{}}\n" for n in "abc")

    def three_red_tests(self):
        self.write(TEST_PATH, self.THREE)
        return self.commit("Add three failing tests")

    def drop_three(self, trailer):
        """The real case: a fix waived with test-first: n/a deletes the three tests."""
        self.write(SOURCE, FIX)
        (self.root / TEST_PATH).unlink()
        return self.commit(f"Fix return value\n\n{OPT_OUT}\n{trailer}")

    def test_waiver_does_not_cover_removed_tests(self):
        base = self.three_red_tests()
        dropped = self.drop_three("")
        output = self.expect(1, violation=dropped, path="dropped_a", base=base)
        for name in ("dropped_b", "dropped_c"):
            self.assertIn(name, output)

    def test_every_removed_test_named_passes(self):
        base = self.three_red_tests()
        self.drop_three("".join(f"test-removed: dropped_{n} (Fixture: duplicate coverage.)\n" for n in "abc"))
        self.expect(0, base=base)

    def test_one_removal_line_missing_names_that_test(self):
        base = self.three_red_tests()
        dropped = self.drop_three("".join(f"test-removed: dropped_{n} (Fixture: duplicate.)\n" for n in "ab"))
        output = self.expect(1, violation=dropped, path="dropped_c", base=base)
        self.assertNotIn("dropped_a", output)

    def test_removal_line_needs_a_reason(self):
        base = self.three_red_tests()
        dropped = self.drop_three("test-removed: dropped_a ( )\n")
        self.expect(1, violation=dropped, path="dropped_a", base=base)

    def test_moving_tests_to_another_file_is_not_a_removal(self):
        base = self.three_red_tests()
        self.git("mv", TEST_PATH, "tests/moved.rs")
        self.commit("Move the tests")
        self.write("tests/moved.rs", self.THREE.replace("{}", "{ assert!(true); }"))
        self.commit("Edit the moved tests")
        self.expect(0, base=base)

    def test_removing_an_inline_async_test_fails(self):
        self.write(SOURCE, PRODUCTION + "#[tokio::test]\nasync fn inline_one() {}\n")
        base = self.commit("Add inline async test")
        self.write(SOURCE, PRODUCTION)
        dropped = self.commit("Drop the async test")
        self.expect(1, violation=dropped, path="inline_one", base=base)

    def shared_test(self, number):
        return f"#[test]\nfn shared() {{ let _ = {number}; }}\n"

    def test_conflicted_merge_dropping_a_duplicate_name_fails(self):
        self.write("tests/a.rs", self.shared_test(0))
        self.write("tests/b.rs", self.shared_test(0))
        self.commit("Add two files with the same test name")
        self.git("branch", "side")
        self.write("tests/a.rs", self.shared_test(1))
        self.write("tests/b.rs", self.shared_test(1))
        current_base = self.commit("Main edits both bodies")
        self.git("switch", "-q", "side")
        self.write("tests/a.rs", self.shared_test(2))
        self.write("tests/b.rs", self.shared_test(2))
        self.commit("PR edits both bodies")
        self.conflict("main")
        self.write("tests/a.rs", self.shared_test(3))
        (self.root / "tests/b.rs").unlink()
        merge = self.commit("Merge main and keep one copy")
        self.expect(1, violation=merge, path="shared", base=current_base)

    FILLER = "".join(f"// filler line {n}\n" for n in range(30))

    def test_moving_a_test_while_resolving_a_conflict_is_not_a_removal(self):
        self.write("tests/a.rs", self.FILLER + self.shared_test(0))
        self.commit("Add test")
        self.git("branch", "side")
        self.write("tests/a.rs", self.FILLER + self.shared_test(1))
        current_base = self.commit("Main edits the body")
        self.git("switch", "-q", "side")
        self.write("tests/a.rs", self.FILLER + self.shared_test(2))
        self.commit("PR edits the body")
        self.conflict("main")
        (self.root / "tests/a.rs").unlink()
        self.write("tests/moved.rs", self.FILLER + self.shared_test(1))
        self.commit("Merge main and move the test")
        self.expect(0, base=current_base)

    def test_unrelated_conflict_does_not_ask_again_for_an_applied_removal(self):
        filler = "".join(f"// filler {n}\n" for n in range(8))
        body = lambda number: ("#[test]\nfn gone() {}\n" + filler +
                               f"#[test]\nfn keep() {{ let _ = {number}; }}\n")
        self.write("tests/a.rs", body(0))
        self.commit("Add two tests")
        self.git("branch", "side")
        self.write("tests/a.rs", body(1).replace("#[test]\nfn gone() {}\n", ""))
        current_base = self.commit("Main drops a test and edits another\n\ntest-removed: gone (Fixture: obsolete.)")
        self.git("switch", "-q", "side")
        self.write("tests/a.rs", body(2))
        self.commit("PR edits the other test")
        self.conflict("main")
        self.write("tests/a.rs", body(9).replace("#[test]\nfn gone() {}\n", ""))
        self.commit("Merge main")
        self.expect(0, base=current_base)

    def test_octopus_merge_is_rejected(self):
        self.write(TEST_PATH, TEST)
        self.commit("Add test")
        for name in ("one", "two"):
            self.git("switch", "-qc", name, "main")
            self.write(f"{name}.md", name)
            self.commit(f"Add {name}")
        self.git("switch", "-q", "main")
        base = self.git("rev-parse", "HEAD")
        self.git("merge", "--no-ff", "--no-commit", "one", "two")
        (self.root / TEST_PATH).unlink()
        self.commit("Octopus merge that drops a test")
        output = self.expect(1, base=base)
        self.assertIn("octopus", output)

    def test_removing_a_qualified_test_function_fails(self):
        for qualifier in ("const fn", "unsafe fn", 'extern "C" fn', "pub(crate) async fn"):
            with self.subTest(qualifier=qualifier):
                self.write(SOURCE, PRODUCTION + f"#[test]\n{qualifier} probe() {{}}\n")
                before = self.commit(f"Add a {qualifier} test")
                self.write(SOURCE, PRODUCTION)
                dropped = self.commit(f"Drop the {qualifier} test")
                self.expect(1, violation=dropped, path="probe", base=before)

    def test_raw_string_text_does_not_stand_in_for_a_removed_test(self):
        self.write(SOURCE, PRODUCTION + self.shared_test(0))
        before = self.commit("Add test")
        self.write(SOURCE, PRODUCTION + 'const S: &[u8] = br#"quote " #[test] fn shared() {} " end"#;\n')
        dropped = self.commit("Replace the test with a raw string")
        self.expect(1, violation=dropped, path="shared", base=before)

    def test_failure_text_shows_the_line_to_add_and_names_renames(self):
        base = self.three_red_tests()
        self.drop_three("")
        output = self.expect(1, base=base)
        self.assertIn("test-removed: dropped_a (<reason>)", output)
        self.assertIn("renamed", output)

    def test_reverting_a_test_added_in_the_same_range_needs_its_line(self):
        self.write("tests/one.rs", "#[test]\nfn t_one() {}\n")
        self.commit("Add test")
        (self.root / "tests/one.rs").unlink()
        reverted = self.commit("Revert the test")
        self.expect(1, violation=reverted, path="t_one", base=self.base)
        self.git("commit", "-q", "--amend", "-m", "Revert the test\n\ntest-removed: t_one (Fixture: reverted.)")
        self.expect(0, base=self.base)

    def test_tests_added_in_the_range_and_dropped_by_a_waived_commit_fail(self):
        self.write(TEST_PATH, self.THREE)
        self.commit("Add three failing tests")
        self.write(SOURCE, FIX)
        (self.root / TEST_PATH).unlink()
        dropped = self.commit(f"Fix return value\n\n{OPT_OUT}")
        output = self.expect(1, violation=dropped, path="dropped_a", base=self.base)
        for name in ("dropped_b", "dropped_c"):
            self.assertIn(name, output)
        lines = "".join(f"test-removed: dropped_{n} (Fixture: obsolete.)\n" for n in "abc")
        self.git("commit", "-q", "--amend", "-m", f"Fix return value\n\n{OPT_OUT}\n{lines}")
        self.expect(0, base=self.base)

    def test_independent_conflict_hunks_with_same_named_tests_are_a_known_limit(self):
        # Known limit (docstring): the check reads a conflicted file as two whole-file views, so
        # keeping one of two same-named tests added on opposite sides in separate hunks passes.
        shared = "#[test]\nfn shared() {}\n"
        build = lambda alpha, beta: alpha + self.FILLER + beta
        self.write("tests/it.rs", build("pub fn alpha_helper() {}\n", "pub fn beta_helper() {}\n"))
        self.commit("Add helpers")
        self.git("branch", "side")
        self.write("tests/it.rs", build(shared, "pub fn beta_helper() { 1 }\n"))
        current_base = self.commit("Main adds alpha's test")
        self.git("switch", "-q", "side")
        self.write("tests/it.rs", build("pub fn alpha_helper() { 2 }\n", shared))
        self.commit("PR adds beta's test")
        self.conflict("main")
        self.write("tests/it.rs", build("pub fn alpha_helper() { 2 }\n", shared))
        self.commit("Merge main and keep only beta's test")
        self.expect(0, base=current_base)

    def test_a_conflict_counts_the_tests_of_both_sides(self):
        for kept, dropped in (("side_t", "main_t"), ("main_t", "side_t")):
            with self.subTest(dropped=dropped):
                self.git("reset", "-q", "--hard", self.base)
                self.write("tests/it.rs", "pub fn helper() {}\n")
                self.commit("Add helper")
                self.git("branch", "-qf", "side")
                self.write("tests/it.rs", "#[test]\nfn main_t() {}\n")
                current_base = self.commit("Main adds main_t")
                self.git("switch", "-q", "side")
                self.write("tests/it.rs", "#[test]\nfn side_t() {}\n")
                self.commit("PR adds side_t")
                self.conflict("main")
                self.write("tests/it.rs", f"#[test]\nfn {kept}() {{}}\n")
                merge = self.commit(f"Merge main and drop {dropped}")
                self.expect(1, violation=merge, path=dropped, base=current_base)
                self.git("switch", "-q", "main")

    def test_a_long_raw_string_delimiter_is_not_a_test(self):
        self.write(SOURCE, PRODUCTION + self.shared_test(0))
        before = self.commit("Add test")
        hashes = "#" * 38
        self.write(SOURCE, PRODUCTION + f'const S: &[u8] = br{hashes}"quote " #[test] fn shared() {{}} " end"{hashes};\n')
        dropped = self.commit("Replace the test with a long raw string")
        self.expect(1, violation=dropped, path="shared", base=before)

    def test_a_test_moved_between_two_conflict_hunks_is_not_removed(self):
        shared = lambda number: f"#[test]\nfn shared() {{ assert_eq!(2 * {number}, 4); }}\n"
        build = lambda alpha, beta: alpha + self.FILLER + beta
        self.write("tests/it.rs", build(shared(2), "fn helper() -> i32 { 4 }\n"))
        self.commit("Add a test and a helper")
        self.git("branch", "side")
        self.write("tests/it.rs", build("// moved\n", shared(2)))
        current_base = self.commit("Main moves the test")
        self.git("switch", "-q", "side")
        self.write("tests/it.rs", build(shared(3), "fn helper() -> i32 { 3 }\n"))
        self.commit("PR edits both")
        self.conflict("main")
        self.write("tests/it.rs", build("// moved\n", shared(3)))
        self.commit("Merge main and keep the moved test")
        self.expect(0, base=current_base)

    def attribute_and_function_conflict(self):
        docs = "".join(f"/// doc {n}\n" for n in range(12))
        build = lambda attribute, name: f"{attribute}\n{docs}fn {name}() {{}}\n"
        self.write("tests/it.rs", build("#[inline]", "helper"))
        self.commit("Add helper")
        self.git("branch", "side")
        self.write("tests/it.rs", build("#[test]", "main_test"))
        current_base = self.commit("Main makes a test")
        self.git("switch", "-q", "side")
        self.write("tests/it.rs", build("#[allow(dead_code)]", "side_helper"))
        self.commit("PR renames the helper")
        self.conflict("main")
        return build, current_base

    def test_taking_main_whole_after_an_attribute_conflict_keeps_its_test(self):
        build, current_base = self.attribute_and_function_conflict()
        self.write("tests/it.rs", build("#[test]", "main_test"))
        self.commit("Merge main, keep its test")
        self.expect(0, base=current_base)

    def test_pairing_main_attribute_with_the_other_function_loses_its_test(self):
        build, current_base = self.attribute_and_function_conflict()
        self.write("tests/it.rs", build("#[test]", "side_helper"))
        merge = self.commit("Merge main, mix the two sides")
        self.expect(1, violation=merge, path="main_test", base=current_base)


if __name__ == "__main__":
    unittest.main(verbosity=2)
