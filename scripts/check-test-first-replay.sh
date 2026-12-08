#!/usr/bin/env bash
# Replays scripts/check-test-first.py on two merged ranges that dropped tests (#279, #277).
# Each must fail and name the removing commit with its tests on one line (#288).
# Usage: check-test-first-replay.sh [guard-dir]   (default: the scripts dir of this file)
set -uo pipefail
guard="${1:-$(cd "$(dirname "$0")" && pwd)}"
fail=0

# replay <merge> <commit> <test>...
replay() {
  local merge="$1" commit="$2" out rc line t
  shift 2
  if ! git cat-file -e "$merge^2" 2>/dev/null; then
    echo "replay $merge: merge commit not in this checkout (fetch-depth 0 needed)"; fail=1; return
  fi
  out="$(python3 -IB -- "$guard/check-test-first.py" "$merge^1" "$merge^2" 2>&1)"
  rc=$?
  if [ "$rc" -eq 0 ]; then
    echo "replay $merge: check exited 0, expected a failure"; fail=1
  fi
  line="$(printf '%s\n' "$out" | grep -E "^$commit" | head -n 1)"
  if [ -z "$line" ]; then
    echo "replay $merge: output does not name commit $commit"; fail=1; return
  fi
  for t in "$@"; do
    if ! printf '%s\n' "$line" | grep -qF "'$t'"; then
      echo "replay $merge: commit $commit line lacks removed test $t"; fail=1
    fi
  done
  echo "replay $merge: exit=$rc commit=$commit tests=$#"
}

replay aacab18 b170dc1 \
  a_column_with_a_wrapped_cell_is_not_pinned_to_its_short_cell \
  a_line_that_crosses_its_rule_is_not_a_fitted_width \
  the_retry_sends_the_widest_of_the_measured_kept_and_fitted_widths_that_fits_the_page \
  the_widened_retry_leaves_an_auto_column_room_for_its_widest_word
replay a11c528 f79947b well_formed_thai_is_never_refused_as_stray

if [ "$fail" -ne 0 ]; then echo "check-test-first replay: FAIL"; else echo "check-test-first replay: OK"; fi
exit "$fail"
