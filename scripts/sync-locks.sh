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

# For each fuzz version the product does not hold, pick the product version with the same
# semver-compatible series (1.x and above: same major; 0.x: same minor; 0.0.x: same patch) and
# move that fuzz version to it. Prints "<crate> <fuzz version> <product version>" per fix.
fixes=$(python3 -I - <<'PY'
import tomllib


def versions(path):
    found = {}
    with open(path, "rb") as file:
        for package in tomllib.load(file).get("package", []):
            found.setdefault(package["name"], set()).add(package["version"])
    return found


def parse(version):
    return tuple(int(part) for part in version.split("-")[0].split("+")[0].split("."))


def series(version):
    major, minor, patch = parse(version)[:3]
    return (major,) if major else (0, minor) if minor else (0, 0, patch)


product, fuzz = versions("Cargo.lock"), versions("fuzz/Cargo.lock")
for name in sorted(fuzz.keys() & product.keys()):
    for old in sorted(fuzz[name] - product[name]):
        fits = [v for v in product[name] if series(v) == series(old)]
        if fits:
            print(name, old, max(fits, key=parse))
PY
)
while read -r name old new; do
  [ -n "$name" ] || continue
  echo "== aligning $name $old in fuzz to $new"
  (cd fuzz && cargo update -p "$name@$old" --precise "$new") || true
done <<<"$fixes"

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
