#!/usr/bin/env python3
"""Check the workflow rules for the Craft image: python3 -IB scripts/check-craft-ci.py [workflows-dir].

Prints one line per violation and exits 1 if there is any. Rules:
1. No concurrency block may cancel runs (`cancel-in-progress` must be literally false).
2. A craft concurrency group (`katwork-craft*`) uses `queue: max`. craft-image.yml with jobs has one,
   and so does any job named craft-image, craft-sandbox or xlsx-check.
3. Only the `publish` job of craft-image.yml names the `agentos-publish` runner label. Its runs-on is
   exactly [self-hosted, agentos-publish] and its if is exactly the push-to-main condition.
4. A job that can write id-token or packages never runs on a shared `agentos` runner.
"""
import json
from pathlib import Path
import re
import sys

import yaml

PUBLISH_IF = "github.event_name == 'push' && github.ref == 'refs/heads/main'"
PUBLISH_RUNS_ON = ["self-hosted", "agentos-publish"]
CRAFT_JOBS = {"craft-image", "craft-sandbox", "xlsx-check"}
SHARED = re.compile(r"agentos(?!-publish)")
SIGNING = ("id-token", "packages")


def writes_signing(perms):
    if perms == "write-all":
        return True
    return isinstance(perms, dict) and any(perms.get(k) == "write" for k in SIGNING)


def check_concurrency(where, conc, need_queue, out):
    if conc is None:
        return
    if isinstance(conc, str):
        conc = {"group": conc}
    if not isinstance(conc, dict):
        out.append(f"{where}: concurrency is not a mapping or a group name")
        return
    if conc.get("cancel-in-progress", False) is not False:
        out.append(f"{where}: cancel-in-progress must be false")
    craft = str(conc.get("group", "")).startswith("katwork-craft")
    if (craft or need_queue) and conc.get("queue") != "max":
        out.append(f"{where}: a craft concurrency group needs queue: max")


def check_file(path, out):
    name = path.name
    try:
        doc = yaml.safe_load(path.read_text())
    except (OSError, yaml.YAMLError) as e:
        out.append(f"{name}: cannot read: {e}")
        return
    if not isinstance(doc, dict):
        out.append(f"{name}: not a workflow mapping")
        return
    jobs = doc.get("jobs") or {}
    is_image = name == "craft-image.yml"
    check_concurrency(f"{name}", doc.get("concurrency"), is_image and bool(jobs), out)
    if is_image and jobs and doc.get("concurrency") is None:
        out.append(f"{name}: needs a concurrency block")
    for job, body in jobs.items():
        where = f"{name}:{job}"
        runs_on = body.get("runs-on")
        text = json.dumps(runs_on)
        check_concurrency(where, body.get("concurrency"), job in CRAFT_JOBS, out)
        if job in CRAFT_JOBS and body.get("concurrency") is None and doc.get("concurrency") is None:
            out.append(f"{where}: needs a concurrency block")
        if "agentos-publish" in text:
            if not (is_image and job == "publish"):
                out.append(f"{where}: only the publish job of craft-image.yml may name agentos-publish")
        if is_image and job == "publish":
            if runs_on != PUBLISH_RUNS_ON:
                out.append(f"{where}: runs-on must be exactly {PUBLISH_RUNS_ON}")
            if str(body.get("if", "")).strip() != PUBLISH_IF:
                out.append(f"{where}: if must be exactly: {PUBLISH_IF}")
        perms = body["permissions"] if "permissions" in body else doc.get("permissions")
        if writes_signing(perms) and SHARED.search(text):
            out.append(f"{where}: a job that can write id-token or packages must not run on agentos")


def main(argv):
    root = Path(argv[0] if argv else ".github/workflows")
    if not root.is_dir():
        print(f"check-craft-ci: {root} is not a directory", file=sys.stderr)
        return 1
    out = []
    for path in sorted([*root.glob("*.yml"), *root.glob("*.yaml")]):
        check_file(path, out)
    for line in out:
        print(line)
    return 1 if out else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
