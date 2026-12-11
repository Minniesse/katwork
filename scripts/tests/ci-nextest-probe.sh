#!/usr/bin/env bash
# Drives scripts/ci-nextest-probe.sh with a stand-in for nextest. Each case checks that every
# probe line reaches the step's output and that the step's exit status is the run's own.
set -uo pipefail
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
step="$root/scripts/ci-nextest-probe.sh"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
fail=0
bad() { echo "FAIL: $1"; fail=1; }

# run <name> <standin body>: sets $out (the step's stdout) and $rc.
# The reader of stdout starts late, so the step's stdout pipe backs up first.
run() {
  local name=$1 d="$tmp/$1"; mkdir -p "$d"
  printf '#!/bin/sh\n%s\n' "$2" > "$d/nextest"; chmod +x "$d/nextest"
  KATWORK_PROBE_LOG="$d/log" bash "$step" "$d/nextest" 2>/dev/null | { sleep "${3:-0}"; cat > "$d/out"; }
  rc=${PIPESTATUS[0]}
  out=$d/out
}
lines() { sed -n '/^--- probe log, complete ---$/,$p' "$out" | grep -c '^probe line'; }
write_n() { echo "i=0; while [ \$i -lt $1 ]; do echo \"probe line \$i $(printf 'x%.0s' $(seq 1 900))\" >> \"\$KATWORK_PROBE_LOG\"; i=\$((i+1)); done"; }

# 1. A line written before tail opens the file is still shown, and the status is nextest's.
run startup 'echo "probe line early" >> "$KATWORK_PROBE_LOG"; exit 0'
[ "$rc" = 0 ] || bad "startup: status $rc"
[ "$(lines)" = 1 ] || bad "startup: complete copy has $(lines) lines"

# 2. Many lines at shutdown, stdout backed up: all are in the complete copy; status 37 kept.
run shutdown "$(write_n 200); exit 37" 2
[ "$rc" = 37 ] || bad "shutdown: status $rc"
[ "$(lines)" = 200 ] || bad "shutdown: complete copy has $(lines) of 200 lines"

# 3. SIGTERM with stdout backed up: complete copy still printed, status 143.
run term "$(write_n 200); kill -TERM \$PPID; sleep 1; exit 0" 3
[ "$rc" = 143 ] || bad "term: status $rc"
[ "$(lines)" = 200 ] || bad "term: complete copy has $(lines) of 200 lines"

# 4. An unreadable log does not replace nextest's status, 0 or 37.
for s in 0 37; do
  run "unreadable$s" "rm -f \"\$KATWORK_PROBE_LOG\"; mkdir \"\$KATWORK_PROBE_LOG\"; exit $s"
  [ "$rc" = "$s" ] || bad "unreadable: status $rc, want $s"
done

# 5. No tail process is left behind.
! pgrep -f "tail -n \+1 -F $tmp" >/dev/null || bad "tail left running"

[ "$fail" = 0 ] && echo "ci-nextest-probe: ok"
exit "$fail"
