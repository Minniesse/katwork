#!/usr/bin/env bash
# Bring Cargo.lock and fuzz/Cargo.lock in step after a dependency bump, then check both lock
# files the way CI does. Run from anywhere; it never commits or pushes (the caller does).
#
#   scripts/sync-locks.sh
#
# Dependabot may update one lock file only: fuzz is a separate workspace with its own lock and
# a pinned nightly. Each workspace is entered so rustup picks its own rust-toolchain.toml.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

for dir in . fuzz; do
  echo "== cargo update -w in $dir"
  (cd "$dir" && cargo update -w)
done

status=0
for dir in . fuzz; do
  echo "== cargo metadata --locked in $dir"
  (cd "$dir" && cargo metadata --locked --format-version 1 >/dev/null) || status=1
done

git diff --stat -- Cargo.lock fuzz/Cargo.lock
if [ "$status" -ne 0 ]; then
  echo "sync-locks: a lock file is still out of date or a manifest cannot resolve" >&2
fi
exit "$status"
