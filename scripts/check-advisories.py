"""Check both Cargo workspaces and export their RustSec IDs for issue reporting."""
import sys


def check_ignores(entries, today):
    raise NotImplementedError


def advisory_ids(diagnostics):
    raise NotImplementedError


self_test = None


def self_test():
    from datetime import date

    today = date(2026, 12, 10)
    entry = {"id": "RUSTSEC-2026-0367", "reason": "Reader unused, see #167", "expiry": "2027-03-10"}
    check_ignores([entry], today)
    for invalid in (
        entry["id"], {"id": entry["id"], "reason": entry["reason"]},
        dict(entry, expiry="P90D"), dict(entry, expiry="2027-03-11"),
        dict(entry, reason="No tracking issue"), dict(entry, reason="#167"),
    ):
        try:
            check_ignores([invalid], today)
        except ValueError:
            continue
        raise AssertionError(f"accepted invalid ignore: {invalid!r}")

    finding = {"type": "diagnostic", "fields": {"severity": "error", "advisory": {"id": entry["id"]}}}
    ignored = {"type": "diagnostic", "fields": {"severity": "note", "advisory": {"id": "RUSTSEC-2024-0436"}}}
    unused = {"type": "diagnostic", "fields": {"severity": "warning", "code": "advisory-not-detected"}}
    summary = {"type": "summary", "fields": {"advisories": {"errors": 1}}}
    assert advisory_ids([finding, ignored, unused, summary, finding]) == {entry["id"]}
    try:
        advisory_ids([{"type": "diagnostic", "fields": {"severity": "error", "advisory": {"id": "bad id"}}}])
    except ValueError:
        return
    raise AssertionError("accepted invalid RustSec ID")


if __name__ == "__main__" and sys.argv[1:] == ["--self-test"]:
    self_test()
