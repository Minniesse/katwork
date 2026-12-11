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
  env ${RUNENV:-} KATWORK_PROBE_LOG="$d/log" bash "$step" "$d/nextest" 2>/dev/null | { sleep "${3:-0}"; cat > "$d/out"; }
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

# 5. Inherited errexit (SHELLOPTS) must not hide nextest's failure status.
RUNENV=SHELLOPTS=errexit run errexit 'echo "probe line e" >> "$KATWORK_PROBE_LOG"; exit 37'
[ "$rc" = 37 ] || bad "errexit: status $rc, want 37"
[ "$(lines)" = 1 ] || bad "errexit: complete copy has $(lines) lines"
RUNENV=

# 6. SIGTERM to the outer shell of the exact ci.yml step body (the step runs it as `bash -e`),
# while nextest runs and stdout is backed up: all lines still printed, status 143.
d="$tmp/outer"; mkdir -p "$d/bin"
runline=$(grep -m1 '^ *run: exec bash scripts/ci-nextest-probe.sh' "$root/.github/workflows/ci.yml" | sed 's/^ *run: //')
[ -n "$runline" ] || bad "outer: ci.yml step line not found"
printf '%s\n' "$runline" > "$d/body.sh"
printf '#!/bin/sh\n%s\ntouch "%s/ready"\nexec sleep 30\n' "$(write_n 120)" "$d" > "$d/bin/cargo"
chmod +x "$d/bin/cargo"
( cd "$root" && PATH="$d/bin:$PATH" KATWORK_PROBE_LOG="$d/log" bash -e "$d/body.sh" > >(sleep 3; cat > "$d/out") 2>/dev/null ) &
pid=$!
for _ in $(seq 100); do [ -e "$d/ready" ] && break; sleep 0.1; done
[ -e "$d/ready" ] || bad "outer: stand-in never ready"
# $pid is the subshell; the step's bash (exec'd into the wrapper) is its only child.
outer=$pid
for c in $(pgrep -P "$pid"); do tr '\0' ' ' < "/proc/$c/cmdline" 2>/dev/null | grep -q "scripts/ci-nextest-probe.sh" && outer=$c; done
tr '\0' ' ' < "/proc/$outer/cmdline" | grep -q "scripts/ci-nextest-probe.sh" || bad "outer: step shell not found"
kill -TERM "$outer" 2>/dev/null
for _ in $(seq 100); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
if kill -0 "$pid" 2>/dev/null; then bad "outer: still running 10s after SIGTERM"; kill -KILL "$pid" "$outer" 2>/dev/null; fi
wait "$pid"; rc=$?
out=$d/out
for _ in $(seq 100); do [ "$(lines 2>/dev/null)" = 120 ] && break; sleep 0.1; done
[ "$rc" = 143 ] || bad "outer: status $rc"
[ "$(lines)" = 120 ] || bad "outer: complete copy has $(lines) of 120 lines"

# 7. No tail process is left behind.
! pgrep -f "tail -n \+1 -F $tmp" >/dev/null || bad "tail left running"

[ "$fail" = 0 ] && echo "ci-nextest-probe: ok"
exit "$fail"
