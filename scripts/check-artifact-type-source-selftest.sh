#!/usr/bin/env bash
# Prove scripts/check-artifact-type-source.sh reddens on the artifact that
# actually shipped.
#
# THE FAILURE THIS IS ABOUT IS ONE LEVEL UP FROM A BAD BUNDLE. A card recorded
# the FineType extension and its model as shipping in the artifact, and three
# independent reviewers agreed, each having assembled a real bundle by hand and
# watched the checks read it. Every one of those readings was of a fixture. The
# path a release takes was what nobody exercised, and along that path
# `stage_finetype` returned at its first line and every artifact was packaged
# with nothing in it.
#
# So the fixtures here are ARTIFACTS, not bundles: a tarball built the way
# scripts/package.sh builds one, and on macOS a disk image built the way it
# builds one. What is asserted is what the check says about the unpacked
# artifact — including the case that matters most, which is the bundle being
# absent, and the case next to it, which is the bundle being present one
# directory away from where the executable looks.
#
# WHERE EACH CASE RUNS, AND WHAT IT NEEDS. A Rust toolchain, for the reason the
# block below sets out: the host triple has to come from somewhere other than
# the code under test, and `rustc -vV` is that somewhere. Both CI jobs that run
# this file install the pinned toolchain for it, and neither did before —
# public-hygiene.yml gave it a job of its own so the scan it sits beside could
# stay toolchain-free; that scan now installs the pin too, to build
# `cargo xtask ci`, and the job stays a check of its own. test.yml's job
# installs the same pin. It is no longer a
# file that runs on a runner without one, and the sentences that said otherwise
# went with the change rather than after it.
#
# The disk image cases need `hdiutil` as well and therefore macOS; test.yml runs
# this file on macos-15 for exactly that reason, so no case here is left
# unexercised in CI. On Linux the image cases are reported as not applicable
# rather than counted as passes.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
CHECK="$HERE/check-artifact-type-source.sh"
SELF="$HERE/$(basename "${BASH_SOURCE[0]}")"

TAG="$("$HERE/finetype-pin.sh")"

# The fixtures are built for THIS machine, so the run leg is exercised on every
# runner rather than only on the architecture a hard-coded triple happened to
# name. The check decides whether to run the binary by comparing its target
# argument against the host, so a fixture for another triple would silently
# turn the most important case in this file into a no-op.
#
# THE EXPECTATION COMES FROM rustc, NOT FROM THE CHECK. Asking the code under
# test what the host is makes every case below agree with whatever it says: a
# review pass changed one arm of its uname table and this whole file stayed
# green, including the structural pin, while a real release would have printed
# `== not run` for the artefact people download. So the triple is read here
# from `rustc -vV` — the same line scripts/package.sh reads — and the check is
# required to agree with it before anything else runs.
command -v rustc >/dev/null 2>&1 || {
	echo "selftest: rustc is required — it is the independent source this file checks" >&2
	echo "  scripts/check-artifact-type-source.sh's host answer against" >&2
	exit 1
}
TARGET="$(rustc -vV | sed -n 's/^host: //p')"
[ -n "$TARGET" ] || {
	echo "selftest: rustc -vV printed no 'host:' line" >&2
	exit 1
}
PLATFORM="$("$HERE/duckdb-platform.sh" "$TARGET")"

# A target this machine is definitely not, for the cross-compile case.
if [ "$TARGET" = "aarch64-apple-darwin" ]; then
	FOREIGN="x86_64-apple-darwin"
else
	FOREIGN="aarch64-apple-darwin"
fi
FOREIGN_PLATFORM="$("$HERE/duckdb-platform.sh" "$FOREIGN")"

failures=0
# BEFORE THE FIRST CASE. The litter section at the foot of this file compares
# against this, and taking the reading later would mean comparing the checkout
# against itself after the strays had already landed.
TRACKED_AT_START=""
if git -C "$ROOT" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
	TRACKED_AT_START="$(git -C "$ROOT" status --porcelain)"
	[ -n "$TRACKED_AT_START" ] || TRACKED_AT_START="<clean>"
fi
TMP="$(mktemp -d)" || exit 1
trap 'rm -rf "$TMP"' EXIT
# A PATH, and the SHARED one. Every expect_pass and expect_fail redirects into
# it and every structural pin greps it. The fixture names further down hold
# paths too, but each is read where it is set; this one is read by the whole
# file, so a case that binds it to something else moves where everything after
# that case writes.
out="$TMP/out"

# A bundle of the shape scripts/check-bundled-extension.sh accepts, with the
# staged manifest scripts/package.sh writes over it — because the check reads
# that manifest, and an artifact whose bundle changed after packaging is one of
# the things it is supposed to catch.
make_bundle() { # make_bundle DIR [PLATFORM] [VERSION]
	local dir="$1" platform="${2:-$PLATFORM}" version="${3:-${TAG#v}}"
	rm -rf "$dir"
	# BOTH encoder directories, and they are not interchangeable. model2vec/ is
	# opened unconditionally by FineType's loader and is named nowhere in the
	# model's config; value_model2vec/ is the optional second encoder the config
	# does name. A fixture carrying only the second is one that assembles and
	# does not load.
	mkdir -p "$dir/model/model2vec" "$dir/model/value_model2vec"
	"$HERE/fixture-extension.py" "$dir/finetype.duckdb_extension" "$platform" v1.2.0 "$version" C_STRUCT
	printf 'weights' >"$dir/model/model.safetensors"
	printf '{"value_embed_model": "value_model2vec"}' >"$dir/model/config.json"
	printf '{}' >"$dir/model/label_map.json"
	printf 'weights' >"$dir/model/model2vec/model.safetensors"
	printf '{}' >"$dir/model/model2vec/tokenizer.json"
	printf 'weights' >"$dir/model/value_model2vec/model.safetensors"
	printf '{}' >"$dir/model/value_model2vec/tokenizer.json"
	printf '[]' >"$dir/taxonomy-schemas.json"
	(cd "$dir" && find . -type f ! -name bundle-manifest.sha256 | sed 's|^\./||' | LC_ALL=C sort |
		xargs shasum -a 256 >bundle-manifest.sha256)
}

# A stand-in for the packaged binary, answering --check-type-source with a
# chosen exit code. The real one loads a DuckDB extension and a 17 MB model;
# what this file is about is what the check does with each answer.
make_exe() { # make_exe PATH EXITCODE
	cat >"$1" <<SH
#!/bin/sh
[ "\$1" = "--check-type-source" ] || { echo "unexpected argument: \$1" >&2; exit 64; }
echo "STUB-RAN-THE-BINARY: --check-type-source, exit ${2}"
exit ${2}
SH
	chmod +x "$1"
}

# make_tarball NAME [--no-bundle|--bundle-at REL] [--exit N] [--platform P] [--version V] [--no-exe]
# Builds dist-shaped output at $TMP/<NAME>.tar.gz and echoes the path.
make_tarball() {
	local name="$1"
	shift
	local bundle_at="finetype" exitcode=0 platform="$PLATFORM" version="${TAG#v}" with_exe=1
	while [ "$#" -gt 0 ]; do
		case "$1" in
		--no-bundle) bundle_at=""; shift ;;
		--bundle-at) bundle_at="$2"; shift 2 ;;
		--exit) exitcode="$2"; shift 2 ;;
		--platform) platform="$2"; shift 2 ;;
		--version) version="$2"; shift 2 ;;
		--no-exe) with_exe=0; shift ;;
		*) echo "make_tarball: unknown $1" >&2; return 1 ;;
		esac
	done
	local stage="$TMP/stage-$name/brightfield-v9.9.9-$TARGET"
	rm -rf "$TMP/stage-$name"
	mkdir -p "$stage"
	[ "$with_exe" -eq 1 ] && make_exe "$stage/brightfield" "$exitcode"
	if [ -n "$bundle_at" ]; then
		mkdir -p "$(dirname "$stage/$bundle_at")"
		make_bundle "$stage/$bundle_at" "$platform" "$version"
	fi
	tar -czf "$TMP/$name.tar.gz" -C "$TMP/stage-$name" "brightfield-v9.9.9-$TARGET"
	printf '%s\n' "$TMP/$name.tar.gz"
}

expect_pass() {
	local name="$1"
	shift
	if "$CHECK" "$@" >"$out" 2>&1; then
		echo "  ok   ${name}"
	else
		echo "  FAIL ${name}: expected a pass, got a refusal"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	fi
}

expect_fail() {
	local name="$1" needle="$2"
	shift 2
	if "$CHECK" "$@" >"$out" 2>&1; then
		echo "  FAIL ${name}: expected a refusal, got a pass"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if ! grep -qF -- "$needle" "$out"; then
		echo "  FAIL ${name}: refused without saying ${needle}"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	echo "  ok   ${name}"
}

echo "== the host the check will decide by"
# Before any fixture. If this disagrees, every "the binary was run" case below
# is measuring the wrong machine and the "cross-compiled" case is measuring
# nothing — and the check would be skipping the run on a real release.
if reported="$("$CHECK" --print-host-target 2>&1)" && [ "$reported" = "$TARGET" ]; then
	echo "  ok   the check and rustc agree the host is ${TARGET}"
else
	echo "  FAIL the check reports host '${reported}' and rustc says '${TARGET}'"
	failures=$((failures + 1))
fi

# The disagreement refusal, forced. On a healthy machine the two sources agree,
# so deleting the comparison between them changes nothing observable and stays
# green — the guard against a future typo would itself be unpinned. A stub
# rustc reporting another triple is the only way to reach it.
#
# THE CAPTURED MESSAGE IS `answer`, NOT `out`. These three cases hold what the
# check printed; `out` above holds where the cases below write. They were
# written with the one name, and from the first case after this block the
# redirect target was a filename made of the check's last error message,
# resolved against the working directory. Nothing went red: the run reported
# every case ok, exited 0, and dropped a file named after a rustc error into
# whichever directory it had been started in. The case at the foot of this file
# is what now catches that, and this is the name that stops it happening.
HOSTSTUB="$TMP/hoststub"
mkdir -p "$HOSTSTUB"
printf '#!/bin/sh\necho "host: some-other-unknown-triple"\n' >"$HOSTSTUB/rustc"
chmod +x "$HOSTSTUB/rustc"
if answer="$(PATH="$HOSTSTUB:$PATH" "$CHECK" --print-host-target 2>&1)"; then
	echo "  FAIL the two host sources disagreed and it answered '${answer}' anyway"
	failures=$((failures + 1))
elif printf '%s' "$answer" | grep -q "own two answers disagree"; then
	echo "  ok   two sources disagreeing is a refusal, not a coin toss"
else
	echo "  FAIL it refused without naming the disagreement: ${answer}"
	failures=$((failures + 1))
fi

printf '#!/bin/sh\necho "release: 1.95.0"\n' >"$HOSTSTUB/rustc"
if answer="$(PATH="$HOSTSTUB:$PATH" "$CHECK" --print-host-target 2>&1)"; then
	echo "  FAIL rustc printed no host line and it answered '${answer}' anyway"
	failures=$((failures + 1))
else
	echo "  ok   a rustc with no host line is a refusal"
fi

# No rustc at all. The run leg would otherwise have one source and nothing to
# catch it being wrong, which is the state this whole block exists to end.
if answer="$(PATH="/usr/bin:/bin" "$CHECK" --print-host-target 2>&1)"; then
	echo "  FAIL with no rustc on PATH it still answered '${answer}'"
	failures=$((failures + 1))
elif printf '%s' "$answer" | grep -q "rustc is not on PATH"; then
	echo "  ok   no rustc is a refusal rather than a single-source answer"
else
	echo "  FAIL it refused for some other reason: ${answer}"
	failures=$((failures + 1))
fi

echo "== a tarball that carries a working type source"
good="$(make_tarball good)"
expect_pass "the bundle is read off the unpacked artifact and the binary loads it" \
	"$good" "$TARGET"

# THE STRUCTURAL PIN OF THIS WHOLE FILE. Nothing above asked for the binary to
# be run; the check decided to, because the artifact's target is this machine's.
# If it ever stops deciding that, every "the binary reports X" case below turns
# into a silent no-op that still reports ok — which is exactly what happened
# when the run was a caller-supplied flag and a review pass mutated it away.
if grep -q 'STUB-RAN-THE-BINARY' "$out"; then
	echo "  ok   the packaged binary was executed without anything asking for it"
else
	echo "  FAIL the binary was never run, so every run case below proves nothing:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
fi

echo "== a tarball that carries none"
# THE CASE THAT SHIPPED. Everything else in this file is a variation on it.
none="$(make_tarball none --no-bundle)"
expect_fail "no type source in the artifact at all" "carries no type source at finetype" \
	"$none" "$TARGET"
expect_fail "and running the binary does not make it pass either" \
	"carries no type source at finetype" "$none" "$TARGET"

echo "== a tarball whose bundle is not where the binary looks"
# `semantic::bundle_beside` consults <exe dir>/finetype and
# <exe dir>/../Resources/finetype and nothing else. A bundle one directory
# across is an artifact carrying a classifier it will never open, and a check
# that searched the artifact for the directory by name would call it present.
across="$(make_tarball across --bundle-at "resources/finetype")"
expect_fail "the bundle staged one directory across" "carries no type source at finetype" \
	"$across" "$TARGET"

nested="$(make_tarball nested --bundle-at "examples/finetype")"
expect_fail "the bundle staged under examples/" "carries no type source at finetype" \
	"$nested" "$TARGET"

echo "== a tarball whose bundle would not load"
# The wrong platform is DERIVED from the host, not written down. It was
# `linux_amd64`, which is another platform on a Mac and is the host's own on
# the ubuntu runner this file also runs on — so the case passed locally and
# passed in CI for opposite reasons, proving the mismatch on one and nothing on
# the other.
crossbuilt="$(make_tarball crossbuilt --platform "$FOREIGN_PLATFORM")"
expect_fail "an extension for another platform, inside the packaged artifact" \
	"built for '${FOREIGN_PLATFORM}'" "$crossbuilt" "$TARGET"

stale="$(make_tarball stale --version 0.0.1)"
expect_fail "a bundle from a release the pin does not name" \
	"packaging/finetype-pin.env declares" "$stale" "$TARGET"

# The manifest scripts/package.sh wrote over the staged copy, contradicted.
# What this catches is an artifact whose bundle changed after packaging — a
# partial unpack, a stale file — which no other check here can see.
tampered="$(make_tarball tampered)"
rm -rf "$TMP/untar" && mkdir -p "$TMP/untar"
tar -xzf "$tampered" -C "$TMP/untar"
printf 'different bytes entirely' >"$TMP/untar/brightfield-v9.9.9-$TARGET/finetype/model/label_map.json"
tar -czf "$tampered" -C "$TMP/untar" "brightfield-v9.9.9-$TARGET"
expect_fail "a bundle that changed after packaging" "does not match its own manifest" \
	"$tampered" "$TARGET"

echo "== an artifact the binary cannot be run out of"
noexe="$(make_tarball noexe --no-exe)"
expect_fail "no executable in the tarball" "carries no executable" "$noexe" "$TARGET"

echo "== what the packaged binary itself reports"
# Exit 2 is the binary saying it found no bundle. With a bundle visibly in the
# artifact that is a staging-path defect, and it gets its own message because
# it is the one failure a person would otherwise chase in the wrong file.
saysnone="$(make_tarball saysnone --exit 2)"
expect_fail "the binary reports no bundle while the artifact carries one" \
	"staged somewhere the executable does not look" "$saysnone" "$TARGET"

broken="$(make_tarball broken --exit 1)"
expect_fail "the bundled type source does not come up" "did not come up (exit 1)" \
	"$broken" "$TARGET"

echo "== an artifact for a machine that cannot execute it"
# The release matrix cross-compiles x86_64 on an arm64 runner. The check must
# read the bundle and DECLINE to run the binary, saying which two triples
# disagree — and a stub that would fail if run must not fail the case, which is
# what proves the decline is real rather than the run quietly passing.
foreign="$(make_tarball foreign --platform "$FOREIGN_PLATFORM" --exit 1)"
expect_pass "a cross-compiled artifact is read and not executed" "$foreign" "$FOREIGN"
if grep -q 'STUB-RAN-THE-BINARY' "$out"; then
	echo "  FAIL the binary was executed for a target this machine is not:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
elif grep -q "this machine is ${TARGET}" "$out"; then
	echo "  ok   it declines to run and names both triples"
else
	echo "  FAIL it neither ran nor said why it did not:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
fi

echo "== the record of which artefacts were load-verified"
# READ, NOT ASSERTED. Which targets a release load-verifies and which it only
# reads is a fact a person meets in the run summary, and the way that fact goes
# wrong is not that somebody deletes it — it is that it keeps being emitted
# while the branch it describes stops being the branch that ran. release.yml
# used to emit it from `matrix.native` while the check decided from `rustc -vV`;
# nothing compared the two. So these cases point $GITHUB_STEP_SUMMARY at a file
# and read the bytes that land in it, on both branches, in both directions.
#
# Both directions matter and the second is the sharp one. "the summary says NOT
# LOADED for the cross-compiled artefact" is satisfied by a check that writes
# that line unconditionally; what makes the line worth reading is that the
# native artefact's record does NOT carry it.
SUMMARY="$TMP/step-summary.md"

record_run() { # record_run ARTIFACT TARGET — leaves the log in $out, the record in $SUMMARY
	: >"$SUMMARY"
	GITHUB_STEP_SUMMARY="$SUMMARY" "$CHECK" "$1" "$2" >"$out" 2>&1
}

expect_record() { # expect_record NAME PRESENT ABSENT
	local name="$1" present="$2" absent="$3"
	if ! grep -qF -- "$present" "$SUMMARY"; then
		echo "  FAIL ${name}: the run summary does not say ${present}"
		sed 's/^/       /' "$SUMMARY"
		failures=$((failures + 1))
		return
	fi
	if grep -qF -- "$absent" "$SUMMARY"; then
		echo "  FAIL ${name}: the run summary also says ${absent}, which is the other branch"
		sed 's/^/       /' "$SUMMARY"
		failures=$((failures + 1))
		return
	fi
	echo "  ok   ${name}"
}

recorded="$(make_tarball recorded)"
record_run "$recorded" "$TARGET"
expect_record "the loaded artefact is recorded as loaded, and not as unloaded" \
	"type source LOADED by the packaged binary: \`recorded.tar.gz\` (${TARGET})" \
	"READ BUT NOT LOADED"

# The same fixture the cross-compile case above uses: a stub that would FAIL if
# it ran. So a record saying the binary was never run is a record of what
# happened rather than a line printed beside a run that did.
record_run "$foreign" "$FOREIGN"
expect_record "the cross-compiled artefact is recorded as read and not loaded" \
	"type source READ BUT NOT LOADED: \`foreign.tar.gz\` (packaged for ${FOREIGN}, this runner is ${TARGET})" \
	"LOADED by the packaged binary"

# The warning is the other half: a run summary is a page somebody opens, and an
# annotation is what appears against the run without opening anything.
if grep -qF '::warning title=Type source read but not loaded::foreign.tar.gz is packaged for '"${FOREIGN}"' and this machine is '"${TARGET}" "$out"; then
	echo "  ok   the unloaded artefact also raises a workflow annotation naming both triples"
else
	echo "  FAIL no ::warning naming the artefact and both triples:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
fi

# Outside Actions there is no summary file to write to, and the check must not
# invent one. The litter case at the foot of this file is what would catch a
# stray; this is what catches the check failing rather than skipping.
if ( unset GITHUB_STEP_SUMMARY; "$CHECK" "$recorded" "$TARGET" >"$out" 2>&1 ); then
	echo "  ok   with no \$GITHUB_STEP_SUMMARY the check still passes and writes no record"
else
	echo "  FAIL the check needs \$GITHUB_STEP_SUMMARY to be set:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
fi

echo "== a run that stops halfway does not report a pass"
# THE ONE FAILURE `$?` CANNOT SEE. A `fail` and a `set -e` abort both reach the
# check's EXIT trap with a non-zero status, and the trap hands it back. An
# unbound variable expanded inside a function does not: bash enters the trap
# with `$?` of 0, measured on this machine, so `return "$rc"` reports a pass for
# a script that died before it checked anything — and for this file a pass is a
# release publishing an artefact nothing opened. The COMPLETED sentinel is what
# tells "finished" from "stopped", and this is what shows it firing.
#
# INJECTED INTO A COPY, never into the tracked file. Nothing outside the script
# can force an unbound expansion inside it, and a self-test that edits a file
# another job may be reading is one interrupted process away from leaving the
# mutation on disk. The copy takes the two siblings the check reads before the
# trap is installed; the pin is handed to it by path.
ABORT="$TMP/abort"
mkdir -p "$ABORT"
cp "$HERE/duckdb-platform.sh" "$HERE/finetype-pin.sh" "$ABORT/"
awk '{ print }
	/^trap cleanup EXIT$/ { print ": \"$THIS_VARIABLE_IS_DELIBERATELY_UNSET\"" }' \
	"$CHECK" >"$ABORT/check-artifact-type-source.sh"
chmod +x "$ABORT/check-artifact-type-source.sh"
if [ "$(grep -c 'THIS_VARIABLE_IS_DELIBERATELY_UNSET' "$ABORT/check-artifact-type-source.sh")" -ne 1 ]; then
	echo "  FAIL the abort could not be injected — the \`trap cleanup EXIT\` line has moved,"
	echo "       so this case is testing an unmodified copy and would pass either way"
	failures=$((failures + 1))
elif BRIGHTFIELD_FINETYPE_PIN="$ROOT/packaging/finetype-pin.env" \
	"$ABORT/check-artifact-type-source.sh" "$good" "$TARGET" >"$out" 2>&1; then
	echo "  FAIL a run that died before checking anything exited 0:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
elif ! grep -q 'unbound variable' "$out"; then
	echo "  FAIL it exited non-zero for some other reason than the abort:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
else
	echo "  ok   a run that died mid-way exits non-zero rather than reporting a pass"
fi

echo "== an artifact of a shape this check does not know"
printf 'not an artifact' >"$TMP/thing.zip"
expect_fail "a .zip" "not an artifact this script knows" "$TMP/thing.zip" "$TARGET"
expect_fail "a path that is not there" "no such artifact" "$TMP/absent.tar.gz" "$TARGET"
expect_fail "a target with no DuckDB platform name" "no DuckDB platform name known" \
	"$good" "x86_64-pc-windows-msvc"

echo "== an hdiutil call that stalls is stopped, with everything under it"
# A stalled `hdiutil create` once held the nightly for almost five hours, and
# SIGTERM did not end every helper under it. The stand-in below has the same
# shape: hdiutil waits on a helper, the helper ends on SIGTERM, and the
# helper's own child ignores it, so that child is an orphan by the time it has
# to be killed.
STALL="$TMP/stall"
mkdir -p "$STALL"
cat >"$STALL/hdiutil" <<SH
#!/usr/bin/env bash
case "\$1" in
info) echo "a line from hdiutil info"; exit 3 ;;
detach) exit 0 ;;
esac
echo "\$1" >>"$STALL/calls"
echo \$\$ >>"$STALL/pids"
bash -c 'echo \$\$ >>"$STALL/pids"
	bash -c "trap \"\" TERM; echo \\\$\\\$ >>\"$STALL/pids\"; while :; do sleep 1; done" &
	wait' &
wait
SH
chmod +x "$STALL/hdiutil"

said="$(PATH="$STALL:$PATH" "$HERE/hdiutil-limited.sh" info 2>&1)"
status=$?
if [ "$status" -eq 3 ] && [ "$said" = "a line from hdiutil info" ]; then
	echo "  ok   a call that ends in time keeps its own output and exit status"
else
	echo "  FAIL a call that ended in time came back as exit ${status}: ${said}"
	failures=$((failures + 1))
fi

# A create refused with "Resource busy" is tried again, up to four times in
# all. Every other failure, and every other verb, is reported after one try.
# This stand-in fails its first BUSY_TIMES calls with BUSY_MESSAGE.
BUSY="$TMP/busy"
mkdir -p "$BUSY"
cat >"$BUSY/hdiutil" <<SH
#!/usr/bin/env bash
echo "\$1" >>"$BUSY/calls"
if [ "\$(wc -l <"$BUSY/calls")" -le "\$BUSY_TIMES" ]; then
	echo "\$BUSY_MESSAGE" >&2
	exit 1
fi
echo "created on call \$(wc -l <"$BUSY/calls" | tr -d ' ')"
SH
chmod +x "$BUSY/hdiutil"

expect_calls() { # expect_calls WHAT VERB BUSY_TIMES MESSAGE WANT_STATUS WANT_CALLS
	local got calls
	rm -f "$BUSY/calls"
	PATH="$BUSY:$PATH" BUSY_TIMES="$3" BUSY_MESSAGE="$4" BRIGHTFIELD_HDIUTIL_RETRY_SECONDS=0 \
		"$HERE/hdiutil-limited.sh" "$2" "$TMP/busy.dmg" >"$out" 2>&1
	got=$?
	calls="$(wc -l <"$BUSY/calls" | tr -d ' ')"
	if [ "$got" -ne "$5" ] || [ "$calls" -ne "$6" ] || ! grep -qF "$4" "$out"; then
		echo "  FAIL ${1}: exit ${got} after ${calls} calls, not exit ${5} after ${6} with hdiutil's message:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	else
		echo "  ok   ${1}"
	fi
}
busy_message="hdiutil: create failed - Resource busy"
expect_calls "a create that is busy twice is made on the third try" create 2 "$busy_message" 0 3
expect_calls "a create that stays busy fails after four tries" create 99 "$busy_message" 1 4
expect_calls "a create that fails for another reason is tried once" \
	create 99 "hdiutil: create failed - No space left on device" 1 1
expect_calls "a busy detach is left to its caller to retry" \
	detach 99 "hdiutil: couldn't unmount - Resource busy" 1 1

# all_stopped — the stand-in started its three processes and none is left.
all_stopped() {
	local pid left=0
	if [ "$(wc -l <"$STALL/pids")" -ne 3 ]; then
		echo "  FAIL the stand-in did not start its three processes, so nothing was tested"
		return 1
	fi
	while read -r pid; do
		if kill -0 "$pid" 2>/dev/null; then
			echo "  FAIL process ${pid} outlived the stall"
			kill -KILL "$pid" 2>/dev/null
			left=1
		fi
	done <"$STALL/pids"
	return "$left"
}

PATH="$STALL:$PATH" BRIGHTFIELD_HDIUTIL_LIMIT_SECONDS=2 \
	"$HERE/hdiutil-limited.sh" create "$TMP/stalled.dmg" >"$out" 2>&1
status=$?
if [ "$status" -ne 124 ] || ! grep -qF "STALLED: \`hdiutil create $TMP/stalled.dmg\`" "$out"; then
	echo "  FAIL a stalled call exited ${status}, not 124 with a message naming it:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
elif [ "$(cat "$STALL/calls")" != "create" ]; then
	echo "  FAIL a stalled create was tried more than once"
	failures=$((failures + 1))
elif ! all_stopped; then
	failures=$((failures + 1))
else
	echo "  ok   a stalled call exits 124, names itself and leaves no process behind"
fi

# The check itself, over an image whose attach stalls: refused after one
# attempt, since the retry is for an attach that fails.
if [ "$(uname -s)" = "Darwin" ]; then
	rm -f "$STALL/pids" "$STALL/calls"
	printf 'not read: the attach stalls first' >"$TMP/stalled.dmg"
	if PATH="$STALL:$PATH" BRIGHTFIELD_HDIUTIL_LIMIT_SECONDS=2 \
		"$CHECK" "$TMP/stalled.dmg" "$TARGET" >"$out" 2>&1; then
		echo "  FAIL the check passed an image it could not attach"
		failures=$((failures + 1))
	elif ! grep -qF 'STALLED: `hdiutil attach' "$out" || [ "$(cat "$STALL/calls")" != "attach" ]; then
		echo "  FAIL the check did not stop at one stalled attach and say so:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	elif ! all_stopped; then
		failures=$((failures + 1))
	else
		echo "  ok   the check refuses an image whose attach stalls, after one attempt"
	fi
fi

echo "== the disk image"
if [ "$(uname -s)" != "Darwin" ]; then
	echo "  --   not applicable on $(uname -s): hdiutil is macOS-only, and test.yml"
	echo "       runs this file on macos-15 so these cases are covered there"
else
	command -v hdiutil >/dev/null 2>&1 || {
		echo "selftest: hdiutil is missing on a Darwin host" >&2
		exit 1
	}
	# make_image NAME [--no-bundle]
	make_image() {
		local name="$1" nobundle="${2:-}"
		local stage="$TMP/image-$name"
		local app="$stage/Brightfield Studio.app"
		rm -rf "$stage"
		mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
		make_exe "$app/Contents/MacOS/brightfield" 0
		[ "$nobundle" = "--no-bundle" ] || make_bundle "$app/Contents/Resources/finetype"
		local kb
		kb=$(du -sk "$stage" | awk '{print $1}')
		rm -f "$TMP/$name.dmg"
		"$HERE/hdiutil-limited.sh" create -volname "Brightfield Studio" -srcfolder "$stage" \
			-size "$((kb + 65536))k" -format ULFO -ov "$TMP/$name.dmg" >/dev/null || {
			echo "selftest: could not make the disk image fixture '${name}'" >&2
			return 1
		}
		printf '%s\n' "$TMP/$name.dmg"
	}

	img_good="$(make_image good)" || exit 1
	expect_pass "the app bundle's Contents/Resources/finetype is read and loaded" \
		"$img_good" "$TARGET"
	if grep -q 'STUB-RAN-THE-BINARY' "$out"; then
		echo "  ok   the bundled binary was executed off the mounted image"
	else
		echo "  FAIL the image's binary was never run:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	fi

	img_none="$(make_image none --no-bundle)" || exit 1
	expect_fail "an image whose app carries no type source" \
		"carries no type source at Brightfield Studio.app/Contents/Resources/finetype" \
		"$img_none" "$TARGET"
fi

echo "== the run leaves nothing in the directory it was run from"
# WHY THIS IS A CASE AND NOT A COMMENT. `out` is a path and three cases above
# once bound that name to a captured message, so every redirect after them
# landed on a filename made of the check's last error. The suite reported every
# case ok and exited 0 while dropping that file into the working directory —
# a developer's checkout, and the hygiene runner's. Reading the file did not
# find it. Running it in an empty directory did, so that is what this does.
#
# It re-runs this whole file rather than a chosen part of it, because the next
# stray will not be written by the line the last one was. The inner run is the
# same script with BRIGHTFIELD_ARTIFACT_SELFTEST_INNER set, and the `if` on the
# next line is where that variable is read — it is the recursion guard and is
# put to no other use. The inner run's marker is REQUIRED in its log: an inner
# run that died before writing anything would otherwise leave an empty
# directory and read as a pass.
if [ -n "${BRIGHTFIELD_ARTIFACT_SELFTEST_INNER:-}" ]; then
	echo "  --   inner run: the outer run is what reads this directory"
else
	pen="$TMP/pen"
	rm -rf "$pen"
	mkdir -p "$pen"
	innerlog="$TMP/inner.log"
	# THE EMPTY DIRECTORY IS ONLY HALF OF IT, and the title of this section says
	# so: a stray written by ABSOLUTE path lands wherever the path names, and
	# the working directory is not it. The checkout is the place that matters —
	# a file dropped into the repository is committed by the next `git add`.
	#
	# The reading it is compared against was taken at the TOP of this file,
	# before the first case ran, and that is the whole point of taking it there:
	# a stray written by every invocation is already present by the time the
	# inner run starts, so a before/after pair taken around the inner run alone
	# sees no change and reports ok. Measured — that is exactly what an earlier
	# version of this case did.
	#
	# A comparison rather than a clean-tree assertion, because a developer's
	# checkout is dirty most of the time.
	if [ -n "$TRACKED_AT_START" ]; then
		tracked_now="$(git -C "$ROOT" status --porcelain)"
		# The same stand-in the reading at the top uses, so a clean tree on both
		# sides compares equal rather than empty-against-sentinel.
		[ -n "$tracked_now" ] || tracked_now="<clean>"
		if [ "$tracked_now" != "$TRACKED_AT_START" ]; then
			echo "  FAIL this run changed the checkout it was started from:"
			diff <(printf '%s\n' "$TRACKED_AT_START") <(printf '%s\n' "$tracked_now") |
				sed 's/^/       /'
			failures=$((failures + 1))
		else
			echo "  ok   a whole run leaves the checkout's tracked tree exactly as it found it"
		fi
	else
		echo "  --   not a git work tree: the checkout comparison needs one"
	fi
	(cd "$pen" && BRIGHTFIELD_ARTIFACT_SELFTEST_INNER=1 "$SELF") >"$innerlog" 2>&1
	innerstatus=$?
	strays="$(cd "$pen" && ls -A)"
	if [ -n "$strays" ]; then
		echo "  FAIL a run wrote into its working directory (inner run exit ${innerstatus}):"
		(cd "$pen" && ls -Ab) | sed 's/^/       /'
		failures=$((failures + 1))
	elif ! grep -qF 'inner run: the outer run is what reads this directory' "$innerlog"; then
		echo "  FAIL the inner run stopped before the end (exit ${innerstatus}), so an empty"
		echo "       directory is not evidence of anything. What it printed:"
		sed 's/^/       /' "$innerlog"
		failures=$((failures + 1))
	else
		echo "  ok   a whole run in an empty directory writes nothing into it"
	fi
	rm -rf "$pen"
fi

echo
if [ "$failures" -ne 0 ]; then
	echo "check-artifact-type-source-selftest: ${failures} case(s) did not behave as required." >&2
	exit 1
fi
echo "check-artifact-type-source-selftest: the check reads the packaged artifact and refuses an empty one."
