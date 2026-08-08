#!/usr/bin/env bash
# Regression check: unit tests, differential test, boot milestone greps.
set -euo pipefail
cd "$(dirname "$0")"
export RUSTUP_HOME="$PWD/toolchain/rustup"
export CARGO_HOME="$PWD/toolchain/cargo"
export PATH="$CARGO_HOME/bin:$PATH"
export CARGO_TARGET_DIR=/tmp/baomulator-target

echo "== cargo test =="
cargo test --quiet 2>&1 | grep -E 'test result|FAILED' | sort | uniq -c

echo "== differential test =="
python3 tools/rv32diff.py > /tmp/cases.txt
cargo build --release --quiet --bins
/tmp/baomulator-target/release/difftest < /tmp/cases.txt | tail -1

# The committed browser module is the product, and nothing else in this script
# touches it: every other check runs the native binary, so a stale
# web/baomulator.wasm is invisible. It has already happened once — the module
# shipped for a while without the decoded-block engine, costing browser users
# ~1.3x. The wasm build is reproducible, so a plain md5 comparison is enough.
echo "== committed wasm is current =="
cargo build --release --quiet --target wasm32-unknown-unknown
FRESH="$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/baomulator.wasm"
if cmp -s "$FRESH" web/baomulator.wasm; then
  echo "  PASS: web/baomulator.wasm matches a fresh build"
else
  echo "  STALE: web/baomulator.wasm differs from a fresh build — run ./build.sh"
  echo "    committed $(md5sum < web/baomulator.wasm) $(stat -c%s web/baomulator.wasm) bytes"
  echo "    fresh     $(md5sum < "$FRESH") $(stat -c%s "$FRESH") bytes"
fi

echo "== boot milestones =="
MAX="${1:-2000000000}"
LOG=/tmp/baomulator-check.log
timeout 600 /tmp/baomulator-target/release/boot_test "$MAX" > "$LOG" 2>&1 || true
for m in "Xous Loader" "Kernel signature check by key @ 2/2(beta)" \
         "flash ID (init): 1820c2" "Generating swap key...done!" \
         "Swap signature check by key @ 2/2(beta)" "Jumping to kernel" \
         "KERNEL HANDOFF" "Welcome to" "bao_video: my PID is 11" \
         "panicked"; do
  if grep -aq "$m" "$LOG"; then echo "  PASS: $m"; else echo "  MISS: $m"; fi
done
tail -3 "$LOG"
