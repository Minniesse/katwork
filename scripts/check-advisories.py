"""Check both Cargo workspaces and export their RustSec IDs for issue reporting."""
from datetime import date, datetime, timedelta, timezone
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib


ISSUE_REF = re.compile(
    r"(?:https?://github\.com/[\w.-]+/[\w.-]+/issues/|(?:[\w.-]+/[\w.-]+)?#)[1-9][0-9]*\b",
    re.IGNORECASE,
)
CITATION_WORDS = set(
    "see also refer ref refs reference references tracked tracking related github "
    "the issue issues ticket tickets and for more details are".split()
)


def check_ignores(entries, today):
    for entry in entries:
        if not isinstance(entry, dict):
            raise ValueError(f"an advisory ignore needs a reason, issue and expiry: {entry!r}")
        reason = entry.get("reason", "")
        rationale = re.sub(r"https?://[^\s)]+", " ", reason)
        words = re.findall(r"[^\W\d_]{3,}", ISSUE_REF.sub(" ", rationale).casefold())
        if not ISSUE_REF.search(reason) or sum(word not in CITATION_WORDS for word in words) < 3:
            raise ValueError(f"{entry['id']} needs a tracking issue and at least three words of rationale")
        try:
            expiry = date.fromisoformat(entry.get("expiry", ""))
        except (TypeError, ValueError) as error:
            raise ValueError(f"{entry['id']} needs an absolute expiry date") from error
        if expiry > today + timedelta(days=90):
            raise ValueError(f"{entry['id']} expires more than 90 days from today")


def advisory_ids(diagnostics):
    ids = set()
    for diagnostic in diagnostics:
        fields = diagnostic["fields"]
        if diagnostic["type"] != "diagnostic" or fields["severity"] not in ("error", "warning"):
            continue
        if "advisory" in fields:
            advisory = fields["advisory"]["id"]
            if not re.fullmatch(r"RUSTSEC-[0-9]{4}-[0-9]{4,}", advisory):
                raise ValueError(f"unexpected RustSec ID: {advisory!r}")
            ids.add(advisory)
    return ids


def self_test():
    today = date(2026, 12, 10)
    entry = {"id": "RUSTSEC-2026-0367", "reason": "Reader code unused, see #167", "expiry": "2027-03-10"}
    check_ignores([entry], today)
    check_ignores([dict(entry, reason="Reader feature disabled. See GitHub issue #167.")], today)
    for invalid in (
        entry["id"], {"id": entry["id"], "reason": entry["reason"]},
        dict(entry, expiry="P90D"), dict(entry, expiry="2027-03-11"),
        dict(entry, reason="No tracking issue"), dict(entry, reason="#167"),
        dict(entry, reason="See #167"), dict(entry, reason="Tracked in issues #167 and #174."),
        dict(entry, reason="See GitHub issue #167"), dict(entry, reason="Related issue #167"),
        dict(entry, reason="cf. #167"), dict(entry, reason="See the ticket owner/repo#167."),
        dict(entry, reason="See [#167](https://github.com/owner/repo/issues/167)."),
        dict(entry, reason="See GitHub issue #167 for more details."),
        dict(entry, reason="Details are in GitHub issue #167."),
        dict(entry, reason="More details are tracked on owner/repo#167."),
        dict(entry, reason="Unused parser. See #167."),
    ):
        try:
            check_ignores([invalid], today)
        except ValueError:
            continue
        raise AssertionError(f"accepted invalid ignore: {invalid!r}")

    check_ignores([dict(entry, reason="Parser feature disabled (https://github.com/owner/repo/issues/167)")], today)

    finding = {"type": "diagnostic", "fields": {"severity": "error", "advisory": {"id": entry["id"]}}}
    ignored = {"type": "diagnostic", "fields": {"severity": "note", "advisory": {"id": "RUSTSEC-2024-0436"}}}
    unused = {"type": "diagnostic", "fields": {"severity": "warning", "code": "advisory-not-detected"}}
    # A stale lock file fails the scan, and the failure names scripts/sync-locks.sh.
    def stale(*args, **kwargs):
        return subprocess.CompletedProcess(
            args, 101, stderr=json.dumps({"type": "log", "fields": {
                "level": "ERROR", "message": "cannot update the lock file fuzz/Cargo.lock because --locked was passed"}}) + "\n")
    import contextlib, io  # kept here: imports are not tests, this block is
    errors = io.StringIO()
    saved = os.environ.pop("GITHUB_OUTPUT", None)  # the fake scan must not write step outputs
    with contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO()):
        status = scan(run=stale)
    if saved is not None:
        os.environ["GITHUB_OUTPUT"] = saved
    assert status == 1, status
    assert "scripts/sync-locks.sh" in errors.getvalue(), errors.getvalue()

    summary = {"type": "summary", "fields": {"advisories": {"errors": 1}}}
    assert advisory_ids([finding, ignored, unused, summary, finding]) == {entry["id"]}
    try:
        advisory_ids([{"type": "diagnostic", "fields": {"severity": "error", "advisory": {"id": "bad id"}}}])
    except ValueError:
        return
    raise AssertionError("accepted invalid RustSec ID")


STALE_LOCK = "cannot update the lock file"
SYNC_HINT = "A lock file is out of date: run scripts/sync-locks.sh, review and commit both lock files."


def scan(run=subprocess.run):
    with Path("deny.toml").open("rb") as config:
        check_ignores(tomllib.load(config)["advisories"].get("ignore", []), datetime.now(timezone.utc).date())

    ids = set()
    failed = False
    for manifest in ("Cargo.toml", "fuzz/Cargo.toml"):
        print(f"Checking advisories for {manifest}", flush=True)
        result = run([
            "cargo", "deny", "--all-features", "--locked", "--manifest-path", manifest,
            "--config", "deny.toml", "--format", "json", "check", "advisories",
        ], text=True, stderr=subprocess.PIPE)
        print(result.stderr, end="", file=sys.stderr)
        failed |= result.returncode != 0
        if result.returncode != 0 and STALE_LOCK in result.stderr:
            print(f"{manifest}: {SYNC_HINT}", file=sys.stderr)
        try:
            ids.update(advisory_ids(json.loads(line) for line in result.stderr.splitlines()))
        except (ValueError, KeyError) as error:
            print(f"Invalid cargo-deny output for {manifest}: {error}", file=sys.stderr)
            failed = True

    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8") as out:
            print("ids=" + " ".join(sorted(ids)), file=out)
    return int(failed)


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
    else:
        sys.exit(scan())
