#!/bin/sh
# cargo's runner (`.cargo/config.toml`): `cargo test`, `cargo nextest run`,
# `cargo bench` and `cargo run` start each binary as `run-test-binary.sh
# <binary> <arguments>`.
#
# A test binary gets a temporary folder of its own as TMPDIR, removed when it
# ends. Many tests keep a scratch folder named for their process under the
# system's temporary folder and leave it there, and cargo-nextest gives each
# test a process, so without this a week of test runs left 204 GB behind.
#
# The folder is `brightfield-runs-<uid>/<pid>-<random>`, <pid> being this
# script's. A killed run cannot remove its own, so each start first removes the
# folders whose process has ended.
#
# Anything else, such as `cargo xtask` or the app, runs as it would without
# this script. So does a test under `cargo xtask`, whose test steps make a
# temporary folder for the whole run (`RunTmp` in xtask/src/steps.rs).

# macOS drops DYLD_* from the environment of a script, and cargo names the
# folders of a build's shared libraries there. The managed edition's unit tests
# find libduckdb.dylib that way. cargo-nextest passes a copy under another
# name; under cargo itself the folders are worked out from the binary's.
if [ "$(uname)" = Darwin ] && [ -z "${DYLD_FALLBACK_LIBRARY_PATH:-}" ]; then
  if [ -n "${NEXTEST_DYLD_FALLBACK_LIBRARY_PATH:-}" ]; then
    DYLD_FALLBACK_LIBRARY_PATH=$NEXTEST_DYLD_FALLBACK_LIBRARY_PATH
  else
    built=$(dirname "$1")
    [ "$(basename "$built")" != deps ] || built=$(dirname "$built")
    managed=${BRIGHTFIELD_DUCKDB_MANAGED_DIR:-$(dirname "$built")/duckdb-managed}
    DYLD_FALLBACK_LIBRARY_PATH=$built/deps:$built:$managed/lib:${HOME:-}/lib:/usr/local/lib:/usr/lib
  fi
  export DYLD_FALLBACK_LIBRARY_PATH
fi

# cargo keeps test and bench binaries in `deps`, and the ones it runs for
# `cargo run` beside that folder.
case $1 in
  */deps/*) ;;
  *) exec "$@" ;;
esac

system=${TMPDIR:-/tmp}
system=${system%/}
case ${system##*/} in
  brightfield-tests-*) exec "$@" ;;
esac

runs=$system/brightfield-runs-$(id -u)
mkdir -p -m 700 "$runs" 2>/dev/null
# A test may leave a folder it made unreadable, which rm cannot enter.
remove() {
  rm -rf "$1" 2>/dev/null || { chmod -R u+rwx "$1"; rm -rf "$1"; } 2>/dev/null
}
if [ -O "$runs" ]; then
  for left in "$runs"/*-*; do
    pid=${left##*/}
    pid=${pid%%-*}
    kill -0 "$pid" 2>/dev/null || remove "$left"
  done
fi
if ! [ -O "$runs" ] || ! own=$(mktemp -d "$runs/$$-XXXXXX"); then
  echo "run-test-binary.sh: cannot make a temporary folder in $runs" >&2
  exit 1
fi

# A signal sent to the whole run reaches the test too. This script outlives it
# to remove the folder.
trap : HUP INT QUIT TERM
TMPDIR=$own "$@"
status=$?
remove "$own"

# End as the test did, so that a crash is reported as its signal.
if [ "$status" -gt 128 ]; then
  ulimit -c 0
  trap - HUP INT QUIT TERM
  kill -"$((status - 128))" $$ 2>/dev/null
fi
exit "$status"
