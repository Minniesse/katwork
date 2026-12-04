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

    def git(self, *args):
        return subprocess.run(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
             "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null", *args],
            cwd=self.root, check=True, capture_output=True, text=True,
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
        self.git("revert", "--no-edit", mixed)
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
        self.commit(f"Revert {mixed[:7]} and its follow-up")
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


if __name__ == "__main__":
    unittest.main(verbosity=2)
