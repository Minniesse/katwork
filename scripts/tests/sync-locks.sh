#!/usr/bin/env bash
# Self-test for scripts/sync-locks.sh on throwaway repos with a local directory registry (no network).
# Run: bash scripts/tests/sync-locks.sh
set -uo pipefail
script="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/sync-locks.sh"
export CARGO_NET_OFFLINE=true
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0
check() { # name expected-exit actual-exit; expected "nonzero" means any failure
  if [ "$2" = nonzero ] && [ "$3" != 0 ] || [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1 (want exit $2, got $3)"; fail=1; fi
}
locked() { (cd "$1" && cargo metadata --locked --format-version 1 >/dev/null 2>&1); }
sync() { (cd "$1" && bash scripts/sync-locks.sh >"$1/sync.out" 2>&1); }

# A repo: root package "core" and a fuzz crate "fz" that depends on it by path; both use the
# registry crate "dr" (versions 1.0.0 and 1.0.1) from a vendored directory source.
mkrepo() {
  local r="$1" v
  mkdir -p "$r/scripts" "$r/src" "$r/fuzz/src" "$r/.cargo"
  cp "$script" "$r/scripts/sync-locks.sh"
  cp "$(dirname "$script")/check-fuzz-lock.py" "$r/scripts/check-fuzz-lock.py"
  for v in 1.0.0 1.0.1; do
    mkdir -p "$r/vendor/dr-$v/src"
    printf '[package]\nname = "dr"\nversion = "%s"\nedition = "2021"\n' "$v" >"$r/vendor/dr-$v/Cargo.toml"
    : >"$r/vendor/dr-$v/src/lib.rs"
    printf '{"files":{},"package":null}' >"$r/vendor/dr-$v/.cargo-checksum.json"
  done
  printf '[source.crates-io]\nreplace-with = "v"\n[source.v]\ndirectory = "vendor"\n' >"$r/.cargo/config.toml"
  printf '[package]\nname = "core"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n[dependencies]\ndr = "1"\n' >"$r/Cargo.toml"
  printf '[package]\nname = "fz"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n[dependencies]\ncore = { path = ".." }\ndr = "1"\n' >"$r/fuzz/Cargo.toml"
  : >"$r/src/lib.rs"; : >"$r/fuzz/src/lib.rs"
  (cd "$r" && cargo generate-lockfile && cd fuzz && cargo generate-lockfile) >/dev/null 2>&1
  (cd "$r" && git init -q && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm base) >/dev/null
}

# 1. Fresh locks pass.
mkrepo "$tmp/a"
sync "$tmp/a"; check "fresh locks pass" 0 $?

# 2. A bump that leaves both locks stale: the script repairs both, and each lock is then
#    checked on its own (a script that skipped the root would leave it stale).
sed -i 's/^version = "0.1.0"/version = "0.2.0"/' "$tmp/a/Cargo.toml"
locked "$tmp/a"; check "bump leaves root lock stale" 101 $?
locked "$tmp/a/fuzz"; check "bump leaves fuzz lock stale" 101 $?
sync "$tmp/a"; check "stale locks are repaired" 0 $?
locked "$tmp/a"; check "root lock fresh after sync" 0 $?
locked "$tmp/a/fuzz"; check "fuzz lock fresh after sync" 0 $?

# 3. Version drift (fuzz on dr 1.0.1, root on 1.0.0), as in a grouped minor-and-patch update:
#    both locks are valid on their own, the parity check fails; the script aligns fuzz.
mkrepo "$tmp/b"
(cd "$tmp/b" && cargo update -p dr --precise 1.0.0) >/dev/null 2>&1
(cd "$tmp/b" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "drift is seen by the parity check" 1 $?
sync "$tmp/b"; check "drift is aligned" 0 $?
(cd "$tmp/b" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "parity holds after sync" 0 $?

# 4. Drift that cannot be aligned (fuzz pins dr =1.0.1): the script fails and names the crate.
mkrepo "$tmp/c"
(cd "$tmp/c" && cargo update -p dr --precise 1.0.0) >/dev/null 2>&1
sed -i 's/^dr = "1"/dr = "=1.0.1"/' "$tmp/c/fuzz/Cargo.toml"
sync "$tmp/c"; check "unalignable drift fails" nonzero $?
grep -q 'dr' "$tmp/c/sync.out"; check "unalignable drift names the crate" 0 $?

# 5. A manifest that cannot resolve (missing local path): the script fails with the resolver's error.
mkrepo "$tmp/d"
sed -i 's|^dr = "1"|dr = "1"\nmissing = { path = "../nope" }|' "$tmp/d/fuzz/Cargo.toml"
sync "$tmp/d"; check "unresolvable manifest fails" nonzero $?
grep -q 'failed to load source for dependency `missing`\|No such file' "$tmp/d/sync.out"; check "resolver error shown" 0 $?
exit "$fail"
