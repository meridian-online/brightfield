#!/usr/bin/env bash
# Run `hdiutil ARGS…` with a time limit.
#
#   scripts/hdiutil-limited.sh create|attach|detach|info …
#
# Exits with hdiutil's own status, or 124 when the limit passed and the call
# was stopped, with a message on stderr naming the call and what was running
# under it.
#
# WHY. An `hdiutil create` in the packaging self-tests once sat for almost
# five hours with its newfs_apfs child using no CPU. Nothing above it had a
# limit, so the nightly posted no verdict and held one of the two gate lanes.
# macOS has no timeout(1), and signalling hdiutil alone is not enough: that
# stall left newfs_apfs and a diskimages-helper running after SIGTERM, and the
# helper needed SIGKILL. The helpers also lead process groups of their own, so
# this walks the process tree instead of signalling one group.
#
# The limit is 600 seconds for `create`, which copies and compresses the whole
# payload, and 120 for the rest. A healthy call takes seconds.
# BRIGHTFIELD_HDIUTIL_LIMIT_SECONDS overrides both; the self-test uses it.
#
# A `create` that fails with "Resource busy" is tried up to four times, five
# seconds apart, each with the full limit. One such failure stopped a gate
# whose change touched no packaging, and the same step passed in the gates
# around it. Any other failure, and a stall, is reported at once. The other
# verbs are not retried here: their callers do it, with a clean-up between
# tries. BRIGHTFIELD_HDIUTIL_RETRY_SECONDS overrides the wait, for the
# self-test.
set -uo pipefail

case "${1:?usage: scripts/hdiutil-limited.sh VERB [ARGS…]}" in
create) limit=600 ;;
*) limit=120 ;;
esac
limit="${BRIGHTFIELD_HDIUTIL_LIMIT_SECONDS:-$limit}"
GRACE_SECONDS=3
CREATE_TRIES=4
RETRY_SECONDS="${BRIGHTFIELD_HDIUTIL_RETRY_SECONDS:-5}"

# live_tree PID… — the given processes and all their descendants that are still
# running, one per line. A zombie has already ended, so it is left out.
live_tree() {
  ps -eo pid=,ppid=,stat= | awk -v roots="$*" '
    BEGIN { n = split(roots, r, " "); for (i = 1; i <= n; i++) seen[r[i]] = 1 }
    { pid[NR] = $1; ppid[NR] = $2; stat[NR] = $3 }
    END {
      do {
        grew = 0
        for (i = 1; i <= NR; i++)
          if (!(pid[i] in seen) && (ppid[i] in seen)) { seen[pid[i]] = 1; grew = 1 }
      } while (grew)
      for (i = 1; i <= NR; i++)
        if ((pid[i] in seen) && stat[i] !~ /^Z/) print pid[i]
    }'
}

# stop_tree — SIGTERM, then SIGKILL for whatever outlives the grace period.
# `known` only grows: a helper whose parent has ended belongs to init, and can
# no longer be found by walking down from hdiutil.
stop_tree() {
  local known="$child" live end
  known="$known $(live_tree $known | tr '\n' ' ')"
  # shellcheck disable=SC2086 # a list of pids, split on purpose
  kill -TERM $known 2>/dev/null
  end=$((SECONDS + GRACE_SECONDS))
  while live="$(live_tree $known | tr '\n' ' ')" && [ -n "$live" ]; do
    known="$known $live"
    if [ "$SECONDS" -ge "$end" ]; then
      # shellcheck disable=SC2086
      kill -KILL $live 2>/dev/null
      # A process stuck in the kernel ignores SIGKILL too, so this does not
      # wait for it for ever.
      [ "$SECONDS" -lt $((end + GRACE_SECONDS)) ] || break
    fi
    sleep 0.2
  done
  survivors="$live"
}

survivors=""
child=""
errors=""
# A background job of a script ignores Ctrl+C, so pass a stop on to it. This
# script then dies of the signal itself: a calling script carries on after a
# child that only exits with 130.
trap 'stop_tree; trap - INT; kill -INT $$' INT
trap 'stop_tree; exit 143' TERM HUP
trap '[ -z "$errors" ] || rm -f "$errors"' EXIT

# run_limited ARGS… — one hdiutil call, stopped with status 124 at the limit.
run_limited() {
  hdiutil "$@" &
  child=$!
  SECONDS=0
  while kill -0 "$child" 2>/dev/null; do
    if [ "$SECONDS" -ge "$limit" ]; then
      {
        echo "hdiutil-limited: STALLED: \`hdiutil $*\` was still running after ${limit} s, so it was stopped."
        echo "  What was running under it (pid, parent, state, CPU time, command):"
        for pid in $(live_tree "$child"); do
          ps -o pid=,ppid=,stat=,time=,command= -p "$pid" | sed 's/^/    /'
        done
      } >&2
      stop_tree
      [ -z "$survivors" ] ||
        echo "hdiutil-limited: still running after SIGKILL: ${survivors}" >&2
      return 124
    fi
    sleep 0.2
  done
  wait "$child"
  local status=$?
  child="" # ended, so a stop during the wait between tries signals nothing
  return "$status"
}

if [ "$1" != create ]; then
  run_limited "$@"
  exit
fi

# hdiutil's stderr goes through a file so the reason can be read, and is
# printed after each try.
errors="$(mktemp "${TMPDIR:-/tmp}/bf-hdiutil.XXXXXX")" || exit 1
try=1
while :; do
  run_limited "$@" 2>"$errors"
  status=$?
  cat "$errors" >&2
  if [ "$status" -eq 0 ] || [ "$status" -eq 124 ] || [ "$try" -ge "$CREATE_TRIES" ] ||
    ! grep -q 'Resource busy' "$errors"; then
    exit "$status"
  fi
  try=$((try + 1))
  echo "hdiutil-limited: the resource was busy; try ${try} of ${CREATE_TRIES} in ${RETRY_SECONDS} s" >&2
  sleep "$RETRY_SECONDS"
done
