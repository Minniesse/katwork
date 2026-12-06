#!/bin/sh
# Test databases start with fsync off (CI is disk-bound); production files keep fsync on.
# check <root> prints one line per violation and returns non-zero if any. The tail of the
# script plants a defect in a copy of the tree for each rule and requires check to fail.
set -u
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
settings="fsync=off synchronous_commit=off full_page_writes=off"

check() {
  r=$1 bad=0
  # Every `docker run` of a postgres image in CI (backslash continuations joined).
  runs=$(sed -e ':a' -e '/\\$/N; s/\\\n/ /; ta' "$r/.github/workflows/ci.yml" | grep 'docker run' | grep 'postgres:')
  [ -n "$runs" ] || { echo "ci.yml: no postgres docker run found"; bad=1; }
  for s in $settings; do
    echo "$runs" | while IFS= read -r line; do
      case "$line" in *"$s"*) ;; *) echo "ci.yml: a postgres docker run lacks $s"; exit 1 ;; esac
    done || bad=1
  done
  for s in $settings; do
    key=${s%=off}
    grep -q "^$key = off" "$r/scripts/test-db.sh" || { echo "test-db.sh: $key is not off"; bad=1; }
    grep -q "$s" "$r/crates/katwork-server/tests/e2e_compose.rs" || { echo "e2e_compose.rs: test stack lacks $s"; bad=1; }
    for f in docker-compose.yml docker-compose.https.yml docker-compose.demo.yml; do
      ! grep -q "${s%=off}" "$r/$f" || { echo "$f: production must keep ${s%=off} on"; bad=1; }
    done
  done
  return $bad
}

if [ "${1:-}" != --planted ]; then
  check "$root" || exit 1
  # Self-test: a planted defect per rule must turn the check red.
  tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT HUP INT TERM
  plant() { # name file sed-expr
    rm -rf "$tmp/t"; mkdir -p "$tmp/t/.github/workflows" "$tmp/t/scripts" "$tmp/t/crates/katwork-server/tests"
    cp "$root/.github/workflows/ci.yml" "$tmp/t/.github/workflows/"
    cp "$root/scripts/test-db.sh" "$tmp/t/scripts/"
    cp "$root/crates/katwork-server/tests/e2e_compose.rs" "$tmp/t/crates/katwork-server/tests/"
    cp "$root"/docker-compose.yml "$root"/docker-compose.https.yml "$root"/docker-compose.demo.yml "$tmp/t/"
    sed -i "$3" "$tmp/t/$2"
    if check "$tmp/t" >/dev/null; then echo "planted defect not caught: $1"; exit 1; fi
  }
  plant ci-fsync .github/workflows/ci.yml '0,/fsync=off/s//fsync=on/'
  plant test-db scripts/test-db.sh 's/^fsync = off/fsync = on/'
  plant e2e crates/katwork-server/tests/e2e_compose.rs 's/full_page_writes=off/full_page_writes=on/'
  plant prod docker-compose.yml 's/^services:/services:\n# fsync = off/'
fi
