#!/bin/bash
# The signed-fixture tests (ignored without Cosign) must run in CI with the same pinned Cosign the
# fixture signer installs, or the verify-and-accept path of katwork-craft is never exercised.
set -uo pipefail
cd "$(dirname "$0")/../.."
ci=.github/workflows/ci.yml
fixture=.github/workflows/craft-fixture.yml
failed=0
fail() { echo "FAIL $1" >&2; failed=1; }

pin=$(sed -n 's/^ *cosign-release: *//p' "$fixture" | head -1)
[ -n "$pin" ] || fail "the fixture workflow names no cosign-release"
[ "$(sed -n 's/^ *cosign-release: *//p' "$ci" | sort -u)" = "$pin" ] \
    || fail "ci.yml must install Cosign $pin, the version the fixture signer uses"
installer=$(sed -n 's#^ *- uses: \(sigstore/cosign-installer@[0-9a-f]\{40\}\).*#\1#p' "$fixture" | head -1)
grep -q "uses: $installer" "$ci" || fail "ci.yml must use the same pinned cosign-installer as the fixture workflow"
grep -Eq 'KATWORK_TEST_COSIGN="?\$\(command -v cosign\)"? cargo test --locked -p katwork-craft --test signed -- --ignored' "$ci" \
    || fail "ci.yml must run the signed tests with KATWORK_TEST_COSIGN set to the installed cosign"

[ "$failed" = 0 ] && echo "craft-signed-wired: ok"
exit "$failed"
