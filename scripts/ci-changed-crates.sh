#!/usr/bin/env bash
# Prints the workspace packages the changed paths on stdin affect, space separated.
# Usage: git diff --no-renames --name-only BASE...HEAD | scripts/ci-changed-crates.sh
#        scripts/ci-changed-crates.sh --self-test
set -euo pipefail

select_crates() {
    sed -n 's#^crates/\([^/]*\)/.*#\1#p' | sort -u | tr '\n' ' '
}

self_test() {
    local failed=0 got
    expect() { # <expected> <paths...>
        local want=$1
        shift
        got=$(printf '%s\n' "$@" | select_crates | sed 's/ $//')
        if [[ "$got" != "$want" ]]; then
            echo "FAIL: [$*] selected [$got], wanted [$want]" >&2
            failed=1
        fi
    }
    expect 'a b c' Cargo.lock
    expect 'a b c' Cargo.toml
    expect '' README.md docs/x.md
    expect 'a b' crates/a/src/lib.rs
    expect 'c' crates/c/src/lib.rs
    expect '' crates/gone/src/lib.rs
    expect 'a b c' crates/c/src/x.rs crates/a/src/x.rs
    expect 'b' crates/b/tests/t.rs
    exit "$failed"
}

if [[ "${1:-}" == --self-test ]]; then
    self_test
fi
select_crates
