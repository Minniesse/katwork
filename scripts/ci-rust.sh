#!/usr/bin/env bash
set -euo pipefail

# The service running a self-hosted runner may omit Cargo's bin directory.
cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin"
export PATH="$cargo_bin:$PATH"
if ! command -v rustup >/dev/null; then
    curl --proto '=https' --tlsv1.2 --retry 3 -fsSL https://sh.rustup.rs |
        sh -s -- --default-toolchain none --no-modify-path -y
fi
echo "$cargo_bin" >> "$GITHUB_PATH"
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --no-self-update "$@"
