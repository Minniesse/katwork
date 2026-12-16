#!/bin/bash
# The Craft runtime image refuses to serve unless its signed inventory checks out.
# Usage: bash scripts/tests/craft-runtime.sh [case]   (needs Docker; it never skips)
# Cases: refuses_unsigned, local_opt_in_warns_once, extra_file_refused, tampered_file_refused.
# It builds from a fixture native tree, so it needs no real Craft CLIs, and removes every image
# and container it made by ID.
set -uo pipefail
cd "$(dirname "$0")/../.."

want=${1:-}
tag=katwork-362-$$
work=$(mktemp -d "${TMPDIR:-/tmp}/katwork-362-runtime.XXXXXX")
failed=0

cleanup() {
    # image IDs the builds made, recorded in a file because `build` runs in a subshell
    [ -f "$work/ids" ] && while read -r id; do docker image rm -f "$id" >/dev/null 2>&1; done <"$work/ids"
    rm -rf "$work"
}
trap cleanup EXIT

fail() { echo "FAIL $1: $2" >&2; failed=1; }

build() { # <dockerfile> <context> <tag> [build args...]; prints the image ID
    local file=$1 ctx=$2 name=$3
    shift 3
    docker build -q -f "$file" -t "$name" "$@" "$ctx" >"$work/id" 2>"$work/build.err" || {
        cat "$work/build.err" >&2
        return 1
    }
    cat "$work/id" >>"$work/ids"
    cat "$work/id"
}

run() { # <image> [docker run args before the image...] ; sets $out and $code
    local image=$1
    shift
    out=$(docker run --rm --network none --read-only --init --tmpfs /work "$@" "$image" serve 2>&1)
    code=$?
}

if ! command -v docker >/dev/null || ! docker version >/dev/null 2>&1; then
    echo "FAIL: docker is required" >&2
    exit 1
fi

mkdir -p "$work/native/usr/lib/katwork-craft/bin" "$work/native/usr/share/fonts/katwork"
printf 'fixture cli\n' >"$work/native/usr/lib/katwork-craft/bin/example-cli"
printf 'fixture font\n' >"$work/native/usr/share/fonts/katwork/example.ttf"
printf 'FROM scratch\nCOPY native/ /\n' >"$work/native.Dockerfile"
native=$(build "$work/native.Dockerfile" "$work" "$tag-native") || { echo "FAIL: native fixture" >&2; exit 1; }
runtime=$(build docker/craft.Dockerfile . "$tag-runtime" --build-arg "NATIVE_TREE=$native" --target runtime) \
    || { echo "FAIL: runtime image" >&2; exit 1; }

derive() { # <name> <Dockerfile body after FROM> ; prints the image ID
    printf 'FROM %s\n%s\n' "$runtime" "$2" >"$work/$1.Dockerfile"
    build "$work/$1.Dockerfile" "$work" "$tag-$1"
}

case_refuses_unsigned() {
    run "$runtime"
    [ "$code" = 78 ] || fail refuses_unsigned "exit $code, want 78: $out"
    [ "$(printf '%s\n' "$out" | grep -c '^craft_image_unverified: ')" = 1 ] \
        || fail refuses_unsigned "want exactly one craft_image_unverified line: $out"
    printf '%s' "$out" | grep -q 'local builds are not allowed' \
        || fail refuses_unsigned "the reason is not the missing signature: $out"
}

case_local_opt_in_warns_once() {
    run "$runtime" -e KATWORK_CRAFT_ALLOW_LOCAL=1
    [ "$code" = 70 ] || fail local_opt_in_warns_once "exit $code, want 70 (verified, serve not built yet): $out"
    [ "$(printf '%s\n' "$out" | grep -c 'local build, the binary list is not signed')" = 1 ] \
        || fail local_opt_in_warns_once "want the local warning exactly once: $out"
}

case_extra_file_refused() {
    local id
    id=$(derive extra 'COPY native/usr/lib/katwork-craft/bin/example-cli /usr/lib/katwork-craft/extra') \
        || { fail extra_file_refused "cannot build the derived image"; return; }
    run "$id" -e KATWORK_CRAFT_ALLOW_LOCAL=1
    [ "$code" = 78 ] || fail extra_file_refused "exit $code, want 78: $out"
    printf '%s' "$out" | grep -q 'unlisted file: "/usr/lib/katwork-craft/extra"' \
        || fail extra_file_refused "not refused as unlisted: $out"
}

case_tampered_file_refused() {
    local id
    id=$(derive tampered 'COPY native/usr/share/fonts/katwork/example.ttf /usr/lib/katwork-craft/bin/example-cli') \
        || { fail tampered_file_refused "cannot build the derived image"; return; }
    run "$id" -e KATWORK_CRAFT_ALLOW_LOCAL=1
    [ "$code" = 78 ] || fail tampered_file_refused "exit $code, want 78: $out"
    printf '%s' "$out" | grep -q 'hash mismatch: "/usr/lib/katwork-craft/bin/example-cli"' \
        || fail tampered_file_refused "not refused as a hash mismatch: $out"
}

for c in refuses_unsigned local_opt_in_warns_once extra_file_refused tampered_file_refused; do
    if [ -z "$want" ] || [ "$want" = "$c" ]; then
        "case_$c"
        echo "ran $c"
    fi
done
[ "$failed" = 0 ] && echo "craft-runtime: ok"
exit "$failed"
