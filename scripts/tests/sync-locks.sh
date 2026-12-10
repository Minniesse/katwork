#!/usr/bin/env bash
# Self-test for scripts/sync-locks.sh on a throwaway repo of path-only crates (no network).
# Run: bash scripts/tests/sync-locks.sh
set -uo pipefail
script="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/sync-locks.sh"
export CARGO_NET_OFFLINE=true
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
check() { # name expected-exit actual-exit
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1 (want exit $2, got $3)"; fail=1; fi
}

mkdir -p "$tmp/scripts" "$tmp/src" "$tmp/fuzz/src"
cp "$script" "$tmp/scripts/sync-locks.sh"
# The root is a package and fuzz depends on it by path, like the product and its fuzz crate.
printf '[package]\nname = "core"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n' >"$tmp/Cargo.toml"
printf '[package]\nname = "fz"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n[dependencies]\ncore = { path = ".." }\n' >"$tmp/fuzz/Cargo.toml"
: >"$tmp/src/lib.rs"; : >"$tmp/fuzz/src/lib.rs"
(cd "$tmp" && cargo generate-lockfile && cd fuzz && cargo generate-lockfile) >/dev/null 2>&1
(cd "$tmp" && git init -q && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm base) >/dev/null

# 1. Both locks fresh: passes.
(cd "$tmp" && bash scripts/sync-locks.sh >/dev/null 2>&1); check "fresh locks pass" 0 $?

# 2. A bump that leaves a lock stale: --locked fails first, the script repairs both and passes.
sed -i 's/^version = "0.1.0"/version = "0.2.0"/' "$tmp/Cargo.toml"
(cd "$tmp" && cargo metadata --locked --format-version 1 >/dev/null 2>&1); check "bump leaves root lock stale" 101 $?
(cd "$tmp/fuzz" && cargo metadata --locked --format-version 1 >/dev/null 2>&1); check "bump leaves fuzz lock stale" 101 $?
(cd "$tmp" && bash scripts/sync-locks.sh >/dev/null 2>&1); check "stale locks are repaired" 0 $?
(cd "$tmp/fuzz" && cargo metadata --locked --format-version 1 >/dev/null 2>&1); check "fuzz lock fresh after sync" 0 $?

# 3. A manifest that cannot resolve: the script goes red.
printf '[dependencies]\nnonexistent-crate-xyz = "1"\n' >>"$tmp/fuzz/Cargo.toml"
(cd "$tmp" && bash scripts/sync-locks.sh >/dev/null 2>&1); r=$?
[ "$r" -ne 0 ] && check "unrepairable lock fails" 0 0 || check "unrepairable lock fails" nonzero 0
exit "$fail"
