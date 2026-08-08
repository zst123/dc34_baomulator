#!/usr/bin/env bash
# Build the Baomulator: Rust → WASM, copy assets into web/, convert firmware.
set -euo pipefail
cd "$(dirname "$0")"

export RUSTUP_HOME="$PWD/toolchain/rustup"
export CARGO_HOME="$PWD/toolchain/cargo"
export PATH="$CARGO_HOME/bin:$PATH"
# hgfs shared mount corrupts linker output; keep target on local disk
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/baomulator-target}"

cargo build --release --target wasm32-unknown-unknown

cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/baomulator.wasm" web/
mkdir -p web/fw
python3 tools/uf2conv.py web/fw research/latest/loader.uf2 research/latest/xous.uf2 research/latest/swap.uf2

echo "Built. Serve with: python3 -m http.server -d web 8000"
