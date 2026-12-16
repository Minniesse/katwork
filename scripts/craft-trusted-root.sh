#!/bin/bash
# Fetch Sigstore's current trusted root through Cosign's TUF client and compare it to the pinned one.
# Usage: scripts/craft-trusted-root.sh <cosign> <pinned-root.json> <out-dir>
# Writes <out-dir>/trusted_root.json and its .sha256 for review. Exits 1 if the root differs from the
# pinned file or cannot be fetched. It changes no tracked file and opens no PR.
set -euo pipefail

cosign=${1:?usage: craft-trusted-root.sh <cosign> <pinned-root.json> <out-dir>}
pinned=${2:?missing pinned root}
out=${3:?missing out dir}

home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
mkdir -p "$out"

HOME=$home "$cosign" initialize
mapfile -t roots < <(find "$home/.sigstore/root" -name trusted_root.json 2>/dev/null | sort)
if [ "${#roots[@]}" -ne 1 ]; then
    echo "craft-trusted-root: no trusted_root.json (or more than one) under the TUF cache" >&2
    exit 1
fi
cp -- "${roots[0]}" "$out/trusted_root.json"
(cd "$out" && sha256sum trusted_root.json >trusted_root.json.sha256)

if cmp -s "$out/trusted_root.json" "$pinned"; then
    echo "craft-trusted-root: the pinned root is current ($(cut -d' ' -f1 "$out/trusted_root.json.sha256"))"
else
    echo "craft-trusted-root: the current root differs from the pinned root; review $out/trusted_root.json" >&2
    echo "  pinned:  $(sha256sum <"$pinned" | cut -d' ' -f1)" >&2
    echo "  current: $(cut -d' ' -f1 "$out/trusted_root.json.sha256")" >&2
    exit 1
fi
