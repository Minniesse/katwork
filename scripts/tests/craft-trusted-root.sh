#!/bin/bash
# Tests for scripts/craft-trusted-root.sh with a stand-in Cosign (no network).
set -uo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d "${TMPDIR:-/tmp}/katwork-362-root.XXXXXX")
trap 'rm -rf "$work"' EXIT
failed=0
fail() { echo "FAIL $1" >&2; failed=1; }

# A Cosign whose `initialize` writes $FAKE_ROOT where the real one does, or nothing if unset.
cat >"$work/cosign" <<'S'
#!/bin/bash
[ "$1" = initialize ] || exit 2
[ -n "${FAKE_ROOT:-}" ] || exit 0
d=$HOME/.sigstore/root/tuf-repo-cdn.sigstore.dev/targets
mkdir -p "$d" && cp "$FAKE_ROOT" "$d/trusted_root.json"
S
chmod +x "$work/cosign"
printf '{"pinned":true}\n' >"$work/pinned.json"
printf '{"pinned":false}\n' >"$work/other.json"

if FAKE_ROOT=$work/pinned.json bash scripts/craft-trusted-root.sh "$work/cosign" "$work/pinned.json" "$work/same" >/dev/null 2>&1; then
    cmp -s "$work/same/trusted_root.json" "$work/pinned.json" || fail "same root: the artifact is not the fetched root"
    (cd "$work/same" && sha256sum -c trusted_root.json.sha256 >/dev/null 2>&1) || fail "same root: the .sha256 does not match"
else
    fail "an unchanged root must pass"
fi

if FAKE_ROOT=$work/other.json bash scripts/craft-trusted-root.sh "$work/cosign" "$work/pinned.json" "$work/drift" >"$work/drift.out" 2>&1; then
    fail "a changed root must fail"
else
    cmp -s "$work/drift/trusted_root.json" "$work/other.json" || fail "drift: the new root is not written for review"
    grep -q 'differs from the pinned root' "$work/drift.out" || fail "drift: no message says so"
fi

if bash scripts/craft-trusted-root.sh "$work/cosign" "$work/pinned.json" "$work/none" >"$work/none.out" 2>&1; then
    fail "no root fetched must fail, not pass"
else
    grep -q 'no trusted_root.json' "$work/none.out" || fail "no root: no message says so"
fi

[ "$failed" = 0 ] && echo "craft-trusted-root: ok"
exit "$failed"
