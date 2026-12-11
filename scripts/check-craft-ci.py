#!/usr/bin/env python3
"""Check the workflow rules for the Craft image: python3 -IB scripts/check-craft-ci.py [workflows-dir].

Prints one line per violation and exits 1 if there is any. It fails closed: a file or value it cannot
read, resolve or classify is a violation. Rules:
1. Every concurrency block (workflow or job level, any file) has `cancel-in-progress` not true and
   `queue: max`, so no run is cancelled by a newer one. A group starting `katwork-craft` is
   exactly `katwork-craft-build`; craft-image.yml has it at workflow level, and a job named
   craft-image, craft-sandbox or xlsx-check outside that file has it at job level.
2. Runner labels are compared case-insensitively. A selector that can match the `agentos-publish`
   pool (including `[self-hosted]`) belongs only to the `publish` job of craft-image.yml, which has
   runs-on exactly [self-hosted, agentos-publish] and an if exactly the push-to-main condition.
3. A job with `id-token: write`, `packages: write` or `write-all` (its own or inherited, also through
   a reusable workflow it calls) runs on a statically known runner of an approved pool: GitHub-hosted,
   or the publisher on its own pool. Never on a shared `agentos` runner or an unknown selector.
   `id-token` is for the publisher and the hosted craft-fixture.yml signer (the job sign on
   ubuntu-latest, on pull_request only, with the same-repository if) only. A job that can write `packages`, and the
   publisher, has the push-to-main `if` and its workflow has `on.push.branches: [main]` exactly
   (the ref comparison in an if is case-insensitive).
4. When craft-image.yml has jobs it has a plain `publish` job (not a reusable call), and no other job
   there has signing or package authority. craft-image.yaml is reserved and rejected.
5. A job has permissions set, on itself or its workflow. A concurrency group is a literal, and a job
   never requests the group its workflow already holds.
6. A runs-on expression is accepted only in the one fixed fork-routing form ci.yml uses.
7. Every reusable-workflow call names a local workflow in this directory; it is checked under the
   caller's permissions. A bare `on` and a quoted "on" are one key (a duplicate is an error).
"""
import json
from pathlib import Path
import re
import sys

import yaml

PUBLISH_IF = "github.event_name == 'push' && github.ref == 'refs/heads/main'"
PUBLISH_RUNS_ON = ["self-hosted", "agentos-publish"]
CRAFT_GROUP = "katwork-craft-build"
CRAFT_JOBS = {"craft-image", "craft-sandbox", "xlsx-check"}
SHARED_LABELS = {"self-hosted", "linux", "x64", "agentos"}
PUBLISH_LABELS = {"self-hosted", "linux", "x64", "agentos-publish"}
FIXTURE_IF = "github.event.pull_request.head.repo.full_name == github.repository"
FORK_ROUTING = (
    "${{ (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name"
    " == github.repository) && fromJSON('[\"self-hosted\",\"agentos\"]') || 'ubuntu-latest' }}"
)
SIGNING = ("id-token", "packages")
# GitHub-hosted image labels, matched whole (an unknown label is not hosted: fail closed, add it here).
HOSTED_LABEL = re.compile(
    r"ubuntu-(latest|slim|\d\d\.\d\d(-arm)?)|windows-(latest|\d{4}|11-arm)|macos-(latest|\d+)(-large|-xlarge|-intel)?"
)


_UNTYPED = {"tag:yaml.org,2002:" + t for t in ("bool", "int", "float", "timestamp")}


class Strict(yaml.SafeLoader):
    """SafeLoader that reads on/off/yes/no and numbers as strings (as GitHub does) and rejects a duplicate mapping key."""

    # Only true/false and null are typed: a number or date reads as its text, as in a GitHub group name.
    yaml_implicit_resolvers = {
        first: [(tag, rx) for tag, rx in rules if tag not in _UNTYPED]
        for first, rules in yaml.SafeLoader.yaml_implicit_resolvers.items()
    }


Strict.add_implicit_resolver("tag:yaml.org,2002:bool", re.compile(r"^(?:true|True|TRUE|false|False|FALSE)$"), list("tTfF"))


def _key(loader, node):
    """A mapping key as its text, so true and false keys keep their spelling."""
    if isinstance(node, yaml.ScalarNode) and node.tag == "tag:yaml.org,2002:bool":
        return node.value
    return loader.construct_object(node, deep=True)


def _mapping(loader, node, deep=False):
    seen = set()
    for key_node, _ in node.value:
        key = _key(loader, key_node)
        if key in seen:
            raise yaml.YAMLError(f"duplicate key {key!r}")
        seen.add(key)
    loader.flatten_mapping(node)
    return {_key(loader, k): loader.construct_object(v, deep=deep) for k, v in node.value}


Strict.add_constructor(yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, _mapping)


def signing_writes(perms):
    """The set of id-token / packages the permissions can write."""
    if isinstance(perms, str):
        return set(SIGNING) if perms.strip().lower() == "write-all" else set()
    if isinstance(perms, dict):
        return {k for k in SIGNING if any(str(a).lower() == k and str(v).lower() == "write" for a, v in perms.items())}
    return set()


def runner_pools(runs_on):
    """The pools a runs-on can reach: a set of shared, publish, hosted, other; None if not statically known."""
    if isinstance(runs_on, dict) and "group" not in runs_on:
        runs_on = runs_on.get("labels")
    if isinstance(runs_on, str):
        runs_on = [runs_on]
    if not isinstance(runs_on, list) or not runs_on or not all(isinstance(x, str) for x in runs_on):
        return None
    if any("${{" in x or not x.isascii() for x in runs_on):
        return None
    labels = {x.strip().lower() for x in runs_on}
    if "self-hosted" not in labels and all(HOSTED_LABEL.fullmatch(x) for x in labels):
        return {"hosted"}
    # Any other label list picks a self-hosted runner by its labels, listed `self-hosted` or not.
    pools = set()
    if labels <= SHARED_LABELS or "agentos" in labels:
        pools.add("shared")
    if labels <= PUBLISH_LABELS or "agentos-publish" in labels:
        pools.add("publish")
    return pools or {"other"}


def norm(group):
    """A concurrency group name as GitHub compares it (case-insensitive); None for no group."""
    return None if group is None else str(group).strip().lower()


def events(doc):
    """The workflow's trigger events as a mapping event -> config, or None if the `on` value is not readable."""
    on = doc.get("on")
    if isinstance(on, str):
        return {on: None}
    if isinstance(on, list) and all(isinstance(x, str) for x in on):
        return dict.fromkeys(on)
    return on if isinstance(on, dict) else None


def push_main_only(ev):
    """True if the only push filter is the exact branch list [main] (the ref test in an if is case-insensitive)."""
    cfg = (ev or {}).get("push")
    return isinstance(cfg, dict) and cfg.get("branches") == ["main"] and set(cfg) <= {"branches", "paths", "paths-ignore"}


def check_concurrency(where, conc, out):
    if conc is None:
        return None
    if isinstance(conc, str):
        conc = {"group": conc}
    if not isinstance(conc, dict):
        out.append(f"{where}: concurrency is not a mapping or a group name")
        return None
    if conc.get("cancel-in-progress", False) is not False:
        out.append(f"{where}: cancel-in-progress must be false")
    if conc.get("queue") != "max":
        out.append(f"{where}: a concurrency block needs queue: max")
    group = conc.get("group")
    if "${{" in str(group):
        out.append(f"{where}: a concurrency group must be a literal, not an expression")
    if str(group).lower().startswith("katwork-craft") and group != CRAFT_GROUP:
        out.append(f"{where}: a craft concurrency group must be exactly {CRAFT_GROUP}")
    return group


def load(path, out):
    try:
        doc = yaml.load(path.read_text(), Loader=Strict)
    except (OSError, yaml.YAMLError, TypeError) as e:
        out.append(f"{path.name}: cannot read: {e}")
        return None
    if not isinstance(doc, dict):
        out.append(f"{path.name}: not a workflow mapping")
        return None
    if "jobs" in doc and not isinstance(doc["jobs"], dict):
        out.append(f"{path.name}: jobs is not a mapping")
        return None
    return doc


def check_workflow(doc, name, root, out, inherited=None, stack=(), held=frozenset()):
    jobs = doc.get("jobs") or {}
    is_image = name == "craft-image.yml"
    if name == "craft-image.yaml":
        out.append(f"{name}: craft-image.yaml is reserved: the publisher lives in craft-image.yml alone")
    group = check_concurrency(name, doc.get("concurrency"), out)
    if group is not None and norm(group) in held:
        out.append(f"{name}: its workflow group is one a caller already holds")
    ev = events(doc)
    if is_image and ev is not None and "workflow_call" in ev:
        out.append(f"{name}: craft-image.yml must not be callable (the publisher is not reusable)")
    if is_image and jobs:
        if group != CRAFT_GROUP:
            out.append(f"{name}: needs a concurrency block with group {CRAFT_GROUP}")
        if "publish" not in jobs:
            out.append(f"{name}: needs the protected publish job")
    for job, body in jobs.items():
        where = f"{name}:{job}"
        if not isinstance(body, dict):
            out.append(f"{where}: not a mapping")
            continue
        job_group = check_concurrency(where, body.get("concurrency"), out)
        if job_group is not None and norm(job_group) in held | {norm(group)}:
            out.append(f"{where}: requests a concurrency group its workflow or a caller already holds, so it would wait on its own slot")
        if job in CRAFT_JOBS and not is_image and job_group != CRAFT_GROUP:
            out.append(f"{where}: needs a job concurrency block with group {CRAFT_GROUP}")
        if "permissions" in body:
            perms = body["permissions"]
        elif "permissions" in doc:
            perms = doc["permissions"]
        else:
            perms = inherited
        if perms is None:
            out.append(f"{where}: sets no permissions (job or workflow), so the repository default token applies")
        elif not isinstance(perms, (str, dict)):
            out.append(f"{where}: permissions must be a mapping or a string")
        writes = signing_writes(perms)
        is_publish = is_image and job == "publish"
        if is_image and not is_publish and writes:
            out.append(f"{where}: only the publish job of craft-image.yml may write id-token or packages")
        if "packages" in writes and str(body.get("if", "")).strip() != PUBLISH_IF:
            out.append(f"{where}: a job that can write packages needs the if: {PUBLISH_IF}")
        if (is_publish or "packages" in writes) and not push_main_only(ev):
            out.append(f"{where}: needs on.push.branches: [main] exactly (no glob, no other push filter) in its workflow")
        if "id-token" in writes and not is_publish:
            if name != "craft-fixture.yml":
                out.append(f"{where}: id-token authority is for the publisher and the craft-fixture.yml signer only")
            else:
                if ev is None or set(ev) != {"pull_request"}:
                    out.append(f"{where}: the craft-fixture.yml signer may run only on pull_request")
                if job != "sign" or body.get("runs-on") != "ubuntu-latest" or str(body.get("if", "")).strip() != FIXTURE_IF:
                    out.append(f"{where}: the craft-fixture.yml signer must be the job sign on ubuntu-latest with the if: {FIXTURE_IF}")
        if set(SIGNING) <= writes and not is_publish:
            out.append(f"{where}: only the publisher may hold both packages and id-token authority")
        if is_publish and "uses" in body:
            out.append(f"{where}: the publish job must be a plain job, not a reusable workflow call")
            continue
        if "uses" in body:
            check_call(where, body["uses"], root, perms, out, stack, held | {norm(group), norm(job_group)})
            continue
        runs_on = body.get("runs-on")
        approved = isinstance(runs_on, str) and runs_on.strip() == FORK_ROUTING
        pools = {"shared", "hosted"} if approved else runner_pools(runs_on)
        if pools is None:
            out.append(f"{where}: runs-on must be a static label list or the fixed fork-routing expression")
            continue
        if "publish" in pools and not is_publish:
            out.append(f"{where}: only the publish job of craft-image.yml may select the agentos-publish runner pool")
        if is_publish:
            if runs_on != PUBLISH_RUNS_ON:
                out.append(f"{where}: runs-on must be exactly {PUBLISH_RUNS_ON}")
            if str(body.get("if", "")).strip() != PUBLISH_IF:
                out.append(f"{where}: if must be exactly: {PUBLISH_IF}")
        if writes:
            if approved:
                out.append(f"{where}: a job that can write id-token or packages needs a statically known runner")
            elif pools != {"hosted"} and not (is_publish and pools == {"publish"}):
                out.append(f"{where}: a job that can write id-token or packages must not run on agentos or any pool but GitHub-hosted (the publisher keeps its own)")


def check_call(where, uses, root, perms, out, stack, held):
    """A job that calls a reusable workflow: the callee must be readable here, and runs under the caller's authority."""
    prefix = "./.github/workflows/"
    callee = str(uses)[len(prefix):] if str(uses).startswith(prefix) else ""
    path = root / callee
    if not callee or "/" in callee or "@" in callee or not path.is_file():
        out.append(f"{where}: a reusable workflow call must name a local workflow in {prefix} that can be checked")
        return
    if callee in stack:
        out.append(f"{where}: a reusable workflow call chain loops back to {callee}")
        return
    if len(stack) > 8:
        out.append(f"{where}: a reusable workflow call chain is more than ten levels deep (GitHub allows ten with the caller)")
        return
    doc = load(path, out)
    if doc is not None:
        check_workflow(doc, callee, root, out, inherited=perms, stack=(*stack, callee), held=held)


def main(argv):
    root = Path(argv[0] if argv else ".github/workflows")
    if not root.is_dir():
        print(f"check-craft-ci: {root} is not a directory", file=sys.stderr)
        return 1
    out = []
    for path in sorted([*root.glob("*.yml"), *root.glob("*.yaml")]):
        doc = load(path, out)
        if doc is not None:
            check_workflow(doc, path.name, root, out)
    lines = list(dict.fromkeys(out))
    for line in lines:
        print(line)
    return 1 if lines else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
