#!/usr/bin/env bash
# Self-test for scripts/sync-locks.sh on throwaway repos with a local file:// registry (no network).
# Run: bash scripts/tests/sync-locks.sh
set -uo pipefail
script="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/sync-locks.sh"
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
# A local git registry holding crate "dr" 1.0.0 and 1.0.1 (file:// only, so no network).
export CARGO_HOME="$tmp/cargo-home"
mkdir -p "$tmp/reg/crates" "$tmp/reg/idx/2"
python3 -I - "$tmp/reg" <<'PY'
import hashlib, io, json, sys, tarfile
root = sys.argv[1]
# name, version, dependencies as (name, requirement)
CRATES = [("dr", "1.0.0", []), ("dr", "1.0.1", []), ("dr", "2.0.0", []),
          ("nd", "1.0.0", []), ("nd", "1.0.1", []),
          ("tw", "1.0.0", [("nd", "1")]), ("tw", "1.0.1", [])]
index = {}
for name, v, deps in CRATES:
    path = f"{root}/crates/{name}-{v}.crate"
    manifest = f'[package]\nname = "{name}"\nversion = "{v}"\nedition = "2021"\n[dependencies]\n'
    manifest += "".join(f'{d} = "{req}"\n' for d, req in deps)
    with tarfile.open(path, "w:gz") as t:
        for member, data in ((f"{name}-{v}/Cargo.toml", manifest.encode()), (f"{name}-{v}/src/lib.rs", b"")):
            info = tarfile.TarInfo(member); info.size = len(data); t.addfile(info, io.BytesIO(data))
    cksum = hashlib.sha256(open(path, "rb").read()).hexdigest()
    index.setdefault(name, []).append(json.dumps({
        "name": name, "vers": v, "cksum": cksum, "features": {}, "yanked": False,
        "deps": [{"name": d, "req": req, "features": [], "optional": False, "default_features": True,
                  "target": None, "kind": "normal"} for d, req in deps]}))
for name, lines in index.items():
    open(f"{root}/idx/2/{name}", "w").write("\n".join(lines) + "\n")
json.dump({"dl": f"file://{root}/crates/{{crate}}-{{version}}.crate"}, open(f"{root}/idx/config.json", "w"))
PY
(cd "$tmp/reg/idx" && git init -q && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm index)

# A repo: root package "core" and a fuzz crate "fz" that depends on it by path; both use "dr".
# With "drift" the root lock is moved back to dr 1.0.0 while fuzz stays on 1.0.1.
mkrepo() {
  local r="$1"
  mkdir -p "$r/scripts" "$r/src" "$r/fuzz/src" "$r/.cargo"
  cp "$script" "$r/scripts/sync-locks.sh"
  cp "$(dirname "$script")/check-fuzz-lock.py" "$r/scripts/check-fuzz-lock.py"
  printf '[source.crates-io]\nreplace-with = "loc"\n[source.loc]\nregistry = "file://%s/reg/idx"\n' "$tmp" >"$r/.cargo/config.toml"
  printf '[package]\nname = "core"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n[dependencies]\ndr = "1"\n' >"$r/Cargo.toml"
  printf '[package]\nname = "fz"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n[dependencies]\ncore = { path = ".." }\ndr = "1"\n' >"$r/fuzz/Cargo.toml"
  : >"$r/src/lib.rs"; : >"$r/fuzz/src/lib.rs"
  if [ "${2:-}" = trans ]; then # root on tw 1.0.0 (pulls nd 1.0.0); fuzz resolves tw 1.0.1, which has no deps
    sed -i 's/^dr = "1"/tw = "1"/' "$r/Cargo.toml" "$r/fuzz/Cargo.toml"
    (cd "$r" && cargo generate-lockfile && cargo update -p tw --precise 1.0.0 && cargo update -p nd --precise 1.0.0) >/dev/null 2>&1
    (cd "$r/fuzz" && cargo generate-lockfile) >/dev/null 2>&1
  elif [ "${2:-}" = git ]; then # a git crate: the root lock holds its first commit, fuzz its second
    local g="$r.gd"; mkdir -p "$g/src"; : >"$g/src/lib.rs"
    printf '[package]\nname = "gd"\nversion = "1.0.0"\nedition = "2021"\n' >"$g/Cargo.toml"
    (cd "$g" && git init -q && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm one && git tag 1.0.0)
    sed -i "s|^dr = \"1\"|gd = { git = \"file://$g\" }|" "$r/Cargo.toml" "$r/fuzz/Cargo.toml"
    (cd "$r" && cargo generate-lockfile) >/dev/null 2>&1
    sed -i 's/1.0.0/1.0.1/' "$g/Cargo.toml"
    (cd "$g" && git -c user.name=t -c user.email=t@example.com commit -qam two)
    (cd "$r/fuzz" && cargo generate-lockfile) >/dev/null 2>&1
  else
    (cd "$r" && cargo generate-lockfile && cd fuzz && cargo generate-lockfile) >/dev/null 2>&1
  fi
  if [ "${2:-}" = multi ]; then # root also uses dr 2: product holds dr 1 and dr 2, fuzz (via core) too
    printf 'dr2 = { package = "dr", version = "2" }\n' >>"$r/Cargo.toml"
    (cd "$r" && cargo generate-lockfile && cd fuzz && cargo generate-lockfile) >/dev/null 2>&1
    (cd "$r" && cargo update -p dr@1.0.1 --precise 1.0.0) >/dev/null 2>&1
  fi
  [ "${2:-}" = drift ] && (cd "$r" && cargo update -p dr --precise 1.0.0) >/dev/null 2>&1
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
mkrepo "$tmp/b" drift
(cd "$tmp/b" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "drift is seen by the parity check" 1 $?
sync "$tmp/b"; check "drift is aligned" 0 $?
(cd "$tmp/b" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "parity holds after sync" 0 $?

# 4. Drift that cannot be aligned (fuzz pins dr =1.0.1): the script fails and names the crate.
mkrepo "$tmp/c" drift
sed -i 's/^dr = "1"/dr = "=1.0.1"/' "$tmp/c/fuzz/Cargo.toml"
sync "$tmp/c"; check "unalignable drift fails" nonzero $?
grep -q "drifted: dr \['1.0.1'\]" "$tmp/c/sync.out"; check "unalignable drift names the crate and version" 0 $?

# 4b. Several product versions (dr 1.0.0 and 2.0.0), fuzz on dr 1.0.1: only the same-major one fits.
mkrepo "$tmp/e" multi
seen=$(cd "$tmp/e" && python3 -IB scripts/check-fuzz-lock.py)
[[ $seen == *"dr ['1.0.1'], product ['1.0.0', '2.0.0']"* ]]; check "multi-version drift is seen" 0 $?
sync "$tmp/e"; check "multi-version drift is aligned" 0 $?
(cd "$tmp/e" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "parity holds with two product versions" 0 $?

# 4c. A repair that brings in new drift: fuzz tw 1.0.1 -> 1.0.0 pulls nd 1.0.1 (root holds nd 1.0.0);
#     one run must align nd too.
mkrepo "$tmp/f" trans
(cd "$tmp/f" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "transitive fixture drifts on tw" 1 $?
sync "$tmp/f"; check "repair that introduces drift converges in one run" 0 $?
(cd "$tmp/f" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "parity holds after the second pass" 0 $?

# 4d. Git-source drift is never rewound by version: fuzz stays on its commit, sync reports and fails.
mkrepo "$tmp/g" git
(cd "$tmp/g" && python3 -IB scripts/check-fuzz-lock.py >/dev/null); check "git fixture drifts on gd" 1 $?
cp "$tmp/g/fuzz/Cargo.lock" "$tmp/g.fuzz.lock"
sync "$tmp/g"; check "git-source drift fails" nonzero $?
cmp -s "$tmp/g/fuzz/Cargo.lock" "$tmp/g.fuzz.lock"; check "git-source crate left untouched" 0 $?
grep -q 'skipped gd' "$tmp/g/sync.out"; check "git-source drift reported as skipped" 0 $?

# 5. A manifest that cannot resolve (missing local path): the script fails with the resolver's error.
mkrepo "$tmp/d"
sed -i 's|^dr = "1"|dr = "1"\nmissing = { path = "../nope" }|' "$tmp/d/fuzz/Cargo.toml"
sync "$tmp/d"; check "unresolvable manifest fails" nonzero $?
grep -q 'failed to load manifest for dependency `missing`' "$tmp/d/sync.out"; check "resolver error shown" 0 $?
exit "$fail"
