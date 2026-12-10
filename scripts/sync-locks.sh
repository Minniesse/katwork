#!/usr/bin/env bash
# Bring Cargo.lock and fuzz/Cargo.lock in step after a dependency bump, then check both lock
# files the way CI does. Run from anywhere; it never commits or pushes (the caller does).
#
#   scripts/sync-locks.sh
#
# Dependabot may update one lock file only: fuzz is a separate workspace with its own lock and
# a pinned nightly. Each workspace is entered so rustup picks its own rust-toolchain.toml.
# fuzz must also hold the product's versions (scripts/check-fuzz-lock.py): a crate on a newer
# version in fuzz is moved back to the product's version.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

for dir in . fuzz; do
  echo "== cargo update -w in $dir"
  (cd "$dir" && cargo update -w)
done

# Line: fuzz/Cargo.lock drifted: <name> ['<fuzz>'], product ['<root>']  (one product version only)
drift=$(python3 -IB scripts/check-fuzz-lock.py || true)
while IFS= read -r line; do
  [[ $line =~ drifted:\ ([^[:space:]]+)\ \[.*\],\ product\ \[\'([^\',]+)\'\]$ ]] || continue
  echo "== aligning ${BASH_REMATCH[1]} in fuzz to ${BASH_REMATCH[2]}"
  (cd fuzz && cargo update -p "${BASH_REMATCH[1]}" --precise "${BASH_REMATCH[2]}") || true
done <<<"$drift"

status=0
for dir in . fuzz; do
  echo "== cargo metadata --locked in $dir"
  (cd "$dir" && cargo metadata --locked --format-version 1 >/dev/null) || status=1
done
echo "== fuzz lock parity"
python3 -IB scripts/check-fuzz-lock.py || status=1

git diff --stat -- Cargo.lock fuzz/Cargo.lock
if [ "$status" -ne 0 ]; then
  echo "sync-locks: a lock file is out of date, a manifest cannot resolve, or fuzz drifts from the product" >&2
fi
exit "$status"
