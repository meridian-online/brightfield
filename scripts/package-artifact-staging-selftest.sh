#!/usr/bin/env bash
# Prove a REAL scripts/package.sh run puts the type source inside every artifact
# it produces, at the path that artifact's own reader opens, the DuckDB CLI the
# Run control drives, at the path the shell's runner looks for it, and the
# third-party licence notices for both artifacts.
#
# WHAT WAS UNPINNED UNTIL THIS FILE. `stage_finetype` is called twice — once
# into the tarball's staging tree and once into `Contents/Resources` of the app
# bundle — and no check on a pull request could see either call. Deleting
# `stage_finetype "$APP/Contents/Resources/finetype"`, or reducing it to a
# `mkdir -p`, left every check in this repository green; the disk image then
# ships an application that reports storage types for every column, and the only
# thing that would have caught it is the read-back on a tag, which is also the
# moment it is least welcome to be wrong. Measured on the commit this file was
# written against, both mutations, both green.
#
# scripts/package-finetype-selftest.sh cannot reach it: every case there stops at
# or just after the bundle check, before the compiler, which is what lets it run
# on a runner with no Rust. That ordering is deliberate and worth keeping. This
# file is the other half — it runs packaging to completion, and pays for it.
#
# HOW IT AVOIDS A REAL BUILD. `cargo` is stubbed with a script that compiles a short
# C program to the path package.sh reads. That is a genuine Mach-O: `otool -L`
# lists libSystem for the linkage audit, `otool -l` carries the LC_BUILD_VERSION
# the bundle's LSMinimumSystemVersion is read out of, and `codesign` signs it.
# It answers `--check-type-source` with a marker and exit 0, so the read-back's
# run leg is genuinely reached and genuinely executes a binary out of the
# artifact rather than being skipped.
#
# WHAT THAT STUB DOES NOT ESTABLISH, said plainly rather than left implied: it
# says nothing about whether the real brightfield loads the real extension. That
# is what the read-back does on a tag with the real binary, and what
# scripts/check-artifact-type-source-selftest.sh drives with fixtures. What this
# file establishes is the STAGING — that the bundle is in the artifact, at the
# path the reader opens, in both artifacts, after a real packaging run.
#
# EACH MUTATION IS DRIVEN, NOT DESCRIBED. The three ways staging has been broken
# are applied to package.sh in a throwaway copy of the checkout and the read-back
# is required to refuse each, naming the path it looked in. A check that passes
# over correct packaging and is never shown failing over broken packaging is a
# check nobody has evidence about.
#
# macOS only, and it must be: the app bundle and the disk image are darwin paths
# in scripts/package.sh, and `hdiutil`, `codesign` and `plutil` are macOS tools.
# test.yml runs it on macos-15. On any other system it exits 0 having run
# nothing, and says so — the ubuntu hygiene runner must not read that as a pass.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# The DuckDB version fetch-duckdb-cli.sh pins, read from its own VERSION= line
# so a bump there cannot be missed here.
PINNED_DUCKDB="$(sed -n 's/^VERSION="\(.*\)"$/\1/p' "$HERE/fetch-duckdb-cli.sh")"
[ -n "$PINNED_DUCKDB" ] || { echo "no VERSION= line in fetch-duckdb-cli.sh" >&2; exit 1; }
ROOT="$(cd "$HERE/.." && pwd)"

if [ "$(uname -s)" != "Darwin" ]; then
	echo "package-artifact-staging-selftest: NOT APPLICABLE on $(uname -s)."
	echo "  scripts/package.sh builds the app bundle and the disk image only for"
	echo "  *-apple-darwin, and hdiutil/codesign/plutil are macOS tools. test.yml"
	echo "  runs this file on macos-15; nothing here ran."
	exit 0
fi

for tool in cc otool install_name_tool codesign plutil hdiutil shasum rustc cargo git python3 rsync; do
	command -v "$tool" >/dev/null 2>&1 || {
		echo "package-artifact-staging-selftest: ${tool} is missing on a Darwin host" >&2
		exit 1
	}
done

TARGET="$(rustc -vV | sed -n 's/^host: //p')"
[ -n "$TARGET" ] || {
	echo "package-artifact-staging-selftest: rustc -vV printed no 'host:' line" >&2
	exit 1
}
case "$TARGET" in
*-apple-darwin) ;;
*)
	echo "package-artifact-staging-selftest: the host is ${TARGET}, not a darwin target" >&2
	exit 1
	;;
esac
PLATFORM="$("$HERE/duckdb-platform.sh" "$TARGET")"
TAG="$("$HERE/finetype-pin.sh")"
CRATE_VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/brightfield-shell/Cargo.toml" | head -1)"
NAME="brightfield-v${CRATE_VERSION}-${TARGET}"

failures=0
TMP="$(mktemp -d)" || exit 1
trap 'rm -rf "$TMP"' EXIT
out="$TMP/out"

# ── the fixture bundle ──────────────────────────────────────────────────────
# The shape scripts/check-bundled-extension.sh accepts, for this platform and
# the pinned tag, so packaging gets past its own refusals and reaches staging.
BUNDLE="$TMP/bundle"
mkdir -p "$BUNDLE/model/model2vec" "$BUNDLE/model/value_model2vec"
# The extension's body is a real dylib, compiled here, with an install name
# that is an absolute build path the way finetype's CI leaves one: package.sh
# renames it to `@rpath/…` before writing the manifest, and refuses a file that
# is not a Mach-O dylib.
printf 'int fixture_extension(void) { return 0; }\n' >"$TMP/fixture-extension.c"
cc -dynamiclib -install_name /fixture/build/deps/libfixture.dylib \
	-o "$TMP/fixture-extension.dylib" "$TMP/fixture-extension.c" || {
	echo "selftest: could not compile the fixture extension's dylib" >&2
	exit 1
}
"$HERE/fixture-extension.py" "$BUNDLE/finetype.duckdb_extension" "$PLATFORM" v1.2.0 "${TAG#v}" C_STRUCT \
	"$TMP/fixture-extension.dylib"
printf 'weights' >"$BUNDLE/model/model.safetensors"
printf '{"value_embed_model": "value_model2vec"}' >"$BUNDLE/model/config.json"
printf '{}' >"$BUNDLE/model/label_map.json"
printf 'weights' >"$BUNDLE/model/model2vec/model.safetensors"
printf '{}' >"$BUNDLE/model/model2vec/tokenizer.json"
printf 'weights' >"$BUNDLE/model/value_model2vec/model.safetensors"
printf '{}' >"$BUNDLE/model/value_model2vec/tokenizer.json"
printf '[]' >"$BUNDLE/taxonomy-schemas.json"

# ── the fixture FineType source checkout ────────────────────────────────────
# A self-contained offline Cargo workspace matching the pinned FineType tag,
# with one vendored path dependency so notices.py rust exercises real cargo
# metadata --locked and licence extraction without touching the network.
FINETYPE_SRC="$TMP/finetype-src"
mkdir -p "$FINETYPE_SRC/crates/finetype-duckdb/src" "$FINETYPE_SRC/vendor/fixture-dep/src"
printf 'MIT License\n\nCopyright (c) 2026 Meridian\n' >"$FINETYPE_SRC/LICENSE"
cat >"$FINETYPE_SRC/Cargo.toml" <<TOML
[workspace]
resolver = "2"
members = ["crates/finetype-duckdb"]
exclude = ["vendor/fixture-dep"]

[workspace.package]
version = "${TAG#v}"
edition = "2021"
license = "MIT"
TOML
cat >"$FINETYPE_SRC/crates/finetype-duckdb/Cargo.toml" <<'TOML'
[package]
name = "finetype_duckdb"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
fixture-dep = { path = "../../vendor/fixture-dep" }
TOML
printf 'pub fn stub() {}\n' >"$FINETYPE_SRC/crates/finetype-duckdb/src/lib.rs"
cat >"$FINETYPE_SRC/vendor/fixture-dep/Cargo.toml" <<'TOML'
[package]
name = "fixture-dep"
version = "0.1.0"
edition = "2021"
license = "MIT"
TOML
printf 'MIT License\n\nCopyright (c) 2026 Fixture Author\n' >"$FINETYPE_SRC/vendor/fixture-dep/LICENSE"
printf 'pub fn dep() {}\n' >"$FINETYPE_SRC/vendor/fixture-dep/src/lib.rs"
(cd "$FINETYPE_SRC" && cargo generate-lockfile --offline >/dev/null 2>&1) || {
	echo "package-artifact-staging-selftest: could not generate Cargo.lock for fixture FineType workspace" >&2
	exit 1
}
git -C "$FINETYPE_SRC" init -q
git -C "$FINETYPE_SRC" -c user.name=selftest -c user.email=selftest@example.com -c commit.gpgsign=false \
	commit --allow-empty -qm selftest
git -C "$FINETYPE_SRC" tag "$TAG"

# ── the compiler stub ───────────────────────────────────────────────────────
# A real Mach-O, because three things downstream read one: the linkage audit
# (otool -L), the bundle's version floor (otool -l LC_BUILD_VERSION) and
# codesign. And it answers --check-type-source, so the read-back's run leg
# executes a binary out of the packaged artifact instead of being skipped.
# THE ENGINE: the real pinned DuckDB CLI, not a stand-in, because package.sh
# refuses any executable whose sha256 is not the pin. Fetched once per run
# (16.3 MB for arm64), or taken from BRIGHTFIELD_DUCKDB_CLI when the caller
# already has a directory scripts/fetch-duckdb-cli.sh wrote.
ENGINE="${BRIGHTFIELD_DUCKDB_CLI:-}"
if [ -z "$ENGINE" ]; then
	ENGINE="$TMP/engine"
	"$HERE/fetch-duckdb-cli.sh" "$TARGET" "$ENGINE" >/dev/null || {
		echo "package-artifact-staging-selftest: could not fetch the pinned DuckDB CLI" >&2
		exit 1
	}
fi
ENGINE_ARG="$ENGINE"

STUB="$TMP/stub"
mkdir -p "$STUB"
# Its --check-engine runs the engine staged beside it, from the two places
# `staged_engine_beside` looks, so the engine read-back's run leg executes the
# real pinned CLI out of the artifact. What the real binary adds — comparing
# that CLI with the DuckDB it links — is crates/brightfield-shell/src/run.rs's
# to test, and this stub cannot make that claim.
cat >"$TMP/stub-main.c" <<'C'
#include <libgen.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
  if (argc > 1 && strcmp(argv[1], "--check-type-source") == 0) {
    printf("STUB-RAN-THE-PACKAGED-BINARY\n");
    return 0;
  }
  if (argc > 1 && strcmp(argv[1], "--check-engine") == 0) {
    char self[4096], engine[4200];
    snprintf(self, sizeof self, "%s", argv[0]);
    const char *dir = dirname(self);
    const char *beside[] = {"engine/duckdb", "../Helpers/duckdb"};
    for (int i = 0; i < 2; i++) {
      snprintf(engine, sizeof engine, "%s/%s", dir, beside[i]);
      if (access(engine, X_OK) == 0) {
        printf("STUB-RAN-THE-PACKAGED-ENGINE\n");
        fflush(stdout);
        execl(engine, engine, "--version", (char *)0);
        return 1;
      }
    }
    return 2;
  }
  return 64;
}
C
# `metadata` runs for real, with the stub's own folder taken off PATH first.
# The cargo found here may be a wrapper (such as a build-slot shim) that looks
# up the real cargo on PATH when it runs; with the stub still first on PATH it
# would find this stub, exec it, and the two would exec each other forever.
REAL_CARGO="$(command -v cargo)"
cat >"$STUB/cargo" <<SH
#!/bin/sh
if [ "\$1" = "metadata" ]; then
  PATH="\$(printf '%s\\n' "\$PATH" | tr ':' '\\n' | grep -vxF "$STUB" | paste -sd: -)"
  export PATH
  exec "$REAL_CARGO" "\$@"
fi
[ "\$1" = "build" ] || { echo "stub cargo: unexpected \$*" >&2; exit 64; }
tdir="\${CARGO_TARGET_DIR:-target}"
mkdir -p "\$tdir/release"
exec cc -o "\$tdir/release/brightfield-shell" "$TMP/stub-main.c"
SH
chmod +x "$STUB/cargo"

# ── a throwaway copy of the checkout ────────────────────────────────────────
# Packaging writes into dist/ and target/ of whatever tree it is run from, and a
# self-test must not decide what is in a developer's target/. The copy is of the
# WORKING TREE, not of HEAD: the point of the mutation cases below is to change
# scripts/package.sh and see the difference, which a copy of the last commit
# would not show.
COPY="$TMP/checkout"
copy_checkout() {
	rm -rf "$COPY"
	mkdir -p "$COPY"
	rsync -a --exclude .git --exclude target --exclude dist "$ROOT/" "$COPY/"
	# notices.py pins vendored path dependencies (vendor/libduckdb-sys) to the
	# checkout's git HEAD commit, so give the throwaway copy a commit of its own.
	git -C "$COPY" init -q
	git -C "$COPY" -c user.name=selftest -c user.email=selftest@example.com -c commit.gpgsign=false \
		commit --allow-empty -qm selftest
}

SELFTEST_TARGET_DIR=""
run_packaging() { # run_packaging -> exit status, log in $out
	(
		cd "$COPY" || exit 1
		# Isolate from any outer CARGO_TARGET_DIR (such as the local PR gate's
		# shared lane target directory) so the stub cargo never writes into it.
		if [ -n "$SELFTEST_TARGET_DIR" ]; then
			export CARGO_TARGET_DIR="$SELFTEST_TARGET_DIR"
		else
			unset CARGO_TARGET_DIR
		fi
		PATH="$STUB:$PATH" BRIGHTFIELD_FINETYPE_BUNDLE="$BUNDLE" \
			BRIGHTFIELD_FINETYPE_SRC="$FINETYPE_SRC" \
			BRIGHTFIELD_DUCKDB_CLI="$ENGINE_ARG" \
			./scripts/package.sh "v${CRATE_VERSION}" "$TARGET"
	) >"$out" 2>&1
}

read_back() { # read_back ARTIFACT -> exit status, log appended to $out
	(cd "$COPY" && ./scripts/check-artifact-type-source.sh "dist/${NAME}.${1}" "$TARGET") \
		>>"$out" 2>&1
}

# mutate OLD NEW — one occurrence, in the copy's scripts/package.sh.
# attach_image DMG MOUNTPOINT — hdiutil attach, retried. Measured on a
# developer Mac: an attach of a freshly written image failed with "Resource
# temporarily unavailable" in two of two runs of this file, at a different
# attach each time, and left the image attached with no mount point. So a
# failed attempt detaches whatever device the image left behind before the
# next one, and four failures in a row are a failure.
attach_image() {
	local n=0 rc dev img
	img="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"
	until "$HERE/hdiutil-limited.sh" attach -nobrowse -noverify -readonly -mountpoint "$2" "$1" >/dev/null; do
		rc=$?
		for dev in $("$HERE/hdiutil-limited.sh" info | awk -v p="$img" '
			$1 == "image-path" { hit = (index($0, p) > 0); next }
			hit && $1 ~ /^\/dev\/disk[0-9]+$/ { print $1; hit = 0 }'); do
			"$HERE/hdiutil-limited.sh" detach "$dev" -force -quiet >/dev/null 2>&1 || true
		done
		# 124 is a stall that ran out its time limit: trying again would wait it out again.
		[ "$rc" -ne 124 ] || return 1
		n=$((n + 1))
		[ "$n" -lt 4 ] || return 1
		sleep 2
	done
}

# engine_in KIND -> the release's own engine read-back over KIND, its log
# appended to $out: the path `staged_engine_beside` reads, the pinned bytes,
# the pin against Cargo.lock, and the packaged binary running the engine.
engine_in() {
	(cd "$COPY" && ./scripts/check-artifact-engine.sh "dist/${NAME}.${1}" "$TARGET") \
		>>"$out" 2>&1
}

mutate() {
	local file="$COPY/scripts/package.sh" count
	count=$(grep -cF -- "$1" "$file")
	if [ "$count" -ne 1 ]; then
		echo "  WRONG the anchor '$1' appears ${count} times in scripts/package.sh, not once"
		failures=$((failures + 1))
		return 1
	fi
	python3 - "$file" "$1" "$2" <<'PY'
import sys, pathlib
path, old, new = sys.argv[1], sys.argv[2], sys.argv[3]
text = pathlib.Path(path).read_text()
assert text.count(old) == 1
pathlib.Path(path).write_text(text.replace(old, new, 1))
PY
}

echo "== packaging as it stands"
copy_checkout
if ! run_packaging; then
	echo "  FAIL packaging did not complete:"
	sed 's/^/       /' "$out"
	exit 1
fi
for kind in tar.gz dmg; do
	if read_back "$kind"; then
		echo "  ok   the ${kind} carries a type source the packaged binary loads"
	else
		echo "  FAIL the ${kind} does not:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	fi
done

LOOK="$TMP/look"
# extension_named_in KIND — the staged extension in KIND carries an `@rpath/`
# install name, and the bundle matches the manifest packaging wrote beside it.
# The app ships the extension split, so there the name is read off its library
# part, which is the Mach-O; the tarball ships it joined.
# An absolute install name is what Homebrew rewrites on install, which changes
# the file and makes the application refuse it; see
# scripts/set-extension-rpath-id.sh.
extension_named_in() {
	local kind="$1" dir lib=finetype.duckdb_extension status=0 id
	rm -rf "$LOOK"
	mkdir -p "$LOOK"
	case "$kind" in
	tar.gz)
		tar -xzf "$COPY/dist/${NAME}.tar.gz" -C "$LOOK" || return 1
		dir="$LOOK/${NAME}/finetype"
		;;
	dmg)
		attach_image "$COPY/dist/${NAME}.dmg" "$LOOK" || return 1
		dir="$LOOK/Brightfield Studio.app/Contents/Resources/finetype"
		lib=finetype.dylib
		;;
	esac
	id="$(otool -D "$dir/$lib" 2>&1 | sed -n 2p)"
	case "$id" in
	@rpath/libfixture.dylib) ;;
	*)
		echo "the ${kind}'s extension has install name '${id}', not @rpath/libfixture.dylib" >>"$out"
		status=1
		;;
	esac
	(cd "$dir" && shasum -a 256 -c bundle-manifest.sha256) >>"$out" 2>&1 || status=1
	# The joined file left in the app beside its parts would be a Mach-O that
	# fails strict validation, and notarisation reads every one in the bundle.
	if [ "$kind" = dmg ] && [ -e "$dir/finetype.duckdb_extension" ]; then
		echo "the dmg's bundle still carries finetype.duckdb_extension beside its split parts" >>"$out"
		status=1
	fi
	if [ "$kind" = dmg ]; then
		"$HERE/hdiutil-limited.sh" detach "$LOOK" -quiet >/dev/null 2>&1 || "$HERE/hdiutil-limited.sh" detach "$LOOK" -force -quiet >/dev/null 2>&1 || true
	fi
	return "$status"
}

for kind in tar.gz dmg; do
	if extension_named_in "$kind"; then
		echo "  ok   the ${kind}'s extension carries an @rpath install name and matches its manifest"
	else
		echo "  FAIL the ${kind}'s extension would be renamed by Homebrew, or does not match its manifest:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	fi
done

for kind in tar.gz dmg; do
	if engine_in "$kind"; then
		echo "  ok   the ${kind} carries the pinned DuckDB CLI where the runner looks, and it runs"
	else
		echo "  FAIL the ${kind} does not carry the pinned DuckDB CLI where the runner looks:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	fi
done

# notices_in KIND [EXPECT_ENGINE]: third-party licence notices are staged into
# KIND with a tailored README.txt, DuckDB's core and third-party licences,
# Brightfield's compiled Rust crates (including vendored libduckdb-sys pinned
# to a git commit), and FineType's LICENSE plus extension crates. EXPECT_ENGINE
# defaults to "with-engine"; pass "no-engine" when BRIGHTFIELD_DUCKDB_CLI was
# unset.
notices_in() {
	local kind="$1" expect_engine="${2:-with-engine}" dir own_lic duckdb_path finetype_ext status=0 count
	rm -rf "$LOOK"
	mkdir -p "$LOOK"
	case "$kind" in
	tar.gz)
		tar -xzf "$COPY/dist/${NAME}.tar.gz" -C "$LOOK" || return 1
		dir="$LOOK/${NAME}/licenses"
		own_lic="under the licence in LICENSE."
		duckdb_path="engine/duckdb"
		finetype_ext="finetype/finetype.duckdb_extension"
		;;
	dmg)
		attach_image "$COPY/dist/${NAME}.dmg" "$LOOK" || return 1
		dir="$LOOK/Brightfield Studio.app/Contents/Resources/licenses"
		own_lic="under the licence in Contents/Resources/LICENSE."
		duckdb_path="Contents/Helpers/duckdb"
		finetype_ext="Contents/Resources/finetype/finetype.dylib"
		;;
	esac
	if [ ! -s "$dir/README.txt" ]; then
		echo "the ${kind} carries no notices index at ${dir#"$LOOK"/}/README.txt" >>"$out"
		status=1
	else
		grep -qF "$own_lic" "$dir/README.txt" || {
			echo "the ${kind}'s notices README.txt does not name '${own_lic}'" >>"$out"
			status=1
		}
		grep -qF "duckdb/" "$dir/README.txt" || {
			echo "the ${kind}'s notices README.txt does not list duckdb/" >>"$out"
			status=1
		}
		grep -qF "rust-crates/brightfield.txt" "$dir/README.txt" || {
			echo "the ${kind}'s notices README.txt does not list rust-crates/brightfield.txt" >>"$out"
			status=1
		}
		grep -qF "finetype/" "$dir/README.txt" || {
			echo "the ${kind}'s notices README.txt does not list finetype/" >>"$out"
			status=1
		}
		grep -qF "rust-crates/finetype-extension.txt" "$dir/README.txt" || {
			echo "the ${kind}'s notices README.txt does not list rust-crates/finetype-extension.txt" >>"$out"
			status=1
		}
		grep -qF "$finetype_ext" "$dir/README.txt" || {
			echo "the ${kind}'s notices README.txt does not name ${finetype_ext}" >>"$out"
			status=1
		}
		if grep -qF "GEOS" "$dir/README.txt"; then
			echo "the ${kind}'s notices README.txt mentions GEOS, which the full edition does not ship" >>"$out"
			status=1
		fi
		if [ "$expect_engine" = "with-engine" ]; then
			grep -qF "$duckdb_path" "$dir/README.txt" || {
				echo "the ${kind}'s notices README.txt does not name ${duckdb_path}" >>"$out"
				status=1
			}
		else
			if grep -qF "$duckdb_path" "$dir/README.txt"; then
				echo "the ${kind}'s notices README.txt names ${duckdb_path} though no engine was staged" >>"$out"
				status=1
			fi
		fi
	fi
	for rel in duckdb/LICENSE duckdb/third_party/re2/LICENSE duckdb/third_party/zstd/LICENSE finetype/LICENSE; do
		if [ ! -s "$dir/$rel" ]; then
			echo "the ${kind} carries no notice at ${dir#"$LOOK"/}/${rel}" >>"$out"
			status=1
		fi
	done
	if [ "$expect_engine" = "with-engine" ]; then
		if [ ! -s "$dir/duckdb/tools/shell/linenoise/LICENSE" ]; then
			echo "the ${kind} carries no CLI notice at ${dir#"$LOOK"/}/duckdb/tools/shell/linenoise/LICENSE" >>"$out"
			status=1
		fi
	else
		if [ -e "$dir/duckdb/tools/shell/linenoise/LICENSE" ]; then
			echo "the ${kind} carries CLI notice duckdb/tools/shell/linenoise/LICENSE though no engine was staged" >>"$out"
			status=1
		fi
	fi
	# jemalloc is linked only into DuckDB's Linux CLI, never on macOS.
	if [ -e "$dir/duckdb/third_party/jemalloc/LICENSE" ]; then
		echo "the ${kind} carries Linux-only jemalloc notice on ${TARGET}" >>"$out"
		status=1
	fi
	if [ ! -s "$dir/rust-crates/brightfield.txt" ]; then
		echo "the ${kind} carries no crate notices at ${dir#"$LOOK"/}/rust-crates/brightfield.txt" >>"$out"
		status=1
	else
		if [ "$(head -1 "$dir/rust-crates/brightfield.txt")" != "Brightfield" ]; then
			echo "the ${kind}'s rust-crates/brightfield.txt heading is not 'Brightfield'" >>"$out"
			status=1
		fi
		count=$(grep -c '^Licence: ' "$dir/rust-crates/brightfield.txt" || true)
		if [ "$count" -lt 100 ]; then
			echo "the ${kind}'s rust-crates/brightfield.txt lists only ${count} crates" >>"$out"
			status=1
		fi
		if ! grep -Eq '^Source: vendor/libduckdb-sys in https://github\.com/meridian-online/brightfield at commit [0-9a-f]{40}' "$dir/rust-crates/brightfield.txt"; then
			echo "the ${kind}'s rust-crates/brightfield.txt does not pin vendored libduckdb-sys to a commit" >>"$out"
			status=1
		fi
	fi
	if [ ! -s "$dir/rust-crates/finetype-extension.txt" ]; then
		echo "the ${kind} carries no FineType crate notices at ${dir#"$LOOK"/}/rust-crates/finetype-extension.txt" >>"$out"
		status=1
	elif ! grep -qF "fixture-dep 0.1.0" "$dir/rust-crates/finetype-extension.txt"; then
		echo "the ${kind}'s rust-crates/finetype-extension.txt does not list fixture-dep 0.1.0" >>"$out"
		status=1
	fi
	if [ "$kind" = dmg ]; then
		"$HERE/hdiutil-limited.sh" detach "$LOOK" -quiet >/dev/null 2>&1 || "$HERE/hdiutil-limited.sh" detach "$LOOK" -force -quiet >/dev/null 2>&1 || true
	fi
	return "$status"
}

for kind in tar.gz dmg; do
	if notices_in "$kind"; then
		echo "  ok   the ${kind} carries the third-party licence notices and their README"
	else
		echo "  FAIL the ${kind} does not carry the expected third-party licence notices:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	fi
done

# THE STRUCTURAL PIN OF THIS FILE. Everything above is satisfied by read-backs
# that decided not to run anything — and then the cases above would be reading
# a file tree, which is the reading that already existed. The first two
# markers are printed by the stub binary and by nothing else, and the third,
# `v2.0.0 (<codename>) <commit>`, only by the pinned CLI's own `--version`.
for marker in STUB-RAN-THE-PACKAGED-BINARY STUB-RAN-THE-PACKAGED-ENGINE "${PINNED_DUCKDB} ("; do
	if grep -qF -- "$marker" "$out"; then
		echo "  ok   the read-back's run leg printed '${marker}' out of the artifact"
	else
		echo "  FAIL nothing printed '${marker}', so the cases above read a file tree only:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	fi
done

# ── the ways staging has been broken ────────────────────────────────────────
# Each is applied to scripts/package.sh in the copy, packaging is re-run, and the
# artifact whose staging call was removed must be REFUSED, naming the path the
# reader opens. The other artifact is required to still pass: a mutation that
# broke both would prove nothing about which call the check reads.

broken_case() { # broken_case NAME OLD NEW REFUSED_KIND REFUSED_NEEDLE OK_KIND
	local name="$1" old="$2" new="$3" bad="$4" needle="$5" good="$6"
	copy_checkout
	mutate "$old" "$new" || return
	if ! run_packaging; then
		echo "  FAIL ${name}: packaging itself broke, so the read-back was never reached:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if read_back "$bad"; then
		echo "  FAIL ${name}: the ${bad} still passed"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if ! grep -qF -- "$needle" "$out"; then
		echo "  FAIL ${name}: refused without naming ${needle}"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if ! read_back "$good"; then
		echo "  FAIL ${name}: the ${good} broke too, so this says nothing about which call is read"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	echo "  ok   ${name}"
}

echo "== packaging with the type source dropped from one artifact"

broken_case "the app bundle's staging call is deleted" \
	'    stage_finetype "$APP/Contents/Resources/finetype" split' \
	'    :' \
	dmg "carries no type source at Brightfield Studio.app/Contents/Resources/finetype" tar.gz

broken_case "the app bundle's staging call is reduced to a mkdir" \
	'    stage_finetype "$APP/Contents/Resources/finetype" split' \
	'    mkdir -p "$APP/Contents/Resources/finetype"' \
	dmg "finetype.duckdb_extension" tar.gz

broken_case "the tarball's staging call is deleted" \
	'stage_finetype "$STAGE/finetype" joined' \
	':' \
	tar.gz "carries no type source at finetype" dmg

echo "== packaging that leaves the extension's install name for Homebrew to rewrite"
# The rename deleted from stage_finetype: packaging still completes, the read-back
# still passes (the manifest matches the unrenamed file), and a Homebrew install
# of the result refuses its own extension. Both artifacts must be refused here.
copy_checkout
if mutate '  scripts/set-extension-rpath-id.sh "$dest/finetype.duckdb_extension"' '  :'; then
	if ! run_packaging; then
		echo "  FAIL the rename deleted: packaging itself broke:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
	else
		for kind in tar.gz dmg; do
			if extension_named_in "$kind"; then
				echo "  FAIL the rename deleted: the ${kind}'s extension still reads as renamed"
				failures=$((failures + 1))
			elif ! grep -qF "not @rpath/libfixture.dylib" "$out"; then
				echo "  FAIL the rename deleted: the ${kind} was refused for another reason:"
				sed 's/^/       /' "$out"
				failures=$((failures + 1))
			else
				echo "  ok   the rename deleted: the ${kind}'s extension is refused for its install name"
			fi
		done
	fi
fi

# broken_engine_case NAME OLD MISSING_KIND NEEDLE PRESENT_KIND — one staging
# call deleted; the artifact it fed must be refused naming the path, and the
# other must still pass, so the case says which call each artifact reads.
broken_engine_case() {
	local name="$1" old="$2" bad="$3" needle="$4" good="$5"
	copy_checkout
	mutate "$old" ':' || return
	if ! run_packaging; then
		echo "  FAIL ${name}: packaging itself broke, so the artifacts were never read:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if engine_in "$bad"; then
		echo "  FAIL ${name}: the ${bad} still passed"
		failures=$((failures + 1))
		return
	fi
	if ! grep -qF -- "$needle" "$out"; then
		echo "  FAIL ${name}: refused without naming ${needle}"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if ! engine_in "$good"; then
		echo "  FAIL ${name}: the ${good} broke too, so this says nothing about which call is read"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	echo "  ok   ${name}"
}

echo "== packaging with the engine dropped from one artifact"

broken_engine_case "the app bundle's engine staging call is deleted" \
	'    stage_engine "$APP/Contents/Helpers/duckdb"' \
	dmg "carries no engine at Brightfield Studio.app/Contents/Helpers/duckdb" tar.gz

broken_engine_case "the tarball's engine staging call is deleted" \
	'stage_engine "$STAGE/engine/duckdb"' \
	tar.gz "carries no engine at engine/duckdb" dmg

broken_notices_case() {
	local name="$1" old="$2" bad="$3" needle="$4" good="$5"
	copy_checkout
	mutate "$old" ':' || return
	if ! run_packaging; then
		echo "  FAIL ${name}: packaging itself broke, so the artifacts were never read:"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if notices_in "$bad"; then
		echo "  FAIL ${name}: the ${bad} still passed"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if ! grep -qF -- "$needle" "$out"; then
		echo "  FAIL ${name}: refused without naming ${needle}"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	if ! notices_in "$good"; then
		echo "  FAIL ${name}: the ${good} broke too, so this says nothing about which call is read"
		sed 's/^/       /' "$out"
		failures=$((failures + 1))
		return
	fi
	echo "  ok   ${name}"
}

echo "== packaging with the licence notices dropped from one artifact"

broken_notices_case "the app bundle's notices staging call is deleted" \
	'    stage_notices "$APP/Contents/Resources/licenses" full-app' \
	dmg "carries no notices index at Brightfield Studio.app/Contents/Resources/licenses/README.txt" tar.gz

broken_notices_case "the tarball's notices staging call is deleted" \
	'stage_notices "$STAGE/licenses" full-tarball' \
	tar.gz "carries no notices index at ${NAME}/licenses/README.txt" dmg

# THE RELEASE'S OWN FAILURE. release.yml without its BRIGHTFIELD_DUCKDB_CLI
# line: package.sh prints `== engine: none` and exits 0, as it should for a
# local build, and the read-back the release runs must refuse both artifacts.
echo "== packaging with no engine handed to it"
copy_checkout
ENGINE_ARG=""
if ! run_packaging; then
	echo "  FAIL packaging with no engine did not complete, so nothing was read back:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
elif ! grep -qF "== engine: none" "$out"; then
	echo "  FAIL packaging was handed no engine and did not say so:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
else
	for kind in tar.gz dmg; do
		# Per kind, by its own path: $out carries the other kind's refusal too.
		case "$kind" in
		tar.gz) needle="carries no engine at engine/duckdb" ;;
		dmg) needle="carries no engine at Brightfield Studio.app/Contents/Helpers/duckdb" ;;
		esac
		if engine_in "$kind"; then
			echo "  FAIL the ${kind} packaged with no engine passed the release's read-back"
			failures=$((failures + 1))
		elif ! grep -qF -- "$needle" "$out"; then
			echo "  FAIL the ${kind} packaged with no engine was refused for another reason:"
			sed 's/^/       /' "$out"
			failures=$((failures + 1))
		elif ! notices_in "$kind" no-engine; then
			echo "  FAIL the ${kind} packaged with no engine wrote unexpected notices:"
			sed 's/^/       /' "$out"
			failures=$((failures + 1))
		else
			echo "  ok   the ${kind} packaged with no engine is refused by the release's read-back, and its notices omit the engine"
		fi
	done
fi
ENGINE_ARG="$ENGINE"

echo "== packaging handed a duckdb that is not the pin"
copy_checkout
mkdir -p "$TMP/impostor"
printf '#!/bin/sh\necho "%s (impostor)"\n' "$PINNED_DUCKDB" >"$TMP/impostor/duckdb"
chmod +x "$TMP/impostor/duckdb"
ENGINE_ARG="$TMP/impostor"
if run_packaging; then
	echo "  FAIL packaging staged an engine whose sha256 is not the pin"
	failures=$((failures + 1))
elif ! grep -qF "is not the pinned DuckDB ${PINNED_DUCKDB} CLI for ${TARGET}" "$out"; then
	echo "  FAIL packaging refused, but not for the engine:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
elif [ -e "$COPY/target/release/brightfield-shell" ]; then
	echo "  FAIL the engine was refused only after the build ran"
	failures=$((failures + 1))
else
	echo "  ok   an engine that is not the pinned CLI is refused before the build"
fi
ENGINE_ARG="$ENGINE"

echo "== packaging with an isolated CARGO_TARGET_DIR"
copy_checkout
ISO_TARGET="$TMP/isolated-target"
rm -rf "$ISO_TARGET"
SELFTEST_TARGET_DIR="$ISO_TARGET"
if ! run_packaging; then
	echo "  FAIL packaging with CARGO_TARGET_DIR set did not succeed:"
	sed 's/^/       /' "$out"
	failures=$((failures + 1))
elif [ -e "$COPY/target/release/brightfield-shell" ]; then
	echo "  FAIL packaging wrote to ./target instead of CARGO_TARGET_DIR"
	failures=$((failures + 1))
elif [ ! -f "$ISO_TARGET/release/brightfield-shell" ]; then
	echo "  FAIL stub build did not write to CARGO_TARGET_DIR"
	failures=$((failures + 1))
else
	iso_ok=1
	for kind in tar.gz dmg; do
		if ! read_back "$kind" || ! engine_in "$kind" || ! notices_in "$kind"; then
			echo "  FAIL isolated-target ${kind} did not pass read-back:"
			sed 's/^/       /' "$out"
			failures=$((failures + 1))
			iso_ok=0
		fi
	done
	[ "$iso_ok" -eq 1 ] && echo "  ok   packaging honours CARGO_TARGET_DIR for both artifacts"
fi
SELFTEST_TARGET_DIR=""

echo
if [ "$failures" -ne 0 ]; then
	echo "package-artifact-staging-selftest: ${failures} case(s) did not behave as required." >&2
	exit 1
fi
echo "package-artifact-staging-selftest: a real packaging run stages the type source, the engine and the third-party licence notices into both artifacts; dropping any staging call, or handing it a duckdb that is not the pin, is refused."
