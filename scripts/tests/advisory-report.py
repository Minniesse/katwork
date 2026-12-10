"""Exercise the workflow's report step against local GitHub Issues fixtures."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

import yaml


WORKFLOW = Path(__file__).resolve().parents[2] / ".github/workflows/advisories.yml"
FAKE_GH = r'''
gh() {
    case "$1" in
        api)
            [[ "$*" == *'state=all'* ]] || return 1
            if [[ "$*" == *' --jq '* ]]; then
                jq -r "${@: -1}" remote-issues.json
            else
                cat remote-issues.json
            fi
            ;;
        issue)
            [[ "$2" == create ]] || return 1
            local title body
            while (( $# )); do
                case "$1" in
                    --title) title=$2 ;;
                    --body-file) body=$2 ;;
                esac
                shift
            done
            jq -nc --arg title "$title" --rawfile body "$body" '{title: $title, body: $body}' >> created.jsonl
            # Another run opens its issue before this run checks the next ID.
            cat concurrent.json >> remote-issues.json
            ;;
        *) return 1 ;;
    esac
}
'''


class AdvisoryReport(unittest.TestCase):
    def test_report_runs_are_not_cancelled_by_a_concurrency_group(self):
        workflow = yaml.safe_load(WORKFLOW.read_text())
        self.assertNotIn("concurrency", workflow)
        self.assertNotIn("concurrency", workflow["jobs"]["report"])

    def test_report_checks_each_id_before_opening_a_marked_issue(self):
        renamed, legacy, new, concurrent = [f"RUSTSEC-2026-{i:04}" for i in range(1, 5)]
        issues = [
            {"number": 1, "state": "closed", "title": "Renamed after triage",
             "body": f"Original report\n\n<!-- rustsec-id: {renamed} -->"},
            {"number": 2, "state": "closed", "title": f"Advisory: {legacy}", "body": None},
            {"number": 3, "title": f"Advisory: {new}", "body": f"<!-- rustsec-id: {new} -->", "pull_request": {}},
        ]
        other_run = [{"number": 4, "title": "Concurrent report", "body": f"<!-- rustsec-id: {concurrent} -->"}]
        report = yaml.safe_load(WORKFLOW.read_text())["jobs"]["report"]["steps"][-1]["run"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "remote-issues.json").write_text(json.dumps(issues) + "\n")
            (root / "concurrent.json").write_text(json.dumps(other_run) + "\n")
            env = dict(os.environ, GITHUB_REPOSITORY="example/repo", ADVISORIES=" ".join((renamed, legacy, new, concurrent)))
            subprocess.run(["bash", "-euo", "pipefail", "-c", FAKE_GH + report], cwd=root, env=env, check=True)
            created = [json.loads(line) for line in (root / "created.jsonl").read_text().splitlines()]
        self.assertEqual([issue["title"] for issue in created], [f"Advisory: {new}"])
        self.assertIn(f"<!-- rustsec-id: {new} -->", created[0]["body"].splitlines())


if __name__ == "__main__":
    unittest.main()
