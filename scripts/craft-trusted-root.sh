#!/bin/bash
# Fetch Sigstore's current trusted root through Cosign's TUF client and compare it to the pinned one.
# Usage: scripts/craft-trusted-root.sh <cosign> <pinned-root.json> <out-dir>
# Writes <out-dir>/trusted_root.json and its .sha256 for review. Exits 1 if the root differs from the
# pinned file or cannot be fetched. It changes no tracked file and opens no PR.
set -euo pipefail
echo "craft-trusted-root: not implemented" >&2
exit 1
