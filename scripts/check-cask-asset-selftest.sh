#!/usr/bin/env bash
# Regression and mutation test for scripts/check-cask-asset.sh.
#
# The check itself can only run on a tag: it needs a published release and a
# rewritten tap cask to address. That is exactly the shape that rots, because
# nothing exercises it between releases and a release is the worst moment to
# discover the check stopped reddening. So this file stands a throwaway HTTP
# server in front of throwaway assets, writes casks against it, asserts on exit
# codes and messages, and then runs the same assertions against deliberately
# broken copies of the check so that a self-test which stopped detecting turns
# red on a pull request.
#
# In addition to the real two-architecture cask produced by
# scripts/write-brightfield-cask.sh, this file tests a three-architecture cask
# fixture. With only two pairs, "first" and "last" exhaust the file, so a loop
# that checked only the ends and skipped interior pairs would pass every
# two-pair test. A third pair separates first-and-last-only from correct.
#
# What is asserted:
#
#   1. the real two-architecture cask passes, names both urls and digests,
#      prints "2 of 2 pair(s) fetched and matched", and ignores livecheck's url;
#   2. a three-architecture cask passes, names all three urls and digests, and
#      prints "3 of 3 pair(s) fetched and matched";
#   3. a wrong checksum fails on the first, middle and last pair alike, naming
#      the url, the declared digest and the actual digest;
#   4. a url that 404s fails and names "HTTP 404" (on both first and last pair);
#   5. a checksum that is not a sha256 fails;
#   6. a cask with no pairs, missing version or url, an unpaired architecture
#      or sha256 key, or a duplicate key is a hard failure (exit 2);
#   7. --min-pairs refuses a cask that lost an architecture;
#   8. a url template that lost `#{arch}` expands to one url for multiple
#      architectures and is refused;
#   9. when CHECK_CASK_ASSET is unset, deliberately broken copies of the check
#      (always-exit-0, digest-comparison-gone, first-pair-only,
#      http-status-ignored, min-pairs-guard-gone, same-url-guard-gone,
#      last-pair-only, first-and-last-only, and first-and-last-only with the
#      reconciliation guard disabled) must each make this self-test fail, and
#      differential checks prove the `matched + failures == pairs` guard refuses
#      a loop that skips pairs.
#
# Usage:  ./scripts/check-cask-asset-selftest.sh
#
# CHECK_CASK_ASSET may point at a copy of the check under test. When set, only
# the functional assertions run (used by the mutation section below).
#
# Exit:   0 all assertions passed, 1 an assertion failed, 2 the self-test could
#         not run (missing tool, server failure, generator error, or bad mutant).
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MUTATION_MODE=0
if [[ -z "${CHECK_CASK_ASSET:-}" ]]; then
	MUTATION_MODE=1
fi
CHECK="${CHECK_CASK_ASSET:-$HERE/check-cask-asset.sh}"

[[ -x "$CHECK" ]] || {
	echo "selftest: $CHECK is missing or not executable" >&2
	exit 2
}

# python3 serves the fixture assets and writes the mutants. It is present on
# the hosted runner this workflow uses and on a developer macOS box; if it ever
# is not, this must be a loud failure rather than a skip. A self-test that
# skips is a self-test that reports green while proving nothing.
command -v python3 >/dev/null 2>&1 || {
	echo "selftest: python3 is required to serve the fixture assets" >&2
	exit 2
}

failures=0
ok() { printf '  ok    %s\n' "$1"; }
bad() {
	printf '  FAIL  %s\n' "$1"
	failures=$((failures + 1))
}

TMP="$(mktemp -d)" || exit 2
SERVER_PID=""
cleanup() {
	if [[ -n "$SERVER_PID" ]]; then
		# `wait` after the kill so the shell reaps the job here rather than
		# printing "Terminated" over the last line of the report.
		kill "$SERVER_PID" 2>/dev/null
		wait "$SERVER_PID" 2>/dev/null
	fi
	rm -rf "$TMP"
}
trap cleanup EXIT

# ---------------------------------------------------------------------------
# Fixture assets and a server in front of them.
#
# Three assets with distinct bytes so no two share a digest: two identical
# assets would let a check that paired the wrong url with the wrong checksum
# pass anyway. The digests below are computed from the files rather than
# pasted: a pasted digest would make case 1 pass for the wrong reason the
# moment the fixture changed.
# ---------------------------------------------------------------------------
# Laid out the way the release lays them out: a directory per tag, and the
# architecture in the file name. v0.0.2 holds the arm image only (intel
# missing); v0.0.3 holds the intel image only (arm missing).
mkdir -p "$TMP/assets/v0.0.1" "$TMP/assets/v0.0.2" "$TMP/assets/v0.0.3"
ARM_FILE="$TMP/assets/v0.0.1/brightfield-v0.0.1-aarch64-apple-darwin.dmg"
MID_FILE="$TMP/assets/v0.0.1/brightfield-v0.0.1-middle-apple-darwin.dmg"
INTEL_FILE="$TMP/assets/v0.0.1/brightfield-v0.0.1-x86_64-apple-darwin.dmg"
printf 'fixture asset, arm leg\n' >"$ARM_FILE"
printf 'fixture asset, middle leg, distinct bytes for third pair\n' >"$MID_FILE"
printf 'fixture asset, intel leg, a different size on purpose\n' >"$INTEL_FILE"
cp "$ARM_FILE" "$TMP/assets/v0.0.2/brightfield-v0.0.2-aarch64-apple-darwin.dmg"
cp "$INTEL_FILE" "$TMP/assets/v0.0.3/brightfield-v0.0.3-x86_64-apple-darwin.dmg"

digest_of() {
	local out
	if command -v shasum >/dev/null 2>&1; then
		out="$(shasum -a 256 "$1")" || return 1
	else
		out="$(sha256sum "$1")" || return 1
	fi
	printf '%s' "${out%% *}"
}

hash_fixture() {
	local sha
	sha="$(digest_of "$1")" || {
		echo "selftest: could not hash the fixture asset $1" >&2
		return 1
	}
	printf '%s' "$sha"
}

ARM_SHA="$(hash_fixture "$ARM_FILE")" || exit 2
MID_SHA="$(hash_fixture "$MID_FILE")" || exit 2
INTEL_SHA="$(hash_fixture "$INTEL_FILE")" || exit 2

# A digest of the right shape that belongs to no file here: the last hex digit
# rotated. These are the wrong-digest fixtures, derived rather than written so
# one can never accidentally become the right one.
rotate_last() {
	local sha="$1" last rotated
	last="${sha: -1}"
	case "$last" in
	0) rotated=1 ;;
	*) rotated=0 ;;
	esac
	printf '%s' "${sha:0:63}$rotated"
}

WRONG_ARM_SHA="$(rotate_last "$ARM_SHA")"
WRONG_MID_SHA="$(rotate_last "$MID_SHA")"
WRONG_INTEL_SHA="$(rotate_last "$INTEL_SHA")"

cat >"$TMP/serve.py" <<'PY'
"""Serve a directory on an ephemeral loopback port and print the port."""
import http.server
import os
import socketserver
import sys

os.chdir(sys.argv[1])


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


socketserver.TCPServer.allow_reuse_address = True
with socketserver.TCPServer(("127.0.0.1", 0), Quiet) as httpd:
    print(httpd.server_address[1], flush=True)
    httpd.serve_forever()
PY

python3 "$TMP/serve.py" "$TMP/assets" >"$TMP/port" 2>"$TMP/server.err" &
SERVER_PID=$!

PORT=""
waited=0
while [[ $waited -lt 100 ]]; do
	PORT="$(tr -d '[:space:]' <"$TMP/port")"
	[[ -n "$PORT" ]] && break
	sleep 0.1
	waited=$((waited + 1))
done

if [[ -z "$PORT" ]]; then
	echo "selftest: the fixture server never reported a port" >&2
	cat "$TMP/server.err" >&2
	exit 2
fi

BASE="http://127.0.0.1:$PORT"
ARM_URL="$BASE/v0.0.1/brightfield-v0.0.1-aarch64-apple-darwin.dmg"
MID_URL="$BASE/v0.0.1/brightfield-v0.0.1-middle-apple-darwin.dmg"
INTEL_URL="$BASE/v0.0.1/brightfield-v0.0.1-x86_64-apple-darwin.dmg"
MISSING_INTEL_URL="$BASE/v0.0.2/brightfield-v0.0.2-x86_64-apple-darwin.dmg"
MISSING_ARM_URL="$BASE/v0.0.3/brightfield-v0.0.3-aarch64-apple-darwin.dmg"

# Prove the server is really answering before any assertion depends on it:
# otherwise every "goes red" case below would pass for the wrong reason.
if ! curl -sSfL -o /dev/null "$ARM_URL"; then
	echo "selftest: the fixture server did not serve the arm asset" >&2
	cat "$TMP/server.err" >&2
	exit 2
fi

# ---------------------------------------------------------------------------
# Cask fixtures.
# ---------------------------------------------------------------------------
cask() { # cask <path> <version> <arm-sha> <intel-sha> [url-template]
	# The default sits in a variable because a `}` inside ${5:-...} would end
	# the expansion at the first `#{...}` the template contains.
	local default="$BASE/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
	local tmpl="${5:-$default}"
	cat >"$1" <<RB
cask "brightfield" do
  arch arm: "aarch64", intel: "x86_64"

  version "$2"
  sha256 arm:   "$3",
         intel: "$4"

  url "$tmpl"
  name "Brightfield Studio"
  homepage "https://example.invalid/"

  livecheck do
    url "https://example.invalid/releases.atom"
    strategy :page_match
    regex(%r{/releases/tag/v?(\d+(?:\.\d+)+)["<]}i)
  end

  depends_on :macos

  app "Brightfield Studio.app"
end
RB
}

# Three-architecture cask fixture so first-and-last-only is told apart from
# checking every pair.
cask3() { # cask3 <path> <version> <arm-sha> <mid-sha> <intel-sha> [url-template]
	local default="$BASE/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
	local tmpl="${6:-$default}"
	cat >"$1" <<RB
cask "brightfield" do
  arch arm: "aarch64", mid: "middle", intel: "x86_64"

  version "$2"
  sha256 arm:   "$3",
         mid:   "$4",
         intel: "$5"

  url "$tmpl"
  name "Brightfield Studio"
  homepage "https://example.invalid/"

  livecheck do
    url "https://example.invalid/releases.atom"
    strategy :page_match
    regex(%r{/releases/tag/v?(\d+(?:\.\d+)+)["<]}i)
  end

  depends_on :macos

  app "Brightfield Studio.app"
end
RB
}

# run <expected-exit> <description> -- <args...>  ; leaves output in $OUT
OUT=""
run() {
	local want="$1" desc="$2"
	shift 3 # want, desc, and the literal --
	OUT="$("$CHECK" "$@" 2>&1)"
	rc=$?
	if [[ $rc -ne $want ]]; then
		bad "$desc: expected exit $want, got $rc"
		printf '%s\n' "$OUT" | sed 's/^/          /'
		return 1
	fi
	ok "$desc (exit $rc)"
	return 0
}

says() { # says <description> <needle>
	if printf '%s' "$OUT" | grep -Fq -- "$2"; then
		ok "$1"
	else
		bad "$1 - output did not contain: $2"
		printf '%s\n' "$OUT" | sed 's/^/          /'
	fi
}

echo "the real pairs pass, and say what they fetched:"
# The real two-architecture fixtures come from the real generator, so a change
# to how it writes the stanzas this check reads turns these red instead of
# leaving a hand-written copy green.
real_cask() { # real_cask <path> <tag> <arm-sha> <intel-sha>
	"$HERE/write-brightfield-cask.sh" "$2" "$BASE/$2" "$3" "$4" >"$1" || {
		echo "selftest: the generator refused to write $1" >&2
		exit 2
	}
}
real_cask "$TMP/good.rb" v0.0.1 "$ARM_SHA" "$INTEL_SHA"
if run 0 "both architectures fetch and match" -- --min-pairs 2 "$TMP/good.rb"; then
	says "the output names the arm url" "$ARM_URL"
	says "the output names the intel url" "$INTEL_URL"
	says "the output names the arm digest" "$ARM_SHA"
	says "the output names the intel digest" "$INTEL_SHA"
	says "the summary states two of two" "2 of 2 pair(s) fetched and matched"
	if printf '%s' "$OUT" | grep -Fq "releases.atom"; then
		bad "the livecheck url was fetched as if it were the download"
	else
		ok "the livecheck url is not the download"
	fi
fi

cask3 "$TMP/good-3.rb" 0.0.1 "$ARM_SHA" "$MID_SHA" "$INTEL_SHA"
if run 0 "all three architectures fetch and match" -- --min-pairs 3 "$TMP/good-3.rb"; then
	says "the three-pair output names the arm url" "$ARM_URL"
	says "the three-pair output names the middle url" "$MID_URL"
	says "the three-pair output names the intel url" "$INTEL_URL"
	says "the three-pair output names the arm digest" "$ARM_SHA"
	says "the three-pair output names the middle digest" "$MID_SHA"
	says "the three-pair output names the intel digest" "$INTEL_SHA"
	says "the summary states three of three" "3 of 3 pair(s) fetched and matched"
fi

echo
echo "a wrong checksum goes red on every pair, not just the ends:"
real_cask "$TMP/wrong-intel.rb" v0.0.1 "$ARM_SHA" "$WRONG_INTEL_SHA"
if run 1 "the intel checksum disagrees with the asset" -- --min-pairs 2 "$TMP/wrong-intel.rb"; then
	says "the message names the url" "$INTEL_URL"
	says "the message names the declared digest" "$WRONG_INTEL_SHA"
	says "the message names the actual digest" "$INTEL_SHA"
fi

real_cask "$TMP/wrong-arm.rb" v0.0.1 "$WRONG_ARM_SHA" "$INTEL_SHA"
if run 1 "the arm checksum disagrees with the asset" -- --min-pairs 2 "$TMP/wrong-arm.rb"; then
	says "the message names the arm url" "$ARM_URL"
	says "the message names the declared digest" "$WRONG_ARM_SHA"
	says "the message names the actual digest" "$ARM_SHA"
fi

# Three-pair wrong-checksum cases: pair 1 (first), pair 2 (middle) and pair 3
# (last). Pair 2 is strictly interior, so a check that reads only the first and
# last pair passes every two-pair case and fails here.
cask3 "$TMP/wrong-3-first.rb" 0.0.1 "$WRONG_ARM_SHA" "$MID_SHA" "$INTEL_SHA"
if run 1 "pair 1 of 3 disagrees" -- --min-pairs 3 "$TMP/wrong-3-first.rb"; then
	says "the message names the first url" "$ARM_URL"
	says "the message names the declared digest" "$WRONG_ARM_SHA"
	says "the message names the actual digest" "$ARM_SHA"
fi

cask3 "$TMP/wrong-3-middle.rb" 0.0.1 "$ARM_SHA" "$WRONG_MID_SHA" "$INTEL_SHA"
if run 1 "pair 2 of 3 (middle) disagrees" -- --min-pairs 3 "$TMP/wrong-3-middle.rb"; then
	says "the message names the middle url" "$MID_URL"
	says "the message names the declared digest" "$WRONG_MID_SHA"
	says "the message names the actual digest" "$MID_SHA"
fi

cask3 "$TMP/wrong-3-last.rb" 0.0.1 "$ARM_SHA" "$MID_SHA" "$WRONG_INTEL_SHA"
if run 1 "pair 3 of 3 disagrees" -- --min-pairs 3 "$TMP/wrong-3-last.rb"; then
	says "the message names the last url" "$INTEL_URL"
	says "the message names the declared digest" "$WRONG_INTEL_SHA"
	says "the message names the actual digest" "$INTEL_SHA"
fi

echo
echo "a url nobody can download goes red, and the status is in the message:"
real_cask "$TMP/missing-intel.rb" v0.0.2 "$ARM_SHA" "$INTEL_SHA"
if run 1 "the intel image was never published" -- --min-pairs 2 "$TMP/missing-intel.rb"; then
	says "the message names the url" "$MISSING_INTEL_URL"
	says "the message names the status" "HTTP 404"
fi

real_cask "$TMP/missing-arm.rb" v0.0.3 "$ARM_SHA" "$INTEL_SHA"
if run 1 "the arm image was never published" -- --min-pairs 2 "$TMP/missing-arm.rb"; then
	says "the message names the url" "$MISSING_ARM_URL"
	says "the message names the status" "HTTP 404"
fi

echo
echo "a checksum that is not a sha256 goes red:"
cask "$TMP/notasha.rb" 0.0.1 "$ARM_SHA" "deadbeef"
run 1 "a truncated checksum is refused" -- --min-pairs 2 "$TMP/notasha.rb"

echo
echo "a url that lost #{arch} is refused, not checked twice:"
cask "$TMP/noarch.rb" 0.0.1 "$ARM_SHA" "$INTEL_SHA" \
	"$BASE/v#{version}/brightfield-v#{version}-aarch64-apple-darwin.dmg"
if run 2 "both architectures expand to the arm image" -- --min-pairs 2 "$TMP/noarch.rb"; then
	says "the message says the url is the same" "expand to the same url"
fi
run 2 "the same refusal with no --min-pairs" -- "$TMP/noarch.rb"

echo
echo "nothing to check is a hard failure, never a pass:"
cat >"$TMP/empty.rb" <<'RB'
cask "brightfield" do
  version "0.0.1"
  url "https://example.invalid/brightfield.dmg"
end
RB
run 2 "a cask with no architectures and no checksums" -- "$TMP/empty.rb"

cat >"$TMP/noversion.rb" <<RB
cask "brightfield" do
  arch arm: "aarch64", intel: "x86_64"
  sha256 arm: "$ARM_SHA", intel: "$INTEL_SHA"
  url "$BASE/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
end
RB
run 2 "a cask with no version to expand" -- --min-pairs 2 "$TMP/noversion.rb"

cat >"$TMP/nourl.rb" <<RB
cask "brightfield" do
  arch arm: "aarch64", intel: "x86_64"
  version "0.0.1"
  sha256 arm: "$ARM_SHA", intel: "$INTEL_SHA"
  livecheck do
    url "https://example.invalid/releases.atom"
  end
end
RB
run 2 "a cask whose only url is the livecheck one" -- --min-pairs 2 "$TMP/nourl.rb"

cat >"$TMP/nointelsha.rb" <<RB
cask "brightfield" do
  arch arm: "aarch64", intel: "x86_64"
  version "0.0.1"
  sha256 arm: "$ARM_SHA"
  url "$BASE/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
end
RB
run 2 "an architecture named with no checksum" -- --min-pairs 2 "$TMP/nointelsha.rb"

cat >"$TMP/nointelarch.rb" <<RB
cask "brightfield" do
  arch arm: "aarch64"
  version "0.0.1"
  sha256 arm: "$ARM_SHA", intel: "$INTEL_SHA"
  url "$BASE/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
end
RB
run 2 "a checksum named with no architecture" -- --min-pairs 2 "$TMP/nointelarch.rb"

cat >"$TMP/duparch.rb" <<RB
cask "brightfield" do
  arch arm: "aarch64", arm: "x86_64"
  version "0.0.1"
  sha256 arm: "$ARM_SHA"
  url "$BASE/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
end
RB
run 2 "a duplicate architecture key" -- "$TMP/duparch.rb"

cat >"$TMP/onepair.rb" <<RB
cask "brightfield" do
  arch arm: "aarch64"
  version "0.0.1"
  sha256 arm: "$ARM_SHA"
  url "$BASE/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
end
RB
run 2 "one architecture where two were required" -- --min-pairs 2 "$TMP/onepair.rb"
if run 0 "the same one architecture, when one is all that was required" -- "$TMP/onepair.rb"; then
	says "the summary states one of one" "1 of 1 pair(s) fetched and matched"
fi
run 2 "two architectures where three were required" -- --min-pairs 3 "$TMP/good.rb"

run 2 "a cask path that does not exist" -- "$TMP/definitely-not-here.rb"

if [[ $failures -ne 0 ]]; then
	echo
	echo "check-cask-asset self-test: $failures assertion(s) FAILED" >&2
	exit 1
fi

if [[ $MUTATION_MODE -eq 0 ]]; then
	echo
	echo "check-cask-asset self-test: ok"
	exit 0
fi

# Control run is done; stop its fixture server before spawning child runs.
if [[ -n "$SERVER_PID" ]]; then
	kill "$SERVER_PID" 2>/dev/null
	wait "$SERVER_PID" 2>/dev/null
	SERVER_PID=""
fi

# ---------------------------------------------------------------------------
# Mutation suite: prove the self-test still detects broken copies of the check,
# and directly assert the reconciliation guard against loops that skip pairs.
#
# Runs only on the top-level invocation (CHECK_CASK_ASSET unset), after the
# unmutated control above has already passed. A mutation that matches nothing
# or produces invalid bash is a hard failure so an unapplied edit can never
# masquerade as a caught mutant.
# ---------------------------------------------------------------------------
caught=0
proved=0
caught_ok() {
	printf '  caught  %s\n' "$1"
	caught=$((caught + 1))
}
missed() {
	printf '  MISSED  %s\n' "$1"
	failures=$((failures + 1))
}
proved_ok() {
	printf '  ok      %s\n' "$1"
	proved=$((proved + 1))
}
proved_bad() {
	printf '  FAIL    %s\n' "$1"
	failures=$((failures + 1))
}

# mutate <dest> <python-regex> <replacement> [<regex> <replacement> ...]
mutate() {
	local dest="$1"
	shift
	python3 - "$CHECK" "$dest" "$@" <<'PY' || exit 2
import re
import sys

src, dst = sys.argv[1:3]
edits = sys.argv[3:]
if not edits or len(edits) % 2:
    sys.stderr.write("selftest mutations: mutate takes pattern/replacement pairs\n")
    sys.exit(1)
with open(src, encoding="utf-8") as fh:
    text = fh.read()
for pattern, replacement in zip(edits[::2], edits[1::2]):
    text, n = re.subn(pattern, replacement, text, flags=re.M)
    if n == 0:
        sys.stderr.write("selftest mutations: pattern matched nothing: %s\n" % pattern)
        sys.exit(1)
with open(dst, "w", encoding="utf-8") as fh:
    fh.write(text)
PY
	chmod +x "$dest"
	if ! bash -n "$dest" 2>"$TMP/syntax.err"; then
		echo "selftest mutations: the mutant $dest is not valid bash" >&2
		sed 's/^/    /' "$TMP/syntax.err" >&2
		exit 2
	fi
}

SELF="$HERE/$(basename "${BASH_SOURCE[0]}")"
run_mutant() { # run_mutant <name> <mutant-path> <log-path>
	local name="$1" mutant="$2" log="$3" rc
	CHECK_CASK_ASSET="$mutant" "$SELF" >"$log" 2>&1
	rc=$?
	if [[ $rc -eq 0 ]]; then
		missed "$name"
		sed 's/^/          /' "$log"
	elif [[ $rc -eq 1 ]]; then
		caught_ok "$name"
	else
		printf '  ERROR   %s (child self-test could not run, exit %d)\n' "$name" "$rc"
		sed 's/^/          /' "$log"
		failures=$((failures + 1))
	fi
}

RECONCILIATION='^if \[\[ \$\(\(matched \+ failures\)\) -ne \$pairs \]\]; then$'

echo
echo "each deliberately broken copy must be caught by the self-test:"

mutate "$TMP/m-always-exit-0.sh" '^([ \t]*)exit [12]$' '\1exit 0'
run_mutant "always-exit-0" "$TMP/m-always-exit-0.sh" "$TMP/m1.log"

mutate "$TMP/m-digest-gone.sh" '^\tif \[\[ "\$got" != "\$want" \]\]; then$' '\tif false; then'
run_mutant "digest-comparison-gone" "$TMP/m-digest-gone.sh" "$TMP/m2.log"

mutate "$TMP/m-first-pair-only.sh" '^while \[\[ \$i -lt \$pairs \]\]; do$' 'while [[ $i -lt 1 ]]; do'
run_mutant "first-pair-only" "$TMP/m-first-pair-only.sh" "$TMP/m3.log"

mutate "$TMP/m-status-ignored.sh" '^\tif \[\[ "\$code" != "200" \]\]; then$' '\tif false; then'
run_mutant "http-status-ignored" "$TMP/m-status-ignored.sh" "$TMP/m4.log"

mutate "$TMP/m-min-pairs-gone.sh" '^if \[\[ \$pairs -lt \$MIN_PAIRS \]\]; then$' 'if false; then'
run_mutant "min-pairs-guard-gone" "$TMP/m-min-pairs-gone.sh" "$TMP/m5.log"

mutate "$TMP/m-same-url-gone.sh" '^\t\tif \[\[ "\$\{URLS\[\$a\]\}" == "\$\{URLS\[\$b\]\}" \]\]; then$' '\t\tif false; then'
run_mutant "same-url-guard-gone" "$TMP/m-same-url-gone.sh" "$TMP/m6.log"

mutate "$TMP/m-last-pair-only.sh" '^(\t\t\t)(ARCHS|URLS|SHAS|LINES)\+=\(' '\1\2=('
run_mutant "last-pair-only" "$TMP/m-last-pair-only.sh" "$TMP/m7.log"

# Skips strictly interior pairs (1 < i < pairs). Passes every two-pair fixture;
# only the three-pair fixture tells it apart from correct.
mutate "$TMP/m-first-and-last-only.sh" \
	'^(\ti=\$\(\(i \+ 1\)\))$' '\1\n\t[[ $i -gt 1 && $i -lt $pairs ]] && continue'
run_mutant "first-and-last-only" "$TMP/m-first-and-last-only.sh" "$TMP/m8.log"

# Same mutant with the reconciliation guard removed too, proving the three-pair
# fixture catches it on its own rather than relying solely on the guard.
mutate "$TMP/m-first-and-last-no-reconcile.sh" \
	'^(\ti=\$\(\(i \+ 1\)\))$' '\1\n\t[[ $i -gt 1 && $i -lt $pairs ]] && continue' \
	"$RECONCILIATION" 'if false; then'
run_mutant "first-and-last-only (reconciliation disabled)" \
	"$TMP/m-first-and-last-no-reconcile.sh" "$TMP/m9.log"

# ---------------------------------------------------------------------------
# The reconciliation guard, asserted directly because no valid cask reaches it
# while the fetch loop is intact. Proved differentially against copies of the
# loop that skip every pair without fetching anything (zero network).
# ---------------------------------------------------------------------------
echo
echo "the reconciliation guard, asserted directly against loops that skip:"

cat >"$TMP/three-pairs-offline.rb" <<'RB'
cask "brightfield" do
  arch arm: "aarch64", mid: "middle", intel: "x86_64"

  version "0.0.0"
  sha256 arm:   "1111111111111111111111111111111111111111111111111111111111111111",
         mid:   "2222222222222222222222222222222222222222222222222222222222222222",
         intel: "3333333333333333333333333333333333333333333333333333333333333333"

  url "https://example.invalid/v#{version}/brightfield-v#{version}-#{arch}-apple-darwin.dmg"
end
RB

SKIP_PATTERN='^(\ti=\$\(\(i \+ 1\)\))$'
SKIP_REPLACEMENT='\1\n\tcontinue'

assert_reconcile() { # assert_reconcile <check> <min-pairs> <want-exit> <needle> <desc>
	local mutant="$1" min="$2" want="$3" needle="$4" desc="$5" out rc
	out="$("$mutant" --min-pairs "$min" "$TMP/three-pairs-offline.rb" 2>&1)"
	rc=$?
	if [[ $rc -ne $want ]]; then
		proved_bad "$desc - expected exit $want, got $rc"
		printf '%s\n' "$out" | sed 's/^/          /'
		return 1
	fi
	if ! printf '%s\n' "$out" | grep -Fq -- "$needle"; then
		proved_bad "$desc - exit $rc was right, but output lacked: $needle"
		printf '%s\n' "$out" | sed 's/^/          /'
		return 1
	fi
	proved_ok "$desc (exit $rc)"
}

# Pin that the offline fixture genuinely parses as three pairs under the real
# check, using --min-pairs 4 so the fetch loop is never entered.
assert_reconcile "$CHECK" 4 2 \
	"carries 3 url/sha256 pair(s), expected at least 4" \
	"the offline fixture parses as three pairs under the check as written"

mutate "$TMP/m-fetches-nothing.sh" "$SKIP_PATTERN" "$SKIP_REPLACEMENT"
assert_reconcile "$TMP/m-fetches-nothing.sh" 3 2 \
	"the loop did not reach every pair in the cask" \
	"a loop that fetches nothing is refused, and the reconciliation says why"

mutate "$TMP/m-reconciliation-gone.sh" \
	"$SKIP_PATTERN" "$SKIP_REPLACEMENT" \
	"$RECONCILIATION" 'if false; then'
assert_reconcile "$TMP/m-reconciliation-gone.sh" 3 0 \
	"0 of 3 pair(s) fetched and matched" \
	"without the reconciliation the same loop reports clean having fetched nothing"

mutate "$TMP/m-matched-counts-attempts.sh" \
	"$SKIP_PATTERN" "$SKIP_REPLACEMENT" \
	'\n\tmatched=\$\(\(matched \+ 1\)\)\n' '\n' \
	'^while \[\[ \$i -lt \$pairs \]\]; do$' 'while [[ $i -lt $pairs ]]; do\n\tmatched=$((matched + 1))'
assert_reconcile "$TMP/m-matched-counts-attempts.sh" 3 0 \
	"3 of 3 pair(s) fetched and matched" \
	"counting matched on entry closes the arithmetic and restores 'three of three'"

echo
if [[ $failures -ne 0 ]]; then
	echo "check-cask-asset self-test: $failures failure(s)" >&2
	exit 1
fi
echo "check-cask-asset self-test: ok ($caught mutant(s) caught, $proved reconciliation assertion(s) held)"
