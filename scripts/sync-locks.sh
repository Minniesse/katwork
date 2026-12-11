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

# Plan the alignment: for each fuzz version the product does not hold, pick the product version
# of the same semver series (1.x and above: same major; 0.x: same minor; 0.0.x: same patch) and
# move that fuzz version to it. Only crates.io-style registry packages whose fuzz and product
# entries have the same `source` are moved: `--precise` on a git source means a tag or revision,
# and a path has no versions. Prints "fix <crate> <fuzz version> <product version>" or "skip <crate> <fuzz version>".
plan() {
  python3 -I - <<'PY'
import tomllib


def packages(path):
    found = {}
    with open(path, "rb") as file:
        for package in tomllib.load(file).get("package", []):
            found.setdefault(package["name"], {})[package["version"]] = package.get("source", "")
    return found


def parse(version):
    return tuple(int(part) for part in version.split("-")[0].split("+")[0].split("."))


def series(version):
    major, minor, patch = parse(version)[:3]
    return (major,) if major else (0, minor) if minor else (0, 0, patch)


product, fuzz = packages("Cargo.lock"), packages("fuzz/Cargo.lock")
for name in sorted(fuzz.keys() & product.keys()):
    for old in sorted(set(fuzz[name]) - set(product[name])):
        fits = [v for v in product[name] if series(v) == series(old) and product[name][v] == fuzz[name][old]]
        if fits and fuzz[name][old].startswith("registry+"):
            print("fix", name, old, max(fits, key=parse))
        else:
            print("skip", name, old)
PY
}

# A repair can pull in a transitive version the product lacks, so plan again after each pass:
# stop when nothing is left to fix or a pass changed nothing (at most 5 passes).
for pass in 1 2 3 4 5; do
  before=$(cat fuzz/Cargo.lock)
  fixed=0
  while read -r action name old new; do
    [ "$action" = fix ] || continue
    fixed=1
    echo "== aligning $name $old in fuzz to $new (pass $pass)"
    (cd fuzz && cargo update -p "$name@$old" --precise "$new") || true
  done < <(plan)
  [ "$fixed" = 1 ] && [ "$before" != "$(cat fuzz/Cargo.lock)" ] || break
done
while read -r action name old _; do
  [ "$action" = skip ] && echo "sync-locks: skipped $name $old in fuzz (not a registry package with the product's source); align it by hand"
done < <(plan)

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
