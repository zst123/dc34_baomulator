#!/usr/bin/env bash
# Build the Baomulator: Rust → WASM, copy assets into web/, convert firmware.
set -euo pipefail
cd "$(dirname "$0")"

export RUSTUP_HOME="$PWD/toolchain/rustup"
export CARGO_HOME="$PWD/toolchain/cargo"
export PATH="$CARGO_HOME/bin:$PATH"
# hgfs shared mount corrupts linker output; keep target on local disk
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/baomulator-target}"

# No `-C panic=abort` here on purpose: wasm32-unknown-unknown has no unwinder,
# so abort is already the target default. Verified — building with and without
# the flag produces a byte-identical module (md5 ba2e8752…, 106642 bytes, no
# rust_eh_personality / _Unwind_Resume / panic_fmt in either). Passing it would
# only make RUSTFLAGS differ between `./build.sh` and a plain `cargo build`,
# which thrashes the build cache for no benefit.
# `panic = "abort"` is also deliberately absent from Cargo.toml's
# [profile.release] — there it applies to the rlib the test harness links and
# breaks `cargo test --release` outright. See the note in Cargo.toml.
cargo build --release --target wasm32-unknown-unknown

cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/baomulator.wasm" web/
mkdir -p web/fw
python3 tools/uf2conv.py web/fw research/latest/loader.uf2 research/latest/xous.uf2 research/latest/swap.uf2

echo "Built. Serve with: python3 -m http.server -d web 8000"
