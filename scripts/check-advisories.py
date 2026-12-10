"""Check both Cargo workspaces and export their RustSec IDs for issue reporting."""
import sys


def check_ignores(entries, today):
    raise NotImplementedError


def advisory_ids(diagnostics):
    raise NotImplementedError


self_test = None


if __name__ == "__main__" and sys.argv[1:] == ["--self-test"]:
    self_test()
