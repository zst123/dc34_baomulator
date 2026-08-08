#!/usr/bin/env bash
# Interleaved A/B benchmark of the emulator across two git refs.
#
# Why interleaved: this box has 4 cores and background agents/builds routinely
# perturb wall clock by 2x. Running all of A then all of B attributes that drift
# to the change. Interleaving A,B,A,B... and taking the MIN per variant cancels
# most of it — min is the right statistic because contention only ever makes a
# run slower, never faster.
#
# Usage: tools/bench.sh [BASE_REF] [OPT_REF] [REPS] [INSNS]
#   defaults: fefe5b2 HEAD 3 3000000000
#
# Each ref is built into its own CARGO_TARGET_DIR under /var/tmp (NOT /tmp,
# which is a 3.7 GB tmpfs that has been exhausted by concurrent builds before).
# Also verifies both refs produce the golden console output, so a "speedup" that
# silently changed emulated behaviour is caught rather than reported.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="$PWD"

BASE_REF="${1:-fefe5b2}"
OPT_REF="${2:-HEAD}"
REPS="${3:-3}"
INSNS="${4:-3000000000}"
GOLDEN_MD5="${GOLDEN_MD5:-1550bd17ceb9d6815fa4df7372c06ca8}"

export RUSTUP_HOME="$REPO/toolchain/rustup"
export CARGO_HOME="$REPO/toolchain/cargo"
export PATH="$CARGO_HOME/bin:$PATH"

WORK=/var/tmp/baobench
mkdir -p "$WORK"

build() { # ref -> prints binary path
  local ref="$1" sha wt
  sha="$(git rev-parse --short "$ref")"
  wt="$WORK/wt-$sha"
  if [ ! -x "$WORK/boot_test-$sha" ]; then
    rm -rf "$wt"
    git worktree add -q --detach "$wt" "$ref" 2>/dev/null || git worktree add --detach "$wt" "$ref"
    ( cd "$wt" && CARGO_TARGET_DIR="$WORK/target-$sha" \
        cargo build --release --quiet --bin boot_test )
    cp "$WORK/target-$sha/release/boot_test" "$WORK/boot_test-$sha"
    git worktree remove --force "$wt" 2>/dev/null || true
  fi
  echo "$WORK/boot_test-$sha"
}

# boot_test reads firmware from web/fw relative to CWD, so always run from repo
BASE_BIN="$(build "$BASE_REF")"
OPT_BIN="$(build "$OPT_REF")"
echo "BASE $BASE_REF -> $BASE_BIN"
echo "OPT  $OPT_REF -> $OPT_BIN"
echo "reps=$REPS insns=$INSNS  (load: $(uptime | sed 's/.*load average: //'))"

declare -a BT OT
for r in $(seq 1 "$REPS"); do
  for v in base opt; do
    if [ "$v" = base ]; then bin="$BASE_BIN"; else bin="$OPT_BIN"; fi
    s=$( { /usr/bin/time -f %e "$bin" "$INSNS" >"$WORK/out-$v.log"; } 2>&1 | tail -1 )
    m=$(md5sum "$WORK/out-$v.log" | cut -d' ' -f1)
    # Equivalence is BASE-vs-OPT at this INSNS; GOLDEN_MD5 only applies at 3e9,
    # so comparing every run to it produces false alarms at other lengths.
    if [ "$v" = base ]; then
      BASE_MD5="$m"; ok="ref"
      [ "$INSNS" = 3000000000 ] && { [ "$m" = "$GOLDEN_MD5" ] && ok="golden-ok" || ok="GOLDEN MISMATCH ($m)"; }
    else
      [ "$m" = "$BASE_MD5" ] && ok="matches base" || ok="DIVERGED from base ($m vs $BASE_MD5)"
    fi
    printf "  rep%-2s %-4s %8ss  %s\n" "$r" "$v" "$s" "$ok"
    if [ "$v" = base ]; then BT+=("$s"); else OT+=("$s"); fi
  done
done

min() { printf '%s\n' "$@" | sort -g | head -1; }
BMIN=$(min "${BT[@]}"); OMIN=$(min "${OT[@]}")
awk -v b="$BMIN" -v o="$OMIN" -v n="$INSNS" 'BEGIN{
  printf "\nBASE min %.2fs  (%.1f MIPS)\n", b, n/b/1e6
  printf "OPT  min %.2fs  (%.1f MIPS)\n", o, n/o/1e6
  printf "speedup %.2fx  (%.1f%%)\n", b/o, (b-o)/b*100
}'
