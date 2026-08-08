#!/usr/bin/env bash
# A/B benchmark of the emulator across two git refs.
#
# METHODOLOGY (learned the hard way — see PROGRESS_LOG "PERFORMANCE PASS"):
#
#  * Compare **user CPU time**, not wall clock. This box is a VM whose host
#    speed drifts >2x *within a single rep* (same binary measured 5.27 s vs
#    12.99 s user; 13 s user vs 22 s wall under load). Wall clock measures the
#    neighbours as much as the code.
#  * Run the two variants **concurrently**, not interleaved. Interleave-then-min
#    just selects the luckiest window: a 4-way run showed times rising by
#    position in one rep and falling in the next. Running the pair side by side
#    exposes both to the same conditions. Ratios reproduce to ±0.03 this way.
#  * Give every run its **own output file**. The earlier version wrote both
#    variants to one shared path, so a stray boot_test from a killed benchmark
#    rewrote it mid-comparison and the harness reported DIVERGED for a
#    byte-identical change.
#  * Absolute numbers here are meaningless across time — the host varied ~3.7x
#    on an identical binary within one session. **Only report ratios.**
#
# Usage: tools/bench.sh [BASE_REF] [OPT_REF] [REPS] [INSNS]
#   defaults: 14fdcb3 (the initial commit) HEAD 3 3000000000
#
# NOTE: commit SHAs were rewritten on 2026-08-08 (author rewrite via
# filter-branch), so pre-rewrite hashes like fefe5b2 no longer resolve.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="$PWD"

BASE_REF="${1:-14fdcb3}"
OPT_REF="${2:-HEAD}"
REPS="${3:-3}"
INSNS="${4:-3000000000}"
GOLDEN_MD5="${GOLDEN_MD5:-1550bd17ceb9d6815fa4df7372c06ca8}"

export RUSTUP_HOME="$REPO/toolchain/rustup"
export CARGO_HOME="$REPO/toolchain/cargo"
export PATH="$CARGO_HOME/bin:$PATH"

WORK=/var/tmp/baobench
mkdir -p "$WORK"

# A leftover boot_test skews every measurement and can clobber output files.
if pgrep -x boot_test >/dev/null 2>&1; then
  echo "WARNING: boot_test already running — results will be unreliable:" >&2
  pgrep -af boot_test >&2
  echo "kill them first, or set ALLOW_STRAY=1" >&2
  [ "${ALLOW_STRAY:-0}" = 1 ] || exit 1
fi

build() { # ref -> binary path
  local ref="$1" sha wt
  if ! sha="$(git rev-parse --short "$ref" 2>/dev/null)"; then
    echo "ERROR: ref '$ref' does not resolve. Commit SHAs were rewritten on" >&2
    echo "2026-08-08; pre-rewrite hashes (e.g. fefe5b2) are gone. Root is now:" >&2
    git log --oneline | tail -1 >&2
    exit 2
  fi
  wt="$WORK/wt-$sha"
  if [ ! -x "$WORK/boot_test-$sha" ]; then
    rm -rf "$wt"
    git worktree add -q --detach "$wt" "$ref"
    ( cd "$wt" && CARGO_TARGET_DIR="$WORK/target-$sha" \
        cargo build --release --quiet --bin boot_test )
    cp "$WORK/target-$sha/release/boot_test" "$WORK/boot_test-$sha"
    git worktree remove --force "$wt" 2>/dev/null || true
  fi
  echo "$WORK/boot_test-$sha"
}

BASE_BIN="$(build "$BASE_REF")"
OPT_BIN="$(build "$OPT_REF")"
echo "BASE $BASE_REF -> $BASE_BIN"
echo "OPT  $OPT_REF -> $OPT_BIN"
echo "reps=$REPS insns=$INSNS  concurrent pairs, user CPU"

# %U = user CPU seconds. boot_test reads web/fw relative to CWD, so run from repo.
run() { # bin tag -> writes "$WORK/u-$tag" (user secs) and "$WORK/o-$tag" (output)
  { /usr/bin/time -f %U "$1" "$INSNS" >"$WORK/o-$2.log"; } 2>"$WORK/u-$2"
}

declare -a RATIOS
for r in $(seq 1 "$REPS"); do
  run "$BASE_BIN" "base-$r" &  p1=$!
  run "$OPT_BIN"  "opt-$r"  &  p2=$!
  wait $p1 $p2
  b=$(tail -1 "$WORK/u-base-$r"); o=$(tail -1 "$WORK/u-opt-$r")
  mb=$(md5sum "$WORK/o-base-$r.log" | cut -d' ' -f1)
  mo=$(md5sum "$WORK/o-opt-$r.log"  | cut -d' ' -f1)
  eq="ok"; [ "$mb" = "$mo" ] || eq="DIVERGED ($mb vs $mo)"
  if [ "$INSNS" = 3000000000 ] && [ "$mb" != "$GOLDEN_MD5" ]; then
    eq="$eq; BASE NOT GOLDEN ($mb)"
  fi
  RATIOS+=("$(awk -v b="$b" -v o="$o" 'BEGIN{printf "%.4f", b/o}')")
  printf "  rep%-2s base %7ss  opt %7ss  user-CPU ratio %s  %s\n" \
         "$r" "$b" "$o" "${RATIOS[-1]}" "$eq"
done

printf '%s\n' "${RATIOS[@]}" | sort -g | awk '{a[NR]=$1} END{
  med = (NR%2) ? a[(NR+1)/2] : (a[NR/2]+a[NR/2+1])/2
  printf "\nspeedup: median %.3fx over %d pairs (min %.3f, max %.3f)\n", med, NR, a[1], a[NR]
}'
