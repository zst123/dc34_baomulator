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
