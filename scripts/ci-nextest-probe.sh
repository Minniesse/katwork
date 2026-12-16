#!/usr/bin/env bash
# Runs the command given as arguments (nextest) while showing the probe log's lines live.
# nextest hides a passing test's stderr, so the long-test probe (#257) and sqlx's slow-acquire
# warning also append their lines to $KATWORK_PROBE_LOG. `tail` shows them while the run goes
# on; the whole file is printed once on every exit path (end, SIGTERM, SIGINT), so no line is
# lost to the follower's start or stop. The exit status is the command's own, 143 for SIGTERM,
# 130 for SIGINT; a failed log read never replaces it. Tested by scripts/tests/ci-nextest-probe.sh.
set -uo pipefail
probe_log=${KATWORK_PROBE_LOG:?KATWORK_PROBE_LOG is not set}
: > "$probe_log"
tail -n +1 -F "$probe_log" &
tail_pid=$!
status=0
cleanup() {
  trap "" TERM INT  # a second signal must not cut the print short
  kill "$tail_pid" 2>/dev/null || true
  wait "$tail_pid" 2>/dev/null || true
  printf '\n--- probe log, complete ---\n'  # a killed tail may leave a partial line
  cat "$probe_log" || true
}
trap 'cleanup; exit "$status"' EXIT
trap 'status=143; kill "$cmd_pid" 2>/dev/null; exit 143' TERM
trap 'status=130; kill "$cmd_pid" 2>/dev/null; exit 130' INT
# Background plus `wait`: a signal runs its trap at once instead of after the command ends.
# `|| status=$?` keeps the command's status when errexit is inherited (SHELLOPTS).
cmd_pid=
"$@" &
cmd_pid=$!
wait "$cmd_pid" || status=$?
