"""Run check-fuzz-lock.py on small lock files in a disposable folder."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CHECK = Path(__file__).resolve().parents[1] / "check-fuzz-lock.py"


def lock(**packages):
    return "".join(
        f'[[package]]\nname = "{name}"\nversion = "{version}"\n\n' for name, version in packages.items()
    )


class FuzzLock(unittest.TestCase):
    def run_check(self, product, fuzz):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "fuzz").mkdir()
            (root / "Cargo.lock").write_text(product, encoding="utf-8")
            (root / "fuzz" / "Cargo.lock").write_text(fuzz, encoding="utf-8")
            return subprocess.run(
                [sys.executable, "-IB", str(CHECK)], cwd=root, capture_output=True, text=True
            )

    def test_identical_locks_pass(self):
        result = self.run_check(lock(serde_json="1.0.140", tokio="1.40.0"), lock(serde_json="1.0.140"))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_fuzz_only_package_passes(self):
        result = self.run_check(lock(tokio="1.40.0"), lock(tokio="1.40.0", libfuzzer_sys="0.4.9"))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_drifted_version_fails_naming_the_crate(self):
        result = self.run_check(lock(serde_json="1.0.140", tokio="1.40.0"), lock(serde_json="1.0.100", tokio="1.40.0"))
        self.assertEqual(result.returncode, 1)
        self.assertIn("serde_json ['1.0.100'], product ['1.0.140']", result.stdout)
        self.assertNotIn("tokio", result.stdout)


if __name__ == "__main__":
    unittest.main()
