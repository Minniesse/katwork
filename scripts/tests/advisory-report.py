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
            local filter=.
            if [[ "$*" == *' --jq '* ]]; then filter=${@: -1}; fi
            # Each line in the fixture is one API response page.
            if [[ " $* " == *' --paginate '* ]]; then
                jq -r "$filter" remote-issues.json
            else
                head -n 1 remote-issues.json | jq -r "$filter"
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
        renamed, legacy, new, concurrent, copied_title = [f"RUSTSEC-2026-{i:04}" for i in range(1, 6)]
        bot = {"login": "github-actions[bot]"}
        marker = f"<!-- rustsec-id: {new} -->"
        first_page = [
            {"number": 2, "state": "closed", "title": f"Advisory: {legacy}", "body": None, "user": bot},
            {"number": 3, "title": f"Advisory: {new}", "body": marker, "user": bot, "pull_request": {}},
            {"number": 5, "title": "Community discussion", "body": marker, "user": {"login": "contributor"}},
            {"number": 6, "title": "Quoted report", "body": f"Excerpt:\n{marker}", "user": bot},
            {"number": 7, "title": "Inline quote", "body": f"{marker} quoted here", "user": bot},
            {"number": 8, "state": "closed", "title": f"Advisory: {copied_title}",
             "body": "Community discussion", "user": {"login": "contributor"}},
        ]
        second_page = [{"number": 1, "state": "closed", "title": "Renamed after triage",
                        "body": f"<!-- rustsec-id: {renamed} -->\r\n\r\nOriginal report", "user": bot}]
        other_run = [{"number": 4, "title": "Concurrent report",
                      "body": f"<!-- rustsec-id: {concurrent} -->", "user": bot}]
        report = yaml.safe_load(WORKFLOW.read_text())["jobs"]["report"]["steps"][-1]["run"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "remote-issues.json").write_text(json.dumps(first_page) + "\n" + json.dumps(second_page) + "\n")
            (root / "created.jsonl").touch()
            (root / "concurrent.json").write_text(json.dumps(other_run) + "\n")
            ids = (renamed, legacy, new, concurrent, copied_title)
            env = dict(os.environ, GITHUB_REPOSITORY="example/repo", ADVISORIES=" ".join(ids))
            subprocess.run(["bash", "-euo", "pipefail", "-c", FAKE_GH + report], cwd=root, env=env, check=True)
            created = [json.loads(line) for line in (root / "created.jsonl").read_text().splitlines()]
        self.assertEqual([issue["title"] for issue in created], [f"Advisory: {new}", f"Advisory: {copied_title}"])
        self.assertEqual(created[0]["body"].splitlines()[0], marker)


if __name__ == "__main__":
    unittest.main()
