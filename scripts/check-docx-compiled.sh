#!/usr/bin/env bash
set -euo pipefail

# Run from the repository root. Arguments are the dep-info directory, the Cargo
# build's working directory (relative to the repository), and expected crate roots.
scratch=$(mktemp -d "${1:?missing dep-info directory}/docx-guard.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
rustc --edition=2024 scripts/check-docx-compiled.rs -o "$scratch/check"
"$scratch/check" "$@"
