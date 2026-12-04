#!/usr/bin/env bash
# Prints the workspace packages the changed paths on stdin affect, space separated:
#   - a root manifest, lock file, toolchain file or .cargo/ change selects every package;
#   - a path under crates/<dir>/ selects the package in that directory, if the workspace still
#     has one (a removed crate selects nothing), and every workspace package that depends on it;
#   - anything else (docs, scripts, web/, fuzz/) selects nothing.
# Feed it `git diff --no-renames --name-only BASE...HEAD`, so a rename lists both sides, and
# run that diff first with `set -e` so a bad base fails the step instead of selecting nothing.
# Usage: git diff --no-renames --name-only BASE...HEAD | scripts/ci-changed-crates.sh
#        scripts/ci-changed-crates.sh --self-test
set -euo pipefail

select_crates() { # reads paths on stdin; METADATA_FILE overrides `cargo metadata`
    local metadata
    if [[ -n "${METADATA_FILE:-}" ]]; then
        metadata=$(cat "$METADATA_FILE")
    else
        metadata=$(cargo metadata --no-deps --format-version 1 --locked)
    fi
    METADATA=$metadata python3 -I -c '
import json, os, sys
meta = json.loads(os.environ["METADATA"])
root = meta["workspace_root"].rstrip("/") + "/"
members = {p["name"]: p for p in meta["packages"] if p["id"] in meta["workspace_members"]}
by_dir = {os.path.dirname(p["manifest_path"]).removeprefix(root): n for n, p in members.items()}
shared = {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml", "deny.toml"}
chosen = set()
for line in sys.stdin.read().split("\n"):
    path = line.strip()
    if not path:
        continue
    if path in shared or path.startswith(".cargo/"):
        chosen |= set(members)
    parts = path.split("/")
    if len(parts) > 2 and parts[0] == "crates" and "/".join(parts[:2]) in by_dir:
        chosen.add(by_dir["/".join(parts[:2])])
grew = True
while grew:
    grew = False
    for name, package in members.items():
        if name not in chosen and any(d["name"] in chosen for d in package["dependencies"]):
            chosen.add(name)
            grew = True
print(" ".join(sorted(chosen)))
'
}

self_test() {
    local failed=0 got dir
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    # Three crates: b depends on a; the workspace has no crates/gone.
    cat > "$dir/metadata.json" <<'JSON'
{"workspace_root": "/w",
 "workspace_members": ["a 1", "b 1", "c 1"],
 "packages": [
  {"id": "a 1", "name": "a", "manifest_path": "/w/crates/a/Cargo.toml", "dependencies": []},
  {"id": "b 1", "name": "b", "manifest_path": "/w/crates/b/Cargo.toml", "dependencies": [{"name": "a"}]},
  {"id": "c 1", "name": "c", "manifest_path": "/w/crates/c/Cargo.toml", "dependencies": [{"name": "serde"}]},
  {"id": "serde 1", "name": "serde", "manifest_path": "/registry/serde/Cargo.toml", "dependencies": []}]}
JSON
    export METADATA_FILE=$dir/metadata.json
    expect() { # <expected> <paths...>
        local want=$1
        shift
        got=$(printf '%s\n' "$@" | select_crates)
        if [[ "$got" != "$want" ]]; then
            echo "FAIL: [$*] selected [$got], wanted [$want]" >&2
            failed=1
        fi
    }
    expect 'a b c' Cargo.lock
    expect 'a b c' Cargo.toml
    expect 'a b c' .cargo/config.toml
    expect '' README.md docs/x.md web/src/a.ts fuzz/Cargo.toml scripts/ci.sh crates/README.md
    expect 'a b' crates/a/src/lib.rs
    expect 'c' crates/c/src/lib.rs
    expect '' crates/gone/src/lib.rs
    expect 'a b c' crates/c/src/x.rs crates/a/src/x.rs
    expect 'b' crates/b/tests/t.rs
    exit "$failed"
}

if [[ "${1:-}" == --self-test ]]; then
    self_test
fi
select_crates
