#!/usr/bin/env bash
# Prove that the disk images a Homebrew cask publishes actually exist and hash
# to the checksums written beside them.
#
# The release workflow generates Casks/brightfield.rb wholesale and pushes it
# to the tap. Without this check, the checksums in that file come from the
# `.sha256` sidecars downloaded next to the assets, and nothing ever fetches
# the assets themselves — so a URL that resolved to nothing, or a checksum
# written beside the wrong URL, produces a green release and fails later on a
# stranger's machine at `brew install`. The Intel image is the one that matters
# most: it is a cross-compile no runner in this repository can execute, so no
# other step in the release touches it after packaging.
#
# What this proves and what it does not:
#
#   PROVES  the URL the cask resolves to for each architecture is a
#           downloadable asset, and that asset hashes to the sha256 the cask
#           declares for that architecture.
#   DOES NOT PROVE  that the app inside the image runs. That needs a host of
#           the target architecture; see the comment above the `update-homebrew`
#           job in .github/workflows/release.yml for where this repository
#           stands on the Intel side of that.
#
# A cask writes one url with `#{version}` and `#{arch}` in it, and one sha256
# per architecture, so there is no url/checksum adjacency to read as there was
# in a formula. This script does what `brew` does instead: it reads `version`,
# the `arch arm: "...", intel: "..."` names, the `sha256 arm: "...", intel:
# "..."` digests and the top-level `url`, expands the url once per
# architecture, and pairs each expansion with that architecture's digest. That
# addresses the exact string a `brew install` would resolve — reconstructing
# the URL from the tag instead would re-derive the same mistake the generator
# made and agree with it. The url inside `livecheck do ... end` is the release
# feed, not a download, and is skipped.
#
# Usage:
#
#   scripts/check-cask-asset.sh [--min-pairs N] <path/to/cask.rb>
#
# --min-pairs N (default 1) is the refusal-to-pass-on-zero guard: a cask that
# lost an architecture would otherwise check the one that remains and report
# clean. The release workflow passes 2, one per darwin target. A url that lost
# `#{arch}` is refused for the same reason: it expands to the same asset for
# both architectures, so it would fetch the arm image twice and call the Intel
# one checked.
#
# Exit codes:
#   0  every url/sha256 pair in the file fetched and matched
#   1  an asset did not resolve, or its digest disagreed with the cask
#   2  the check could not run: bad usage, an unreadable or unparseable cask,
#      fewer pairs than --min-pairs, two architectures that expand to the same
#      url, no sha256 tool on PATH, or a fetch loop whose matched and failed
#      counts do not sum to the parsed pair count. ALWAYS a hard failure: a
#      check that cannot run must never look like one that passed.
#
# Its own regression and mutation test is scripts/check-cask-asset-selftest.sh,
# which runs on every pull request via .github/workflows/public-hygiene.yml.
# This script needs published release assets, so it can only run on a tag; the
# self-test is what keeps it honest in between.
set -uo pipefail

usage() {
	cat >&2 <<'USAGE'
usage: check-cask-asset.sh [--min-pairs N] <path/to/cask.rb>

Fetches each architecture's url in the cask and compares its sha256 to the
checksum the cask declares for it. Exit 0 clean, 1 a missing or mismatched
asset, 2 the check could not run.
USAGE
}

MIN_PAIRS=1

while [[ $# -gt 0 ]]; do
	case "$1" in
	--min-pairs)
		if [[ $# -lt 2 ]]; then
			echo "check-cask-asset: --min-pairs needs a value" >&2
			exit 2
		fi
		MIN_PAIRS="$2"
		shift 2
		;;
	--min-pairs=*)
		MIN_PAIRS="${1#*=}"
		shift
		;;
	-h | --help)
		usage
		exit 2
		;;
	--)
		shift
		break
		;;
	-*)
		echo "check-cask-asset: unknown option: $1" >&2
		usage
		exit 2
		;;
	*)
		break
		;;
	esac
done

if [[ ! "$MIN_PAIRS" =~ ^[0-9]+$ ]] || [[ "$MIN_PAIRS" -lt 1 ]]; then
	echo "check-cask-asset: --min-pairs must be a positive integer, got '$MIN_PAIRS'" >&2
	exit 2
fi

if [[ $# -ne 1 ]]; then
	usage
	exit 2
fi

CASK="$1"

if [[ ! -f "$CASK" ]]; then
	echo "check-cask-asset: no such cask: $CASK" >&2
	exit 2
fi

command -v curl >/dev/null 2>&1 || {
	echo "check-cask-asset: curl is not on PATH" >&2
	exit 2
}

# shasum on macOS, sha256sum on most Linux images; both are present on the
# GitHub-hosted runners this runs on. Neither is assumed.
digest_of() {
	local file="$1" out
	if command -v shasum >/dev/null 2>&1; then
		out="$(shasum -a 256 "$file")" || return 1
	elif command -v sha256sum >/dev/null 2>&1; then
		out="$(sha256sum "$file")" || return 1
	else
		return 2
	fi
	# The tool's own exit code is read above; the field split cannot mask it.
	printf '%s' "${out%% *}"
}

if ! command -v shasum >/dev/null 2>&1 && ! command -v sha256sum >/dev/null 2>&1; then
	echo "check-cask-asset: neither shasum nor sha256sum is on PATH" >&2
	exit 2
fi

# ---------------------------------------------------------------------------
# Parse the cask.
#
# Both `arch` and `sha256` stanzas can span multiple lines, so a line that
# opens one stays inside it until a line stops ending in a comma. Architecture
# keys are read generically rather than hardcoding `arm` and `intel`, so the
# parser preserves file order for any number of architectures. A `url` seen
# inside `livecheck do` is not the download and is skipped; the first one
# outside it is.
# ---------------------------------------------------------------------------
VERSION=""
URL_TEMPLATE=""
URL_LINE=0

declare -a ARCH_KEYS=()
declare -a ARCH_NAMES=()
declare -a SHA_KEYS=()
declare -a SHA_VALS=()
declare -a SHA_LINES=()

# Extract every `key: "value"` pair from a stanza fragment, in file order.
# Uses indexed arrays only so the script runs on macOS's bash 3.2.
parse_kv_pairs() {
	local kind="$1" at="$2" rest="$3" key val idx
	local kv_re='([A-Za-z_][A-Za-z0-9_]*):[[:space:]]*"([^"]*)"(.*)'
	while [[ "$rest" =~ $kv_re ]]; do
		key="${BASH_REMATCH[1]}"
		val="${BASH_REMATCH[2]}"
		rest="${BASH_REMATCH[3]}"
		if [[ "$kind" == "arch" ]]; then
			idx=0
			while [[ $idx -lt ${#ARCH_KEYS[@]} ]]; do
				if [[ "${ARCH_KEYS[$idx]}" == "$key" ]]; then
					echo "check-cask-asset: $CASK:$at: duplicate arch key '$key'" >&2
					exit 2
				fi
				idx=$((idx + 1))
			done
			if [[ -z "$val" ]]; then
				echo "check-cask-asset: $CASK:$at: the $key architecture name is empty" >&2
				exit 2
			fi
			ARCH_KEYS+=("$key")
			ARCH_NAMES+=("$val")
		else
			idx=0
			while [[ $idx -lt ${#SHA_KEYS[@]} ]]; do
				if [[ "${SHA_KEYS[$idx]}" == "$key" ]]; then
					echo "check-cask-asset: $CASK:$at: duplicate sha256 key '$key'" >&2
					exit 2
				fi
				idx=$((idx + 1))
			done
			if [[ -z "$val" ]]; then
				echo "check-cask-asset: $CASK:$at: the $key sha256 is empty" >&2
				exit 2
			fi
			SHA_KEYS+=("$key")
			SHA_VALS+=("$val")
			SHA_LINES+=("$at")
		fi
	done
}

in_livecheck=0
in_arch=0
in_sha=0
lineno=0

while IFS= read -r line || [[ -n "$line" ]]; do
	lineno=$((lineno + 1))

	if [[ $in_livecheck -eq 1 ]]; then
		[[ "$line" =~ ^[[:space:]]*end[[:space:]]*$ ]] && in_livecheck=0
		continue
	fi

	if [[ "$line" =~ ^[[:space:]]*# ]]; then
		continue
	fi

	if [[ "$line" =~ ^[[:space:]]*livecheck[[:space:]]+do ]]; then
		in_livecheck=1
		continue
	fi

	if [[ $in_arch -eq 1 ]]; then
		if [[ "$line" =~ ^[[:space:]]*[A-Za-z_][A-Za-z0-9_]*:[[:space:]]*\" ]]; then
			parse_kv_pairs arch "$lineno" "$line"
			[[ "$line" =~ ,[[:space:]]*$ ]] || in_arch=0
			continue
		fi
		in_arch=0
	fi

	if [[ $in_sha -eq 1 ]]; then
		if [[ "$line" =~ ^[[:space:]]*[A-Za-z_][A-Za-z0-9_]*:[[:space:]]*\" ]]; then
			parse_kv_pairs sha "$lineno" "$line"
			[[ "$line" =~ ,[[:space:]]*$ ]] || in_sha=0
			continue
		fi
		in_sha=0
	fi

	if [[ "$line" =~ ^[[:space:]]*arch[[:space:]]+(.*) ]]; then
		in_arch=1
		parse_kv_pairs arch "$lineno" "${BASH_REMATCH[1]}"
		[[ "$line" =~ ,[[:space:]]*$ ]] || in_arch=0
	elif [[ "$line" =~ ^[[:space:]]*version[[:space:]]+\"([^\"]*)\" ]]; then
		VERSION="${BASH_REMATCH[1]}"
	elif [[ "$line" =~ ^[[:space:]]*url[[:space:]]+\"([^\"]*)\" ]]; then
		if [[ -n "$URL_TEMPLATE" ]]; then
			echo "check-cask-asset: $CASK:$lineno: a second top-level url; expected one" >&2
			exit 2
		fi
		URL_TEMPLATE="${BASH_REMATCH[1]}"
		URL_LINE=$lineno
	elif [[ "$line" =~ ^[[:space:]]*sha256[[:space:]]+(.*) ]]; then
		in_sha=1
		parse_kv_pairs sha "$lineno" "${BASH_REMATCH[1]}"
		[[ "$line" =~ ,[[:space:]]*$ ]] || in_sha=0
	fi
done <"$CASK"

if [[ -z "$VERSION" || -z "$URL_TEMPLATE" ]]; then
	echo "check-cask-asset: $CASK: no top-level version and url to expand" >&2
	exit 2
fi

expand() { # expand <arch-name>
	local u="${URL_TEMPLATE//'#{version}'/$VERSION}"
	printf '%s' "${u//'#{arch}'/$1}"
}

# One pair per architecture that has a name, a digest and a url to expand.
# An architecture with a digest and no name, or a name and no digest, is a
# cask that is not what it says it is; it is refused rather than skipped.
declare -a ARCHS=()
declare -a URLS=()
declare -a SHAS=()
declare -a LINES=()

k=0
while [[ $k -lt ${#ARCH_KEYS[@]} ]]; do
	key="${ARCH_KEYS[$k]}"
	name="${ARCH_NAMES[$k]}"
	found=0
	s=0
	while [[ $s -lt ${#SHA_KEYS[@]} ]]; do
		if [[ "${SHA_KEYS[$s]}" == "$key" ]]; then
			ARCHS+=("$key")
			URLS+=("$(expand "$name")")
			SHAS+=("${SHA_VALS[$s]}")
			LINES+=("${SHA_LINES[$s]}")
			found=1
			break
		fi
		s=$((s + 1))
	done
	if [[ $found -eq 0 ]]; then
		echo "check-cask-asset: $CASK: the $key architecture name and its sha256 must come together" >&2
		exit 2
	fi
	k=$((k + 1))
done

s=0
while [[ $s -lt ${#SHA_KEYS[@]} ]]; do
	key="${SHA_KEYS[$s]}"
	found=0
	k=0
	while [[ $k -lt ${#ARCH_KEYS[@]} ]]; do
		if [[ "${ARCH_KEYS[$k]}" == "$key" ]]; then
			found=1
			break
		fi
		k=$((k + 1))
	done
	if [[ $found -eq 0 ]]; then
		echo "check-cask-asset: $CASK: the $key architecture name and its sha256 must come together" >&2
		exit 2
	fi
	s=$((s + 1))
done

pairs=${#URLS[@]}

if [[ $pairs -lt $MIN_PAIRS ]]; then
	echo "check-cask-asset: $CASK carries $pairs url/sha256 pair(s), expected at least $MIN_PAIRS" >&2
	echo "    a cask that lost an architecture must not report clean on the one that remains" >&2
	exit 2
fi

# Two architectures that expand to one url are one asset checked twice. Compare
# every pair rather than assume there are only two.
a=0
while [[ $a -lt $pairs ]]; do
	b=$((a + 1))
	while [[ $b -lt $pairs ]]; do
		if [[ "${URLS[$a]}" == "${URLS[$b]}" ]]; then
			echo "check-cask-asset: $CASK:$URL_LINE: the ${ARCHS[$a]} and ${ARCHS[$b]} architectures expand to the same url" >&2
			echo "    ${URLS[$a]}" >&2
			echo "    the url template has lost #{arch}; one image would be checked and called both" >&2
			exit 2
		fi
		b=$((b + 1))
	done
	a=$((a + 1))
done

TMP="$(mktemp -d)" || exit 2
trap 'rm -rf "$TMP"' EXIT

failures=0
# Counted on the success path only, and reconciled against `pairs` before this
# script is allowed to report clean. Without it the closing line would read
# "$pairs of $pairs", which is true by construction and therefore says nothing:
# a loop that examined one pair of three would still print three of three.
matched=0

echo "check-cask-asset: $CASK — $pairs url/sha256 pair(s)"

i=0
while [[ $i -lt $pairs ]]; do
	url="${URLS[$i]}"
	want="${SHAS[$i]}"
	arch="${ARCHS[$i]}"
	at="${LINES[$i]}"
	i=$((i + 1))

	if [[ ! "$want" =~ ^[0-9a-f]{64}$ ]]; then
		echo "FAIL  $CASK:$at: the $arch sha256 is not 64 lowercase hex digits" >&2
		echo "        url:      $url" >&2
		echo "        declared: $want" >&2
		failures=$((failures + 1))
		continue
	fi

	asset="$TMP/asset.$i"
	# No -f. Without it curl reports the status line instead of exiting 22 on
	# every 4xx alike, so a red run names 404 (the asset is not there) apart
	# from 403 (it is there and unreadable). --retry does not retry a 404.
	code="$(curl -sSL --retry 3 --retry-delay 2 --max-time 600 \
		-o "$asset" -w '%{http_code}' "$url" 2>"$TMP/curl.err")"
	rc=$?

	if [[ $rc -ne 0 ]]; then
		echo "FAIL  the cask's $arch url could not be fetched (curl exit $rc)" >&2
		echo "        url: $url" >&2
		sed 's/^/        /' "$TMP/curl.err" >&2
		failures=$((failures + 1))
		continue
	fi

	if [[ "$code" != "200" ]]; then
		echo "FAIL  the cask's $arch url does not resolve to an asset (HTTP $code)" >&2
		echo "        url: $url" >&2
		echo "        the checksum beside it was published against a file nobody can download" >&2
		failures=$((failures + 1))
		continue
	fi

	got="$(digest_of "$asset")"
	drc=$?
	if [[ $drc -ne 0 ]] || [[ ! "$got" =~ ^[0-9a-f]{64}$ ]]; then
		echo "check-cask-asset: could not hash the asset downloaded from $url" >&2
		exit 2
	fi

	bytes="$(wc -c <"$asset" | tr -d '[:space:]')"

	if [[ "$got" != "$want" ]]; then
		echo "FAIL  the asset does not match the checksum published beside it" >&2
		echo "        url:      $url" >&2
		echo "        declared: $want  ($CASK:$at, $arch)" >&2
		echo "        actual:   $got  ($bytes bytes fetched)" >&2
		failures=$((failures + 1))
		continue
	fi

	matched=$((matched + 1))
	echo "  ok  $url"
	echo "      $got  ($bytes bytes)"
done

# Every pair the parser found must have been either matched or counted as a
# failure. If the arithmetic does not close, the loop skipped something and
# this check cannot report clean or a complete failure tally.
#
# No cask can reach this while the loop above is intact: each of the four
# `continue`s increments `failures` first, the one path that increments neither
# counter is a hard `exit 2`, and the fall-through increments `matched`. The
# mutation section of scripts/check-cask-asset-selftest.sh proves this guard
# directly against copies of the loop that skip pairs.
if [[ $((matched + failures)) -ne $pairs ]]; then
	echo "check-cask-asset: matched $matched of $pairs pair(s) and reported $failures failure(s)" >&2
	echo "    the loop did not reach every pair in the cask; this check cannot report clean" >&2
	exit 2
fi

if [[ $failures -ne 0 ]]; then
	echo "check-cask-asset: $failures of $pairs pair(s) failed — do not publish this cask" >&2
	exit 1
fi

echo "check-cask-asset: $matched of $pairs pair(s) fetched and matched"
exit 0
