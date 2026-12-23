#!/usr/bin/env bash
# Package the single-binary distribution: one native executable, no runtime
# dependencies beyond the OS graphics stack.
#
#   scripts/package.sh [VERSION] [TARGET]
#
#   VERSION  asset version label, e.g. v0.2.0 (default: v<crate>-local)
#   TARGET   Rust target triple (default: the host)
#
# Produces, under dist/:
#
#   brightfield-<VERSION>-<TARGET>.tar.gz          the distributable
#   brightfield-<VERSION>-<TARGET>.tar.gz.sha256   its checksum sidecar
#   brightfield-<VERSION>-<TARGET>.dmg             the disk image (darwin only)
#   brightfield-<VERSION>-<TARGET>.dmg.sha256      its checksum sidecar
#
# — the same asset naming the install.meridian.online convention consumes
# (`<tool>-<version>-<target>.tar.gz` + `.sha256` per asset), so the tag-driven
# release workflow and this script are the same packaging, not two.
#
# TWO ARTIFACTS PER DARWIN TARGET, FROM ONE BUILD, and the split is the point.
#
# The tarball is what `curl … | bash` and
# scripts/verify-airgapped.sh consume, and its interior does not change. It
# contains:
#   brightfield     the binary (built from the brightfield-shell crate)
#   LICENSE
#   licenses/       third-party licence notices for the Rust crates and
#                   bundled DuckDB compiled into brightfield, with README.txt
#   README.txt      what it is, how to open the bundled examples
#   examples/       the self-contained specs (inline data, no network), the
#                   vendored Protocol manifests, and examples/remote/ — the
#                   specs that DO fetch. Everything the air-gapped smoke test
#                   (scripts/verify-airgapped.sh) needs is inside the artifact
#                   it tests, and that now includes the negative case: a spec
#                   that must FAIL with the network denied, which cannot be
#                   demonstrated against an artifact that does not carry one.
#                   examples/live/ is still deliberately NOT shipped, and the
#                   distinction is worth keeping straight — a live spec needs a
#                   data file this repo does not vendor, so it could only ever
#                   fail for want of a file the user was told to download; a
#                   remote spec is complete, and either reaches its source or
#                   says exactly why it could not.
#
# The disk image is what a download button hands a stranger: a window holding
# Brightfield Studio.app and an /Applications alias. A notarization ticket cannot be
# stapled to a `.tar.gz` at any signing state — `stapler` refuses the format —
# so the bundle is the artifact that can carry one. The bundle keeps its own
# copy of `examples/`, `LICENSE` and `licenses/` under Contents/Resources,
# because an app launched from /Applications has no sibling directory to read
# them from.
#
# Before either artifact is assembled, the script audits the BUILT
# EXECUTABLE's linked libraries (otool -L / ldd) against an OS allowlist and
# fails on anything else — the mechanical form of "no runtime deps beyond
# graphics drivers". (On macOS and Linux the GPU stack is reached via OS
# frameworks / dlopen at runtime, so it never appears as a link-time
# dependency; anything non-OS that does appear is a packaging regression.)
# Auditing the built executable rather than a staged copy is what makes one
# audit cover both artifacts, and it is what keeps a mistyped staging path from
# turning the audit into a no-op that still prints its clean verdict.
#
# SIGNING. Two environment variables drive it, and with neither set the bundle
# is signed ad-hoc and the tarball's Mach-O is left exactly as the linker signed
# it:
#
#   BRIGHTFIELD_SIGN_IDENTITY   a codesign identity, e.g.
#                               "Developer ID Application: … (TEAMID)". Signs
#                               the tarball's bare Mach-O, the bundle's FineType
#                               library and the bundle, all with the hardened
#                               runtime and a secure timestamp.
#   BRIGHTFIELD_NOTARY_PROFILE  a keychain profile stored by
#                               `xcrun notarytool store-credentials`. Read only
#                               when an identity is also set. Submits the
#                               bundle once and staples the ticket to it.
#   BRIGHTFIELD_NOTARY_KEYCHAIN the keychain file that profile is stored in,
#                               when it is not on the default search list.
#                               scripts/release-signing.sh sets it on a CI
#                               runner; a local run leaves it unset.
#   BRIGHTFIELD_NOTARY_DEVELOPER_DIR
#                               the developer directory notarytool and stapler
#                               run from, when it is not the selected Xcode's.
#                               scripts/release-signing.sh sets it on a CI
#                               runner, whose default notarytool crashes; its
#                               header says why.
#
# For a local signed build, scripts/local-signing.sh sets all four up from
# 1Password after `op signin`, and takes them away again.
#
# WHAT IS SIGNED. Three things. An ad-hoc build signs the last two the same way
# with no identity, so an ad-hoc app and a signed one differ only in identity,
# timestamp and the runtime flag:
#
#   the tarball's brightfield   with an identity only (see the step below)
#   finetype.dylib in the app   the FineType extension's Mach-O, cut from its
#                               metadata trailer by scripts/split-extension.sh,
#                               because codesign cannot sign a file with bytes
#                               after its Mach-O and notarisation refuses a
#                               nested Mach-O that fails strict validation.
#                               The engine joins the two parts again before
#                               DuckDB loads them. The tarball keeps the joined
#                               file, since no ticket can be stapled to it.
#   Brightfield Studio.app      sealing everything inside it. The DuckDB CLI in
#                               Contents/Helpers keeps the DuckDB Foundation's
#                               own signature.
#
# THE ENTITLEMENT. The app, and the tarball's binary when an identity signs it,
# are signed with packaging/Brightfield.entitlements, which carries one key,
# `com.apple.security.cs.disable-library-validation`. Under the hardened
# runtime a process loads only libraries signed by its own team, and Brightfield
# loads DuckDB extensions DuckDB's repository serves at run time (spatial, excel,
# sqlite and others), which Meridian's team did not sign. DuckDB's own CLI
# carries the same entitlement for the same reason. The ad-hoc app carries it
# too, so ad-hoc and signed apps run under the same rules apart from the runtime
# flag. FineType itself loads without it when its library and the host share a
# team: measured on 2026-11-20 with a DuckDB host signed by the same Developer
# ID, not yet with Brightfield as the host.
#
# The chain runs in this order: sign the bare Mach-O → sign the bundle → zip the
# bundle for submission → one `notarytool submit` → one `stapler staple` on the
# bundle → build the image around the stapled bundle. The image itself is
# neither signed nor stapled: the ticket rides on the bundle inside it, which is
# what a stranger's machine reads at launch. If the image staple is wanted
# later, `codesign` and `stapler staple` on the image append after
# `hdiutil create` and change nothing above them.
set -euo pipefail
cd "$(dirname "$0")/.."

SIGN_IDENTITY="${BRIGHTFIELD_SIGN_IDENTITY:-}"
NOTARY_PROFILE="${BRIGHTFIELD_NOTARY_PROFILE:-}"
NOTARY_KEYCHAIN="${BRIGHTFIELD_NOTARY_KEYCHAIN:-}"
NOTARY_DEVELOPER_DIR="${BRIGHTFIELD_NOTARY_DEVELOPER_DIR:-}"

# xcrun for notarisation only: from NOTARY_DEVELOPER_DIR when it is set, so the
# build itself keeps the selected Xcode.
notary_xcrun() {
  if [ -n "$NOTARY_DEVELOPER_DIR" ]; then
    DEVELOPER_DIR="$NOTARY_DEVELOPER_DIR" xcrun "$@"
  else
    xcrun "$@"
  fi
}

# The repo's exact toolchain pin — the same one CI nails via its toolchain
# action and the same one rust-toolchain.toml carries for a bare `cargo`.
# RUSTUP_TOOLCHAIN is read ahead of that file, so this line is what decides if
# the two ever disagree. Overridable, but the default must not be "whatever
# cargo the shell finds" — the workspace floor is above some installed
# defaults, and a release artifact should be built by the pinned compiler, not
# by luck.
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.95.0}"

# scripts/check-finetype-pin.sh runs this to compare the tag THIS script would
# stage against the declaration and against what the other consumers answer.
#
# WHAT IT ESTABLISHES IS NARROW. It shows this file can read the pin. It does
# NOT show that the staging path below uses what it read — a review pass
# changed that path to compare a literal and this mode went on printing the
# right answer. What pins the staging path is
# scripts/package-finetype-selftest.sh, which overrides the pin with a tag the
# fixture deliberately does not carry: a package.sh comparing a literal passes
# the fixture and fails that case.
if [ "${1:-}" = "--print-finetype-pin" ]; then
  scripts/finetype-pin.sh
  exit 0
fi

CRATE_VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/brightfield-shell/Cargo.toml | head -1)
VERSION="${1:-v${CRATE_VERSION}-local}"

# A named release tag must carry the crate's own version. The release workflow
# passes GITHUB_REF_NAME here — a `v*` tag — and the whole artifact (tarball
# name, README, and the binary's own `--version`) is labelled from it. If the
# tag says v0.2.0 while the crate is still 0.1.0, that artifact ships mislabelled
# and the in-binary version disagrees with the download. Refuse to build it.
#
# Runs before `rustc`/`cargo` so the check is a fast, toolchain-free fail. Only
# fires when a VERSION argument was actually given: with none, VERSION is the
# `v<crate>-local` default, which is derived from the crate and cannot disagree.
if [ "$#" -ge 1 ]; then
  tag_core="${1#v}"          # strip a leading v (the workflow tags as `v*`)
  tag_core="${tag_core%%-*}" # strip any -prerelease / -local suffix
  if [ "$tag_core" != "$CRATE_VERSION" ]; then
    echo "package.sh: version mismatch — tag '${1}' resolves to '${tag_core}', but" >&2
    echo "  crates/brightfield-shell/Cargo.toml declares version ${CRATE_VERSION}." >&2
    echo "  Bump the crate version or retag so they agree; refusing to build a" >&2
    echo "  mislabelled artifact." >&2
    exit 1
  fi
fi

HOST=$(rustc -vV | sed -n 's/^host: //p')
TARGET="${2:-$HOST}"

NAME="brightfield-${VERSION}-${TARGET}"
STAGE="dist/${NAME}"

# ---------------------------------------------------------------------------
# THE SEMANTIC TYPE SOURCE — the FineType extension, its model and its schema
# catalogue, staged into the artifact so a packaged Brightfield can ask what a
# column MEANS with no network and no cache.
#
# It is not built here. This repository does not build FineType and must not
# start: the extension is a cdylib from another workspace with its own
# toolchain pin, and the model is a ~17 MB artifact from a model registry.
# BRIGHTFIELD_FINETYPE_BUNDLE names a directory somebody else assembled —
# scripts/fetch-finetype-bundle.sh on a release, a hand-built one locally — and
# everything below is about refusing a bad one rather than making a good one.
#
# With the variable unset the artifact ships WITHOUT a type source and the
# application reports every column as NotAsked. That is a supported build, not
# a degraded one — it is what a contributor's local `scripts/package.sh` run
# produces — so this is a message, not a failure. A RELEASE is where absence is
# a failure, and .github/workflows/release.yml is where that is decided: it
# fetches a bundle, sets this variable, and then reads the packaged artifact
# back with scripts/check-artifact-type-source.sh.
#
# What makes a bundle acceptable is scripts/check-bundled-extension.sh, which
# is also what scripts/verify-airgapped.sh runs over the bundle inside a built
# artifact — one reading of the metadata trailer, not three that can drift.
#
# IT RUNS BEFORE THE BUILD, and that ordering is load-bearing twice over. A bad
# bundle costs a second rather than a ten-minute release compile; and
# scripts/package-finetype-selftest.sh can drive this refusal on every pull
# request with a stubbed compiler, which is the only reason a check that
# otherwise runs a handful of times a year is exercised at all.
# ---------------------------------------------------------------------------
FINETYPE_BUNDLE="${BRIGHTFIELD_FINETYPE_BUNDLE:-}"
FINETYPE_SRC="${BRIGHTFIELD_FINETYPE_SRC:-}"
FINETYPE_TAG=""
if [ -z "$FINETYPE_BUNDLE" ]; then
  echo "== type source: none (BRIGHTFIELD_FINETYPE_BUNDLE unset)"
  echo "   the artifact ships without one; columns report no semantic label"
else
  # The pinned tag, read through the one reader every consumer uses. It is
  # passed to the check below so the bundle's own version stamp is compared
  # against the declaration — a pin nothing compares against the staged bytes
  # is a pin that can silently disagree with what shipped.
  FINETYPE_TAG=$(scripts/finetype-pin.sh)
  echo "== type source: ${FINETYPE_BUNDLE} (FineType ${FINETYPE_TAG})"
  # The DuckDB platform name for the target being PACKAGED, which is not
  # necessarily the host's.
  want_platform=$(scripts/duckdb-platform.sh "$TARGET")
  scripts/check-bundled-extension.sh "$FINETYPE_BUNDLE" "$want_platform" "$FINETYPE_TAG" \
    || { echo "package.sh: refusing to stage a bundle that would not load." >&2; exit 1; }
  # Shipping FineType's Rust cdylib extension requires FineType's LICENSE and
  # the licence notices of the Rust crates compiled into finetype_duckdb, read
  # from a source checkout at the pinned tag.
  [ -n "$FINETYPE_SRC" ] || {
    echo "package.sh: BRIGHTFIELD_FINETYPE_BUNDLE is set, so BRIGHTFIELD_FINETYPE_SRC must name FineType's source checkout at ${FINETYPE_TAG} for its licence notices." >&2
    exit 1
  }
  [ -f "$FINETYPE_SRC/LICENSE" ] && [ -f "$FINETYPE_SRC/Cargo.toml" ] && [ -f "$FINETYPE_SRC/crates/finetype-duckdb/Cargo.toml" ] || {
    echo "package.sh: BRIGHTFIELD_FINETYPE_SRC (${FINETYPE_SRC}) holds no FineType source checkout (expected LICENSE, Cargo.toml and crates/finetype-duckdb/Cargo.toml)." >&2
    exit 1
  }
  finetype_src_version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$FINETYPE_SRC/Cargo.toml" | head -1)
  [ "$finetype_src_version" = "${FINETYPE_TAG#v}" ] || {
    echo "package.sh: BRIGHTFIELD_FINETYPE_SRC (${FINETYPE_SRC}) declares version '${finetype_src_version}', not '${FINETYPE_TAG#v}' from packaging/finetype-pin.env." >&2
    exit 1
  }
  finetype_head=$(git -C "$FINETYPE_SRC" rev-parse HEAD 2>/dev/null || true)
  finetype_tag_commit=$(git -C "$FINETYPE_SRC" rev-parse "${FINETYPE_TAG}^{commit}" 2>/dev/null || true)
  [ -n "$finetype_head" ] && [ "$finetype_head" = "$finetype_tag_commit" ] || {
    echo "package.sh: BRIGHTFIELD_FINETYPE_SRC (${FINETYPE_SRC}) HEAD (${finetype_head:-none}) is not tag ${FINETYPE_TAG} (${finetype_tag_commit:-missing})." >&2
    exit 1
  }
fi

# ---------------------------------------------------------------------------
# THE ENGINE `arc run` DRIVES — the official DuckDB command-line shell, staged
# so the Run control works on a machine with no duckdb installed.
#
# `arc run` executes each SQL step by spawning a DuckDB executable. It takes
# the one ARC_DUCKDB_BIN names and otherwise looks on the search path, and an
# app started from Finder is handed a search path with no package manager's
# directory on it. The shell's runner (crates/brightfield-shell/src/run.rs,
# `staged_engine_beside`) looks for the copy staged here, beside its own
# executable, and names it to the child in ARC_DUCKDB_BIN; the two paths it
# looks in are the two `stage_engine` calls below.
#
# BRIGHTFIELD_DUCKDB_CLI names a directory scripts/fetch-duckdb-cli.sh wrote.
# The same script's `--check` refuses it here, before the build, unless it
# holds the pinned CLI for THIS target — so a Homebrew duckdb or the other
# architecture's cannot be staged. Unset, the artifact ships without an
# engine and Run falls back to whatever duckdb the user's search path has:
# a supported local build, as the type source's absence is. release.yml
# fetches it and sets the variable, and its read-back
# (scripts/check-artifact-engine.sh) fails the release when an artifact
# carries none.
# ---------------------------------------------------------------------------
DUCKDB_CLI="${BRIGHTFIELD_DUCKDB_CLI:-}"
DUCKDB_VERSION=""
if [ -z "$DUCKDB_CLI" ]; then
  echo "== engine: none (BRIGHTFIELD_DUCKDB_CLI unset)"
  echo "   the artifact ships without one; Run uses a duckdb on the search path"
else
  echo "== engine: ${DUCKDB_CLI}"
  scripts/fetch-duckdb-cli.sh --check "$TARGET" "$DUCKDB_CLI" \
    || { echo "package.sh: refusing to stage an engine that is not the pinned DuckDB CLI." >&2; exit 1; }
  # The version fetch-duckdb-cli.sh pins, read from its own VERSION= line.
  DUCKDB_VERSION="$(sed -n 's/^VERSION="\(.*\)"$/\1/p' scripts/fetch-duckdb-cli.sh)"
  [ -n "$DUCKDB_VERSION" ] \
    || { echo "package.sh: no VERSION= line in scripts/fetch-duckdb-cli.sh to name the bundled DuckDB by." >&2; exit 1; }
fi

echo "== build (release, locked): ${TARGET}"
BUILD=(cargo build --release --locked -p brightfield-shell --bin brightfield-shell)
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
BIN="${TARGET_DIR}/release/brightfield-shell"
if [ "$TARGET" != "$HOST" ]; then
  BUILD+=(--target "$TARGET")
  BIN="${TARGET_DIR}/${TARGET}/release/brightfield-shell"
fi
"${BUILD[@]}"

# ---------------------------------------------------------------------------
# The audit runs HERE: against the built executable, before anything is copied
# anywhere. Both artifacts carry this same object file, so one reading covers
# both by construction, and no staging path can be mistyped between the reading
# and the verdict.
#
# `audit_rule` doubles as the record of whether a rule ran at all. A branch that
# sets it must reach a verdict; a branch that leaves it empty says so on its own
# line and never reaches "clean", because a clean verdict from a case that
# inspected nothing is the failure this whole block is arranged to prevent.
# ---------------------------------------------------------------------------
echo "== audit: linked libraries (${BIN})"
[ -f "$BIN" ] || { echo "audit FAILED: no executable at ${BIN}"; exit 1; }
audit_ok=1
audit_rule=""
audit_lines=0
case "$TARGET" in
  *-apple-darwin)
    audit_rule="otool -L"
    # otool reads any Mach-O regardless of host arch. Skip the first line
    # (the file's own name); allow OS library dirs only.
    while IFS= read -r line; do
      audit_lines=$((audit_lines + 1))
      lib=$(echo "$line" | awk '{print $1}')
      case "$lib" in
        /usr/lib/*|/System/Library/*) ;;
        *) echo "   NON-OS LINKAGE: $lib"; audit_ok=0 ;;
      esac
    done < <(otool -L "$BIN" | tail -n +2)
    ;;
  *-linux-*)
    if [ "$TARGET" = "$HOST" ]; then
      audit_rule="ldd"
      while IFS= read -r line; do
        audit_lines=$((audit_lines + 1))
        lib=$(echo "$line" | awk '{print $1}')
        case "$lib" in
          linux-vdso*|ld-linux*|/lib*/ld-linux*) ;;
          libc.so*|libm.so*|libdl.so*|libpthread.so*|librt.so*|libgcc_s.so*|libutil.so*) ;;
          *) echo "   NON-OS LINKAGE: $line"; audit_ok=0 ;;
        esac
      done < <(ldd "$BIN")
    else
      echo "   NOT AUDITED (cross build: ldd needs the target OS — run it there)"
    fi
    ;;
  *)
    echo "   NOT AUDITED (no audit rule for ${TARGET})"
    ;;
esac
if [ -n "$audit_rule" ]; then
  # Reading zero lines is a failure, not a pass. otool -L and ldd write nothing
  # to stdout when they cannot open the file they were handed, so the loop above
  # would not run once and every check below it would be satisfied by an empty
  # reading.
  [ "$audit_lines" -gt 0 ] || {
    echo "audit FAILED: ${audit_rule} listed no linked libraries for ${BIN}"; exit 1; }
  [ "$audit_ok" -eq 1 ] || { echo "audit FAILED: the binary links non-OS libraries"; exit 1; }
  echo "   clean: OS libraries only (${audit_lines} entries read)"
fi

# stage_finetype DEST LAYOUT — copy the bundle in and record what was copied.
# LAYOUT is `joined`, the extension as one file, or `split`, its Mach-O and its
# metadata trailer as two (the header's WHAT IS SIGNED says why the app needs
# that).
#
# `cp -RL` dereferences: a model fetched through a content-addressed cache is a
# tree of symlinks into that cache, and copying the links produces an artifact
# that works only on the machine that built it.
#
# The manifest is written HERE, over the staged copy, so it records the bytes
# that actually shipped rather than the bytes that were read. The application
# checks it before loading the extension; `shasum -c` reads the same file, so a
# user can check it by hand. What it detects is a bundle that changed after
# packaging — a truncated unpack, a partial copy, a stale file. It is not a
# signature: it lives in the directory it describes.
#
# The extension's install name is changed to `@rpath/…` BEFORE the manifest is
# written, so the manifest records the renamed file and whatever installs the
# bundle finds the bytes it was told to expect. The name was first chosen for a
# Homebrew formula that unpacked the tarball and had its dylibs rewritten;
# the cask installs the app untouched, but the name stays so the manifest does
# not change shape. scripts/set-extension-rpath-id.sh says why and how.
#
# The split runs after the rename, so the library carries the `@rpath/` name,
# and before the manifest, so the manifest records the two parts that ship and
# not the joined file, which does not. The library is signed after the split
# and verified strictly on its own, which is the check notarisation makes of it.
stage_finetype() {
  local dest="$1" layout="$2"
  case "$layout" in
    joined|split) ;;
    *) echo "package.sh: stage_finetype layout '${layout}' is neither joined nor split" >&2; exit 1 ;;
  esac
  [ -n "$FINETYPE_BUNDLE" ] || return 0
  cp -RL "$FINETYPE_BUNDLE" "$dest"
  scripts/set-extension-rpath-id.sh "$dest/finetype.duckdb_extension"
  if [ "$layout" = split ]; then
    scripts/split-extension.sh "$dest/finetype.duckdb_extension" "$dest"
    if [ -n "$SIGN_IDENTITY" ]; then
      codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$dest/finetype.dylib"
    else
      codesign --force --sign - "$dest/finetype.dylib"
    fi
    codesign --verify --strict "$dest/finetype.dylib" \
      || { echo "package.sh: ${dest}/finetype.dylib does not pass strict validation after signing." >&2; exit 1; }
    rm "$dest/finetype.duckdb_extension"
  fi
  rm -f "$dest/bundle-manifest.sha256"
  # Relative paths, sorted, so the manifest is identical for identical input
  # and a diff between two packaging runs means something. The manifest EXCLUDES
  # itself: the shell truncates a redirect target before the pipeline runs, so
  # an unfiltered find records the hash of an empty file that is about to stop
  # being empty, and the bundle then never matches its own manifest.
  ( cd "$dest" && find . -type f ! -name bundle-manifest.sha256 | sed 's|^\./||' | LC_ALL=C sort \
      | xargs shasum -a 256 > bundle-manifest.sha256 )
  local n
  n=$(wc -l < "$dest/bundle-manifest.sha256" | tr -d ' ')
  echo "   staged ${dest#dist/}: ${n} files, hashes recorded"
}

# stage_engine DEST — copy the pinned DuckDB CLI to DEST, bytes unchanged.
#
# Not re-signed: the executable carries the DuckDB Foundation's Developer ID
# signature with the hardened runtime, which is what codesign reads when it
# seals the app bundle around it and what notarization asks of nested code.
stage_engine() {
  local dest="$1"
  [ -n "$DUCKDB_CLI" ] || return 0
  mkdir -p "$(dirname "$dest")"
  cp "$DUCKDB_CLI/duckdb" "$dest"
  chmod 755 "$dest"
  echo "   staged ${dest#dist/}: $(du -h "$dest" | cut -f1 | tr -d ' ')"
}

# prepare_notices: build the shared third-party licence notices ONCE for this
# target (Brightfield's compiled Rust crates, bundled DuckDB's core and
# third-party C++ licences, and FineType's licence and extension crates when a
# FineType bundle is staged). stage_notices copies this tree into each artefact
# and writes that artefact's tailored README.txt.
NOTICES_CACHE=""
cleanup_notices() {
  if [ -n "${NOTICES_CACHE:-}" ]; then
    rm -rf "$NOTICES_CACHE"
  fi
}
trap cleanup_notices EXIT

prepare_notices() {
  NOTICES_CACHE="dist/${NAME}.notices"
  rm -rf "$NOTICES_CACHE"
  mkdir -p "$NOTICES_CACHE"
  python3 scripts/duckdb-managed/notices/notices.py rust "$NOTICES_CACHE/rust-crates/brightfield.txt" \
    --manifest-path crates/brightfield-shell/Cargo.toml --package brightfield-shell \
    --target "$TARGET" --home https://github.com/meridian-online/brightfield \
    --title "Brightfield"
  python3 scripts/duckdb-managed/notices/notices.py duckdb-bundled "$NOTICES_CACHE/duckdb" \
    --duckdb-release vendor/libduckdb-sys/.duckdb-release \
    --target "$TARGET" \
    ${DUCKDB_CLI:+--with-cli}
  if [ -n "$FINETYPE_BUNDLE" ]; then
    mkdir -p "$NOTICES_CACHE/finetype"
    cp "$FINETYPE_SRC/LICENSE" "$NOTICES_CACHE/finetype/LICENSE"
    python3 scripts/duckdb-managed/notices/notices.py rust "$NOTICES_CACHE/rust-crates/finetype-extension.txt" \
      --manifest-path "$FINETYPE_SRC/crates/finetype-duckdb/Cargo.toml" --package finetype_duckdb \
      --target "$TARGET" --home https://github.com/meridian-online/finetype \
      --title "FineType's DuckDB extension"
  fi
}

# stage_notices DEST EDITION: copy the prepared notices into DEST and write an
# index README.txt tailored to EDITION (`full-tarball` or `full-app`).
stage_notices() {
  local dest="$1" edition="$2"
  local index_args=()
  if [ -n "$DUCKDB_CLI" ]; then
    index_args+=(--duckdb-cli "$DUCKDB_VERSION")
  fi
  if [ -n "$FINETYPE_BUNDLE" ]; then
    index_args+=(--finetype "$FINETYPE_TAG")
  fi
  rm -rf "$dest"
  cp -R "$NOTICES_CACHE" "$dest"
  python3 scripts/duckdb-managed/notices/notices.py index "$dest" \
    --edition "$edition" --target "$TARGET" ${index_args[@]+"${index_args[@]}"}
}

echo "== notices: ${TARGET}"
prepare_notices

echo "== stage: ${STAGE}"
rm -rf "$STAGE"
mkdir -p "$STAGE/examples"
# Distributed under the product's name; the crate keeps its own.
cp "$BIN" "$STAGE/brightfield"
cp LICENSE "$STAGE/LICENSE"
cp examples/*.yaml "$STAGE/examples/"
cp -R examples/protocol "$STAGE/examples/protocol"
cp -R examples/remote "$STAGE/examples/remote"
# A Parquet to open, so the packaged examples show the file route. It is the
# reduced copy of Meridian's own published EDGAR-GLEIF crosswalk, with the
# provenance file that says what it keeps; no third-party dataset ships in the
# package.
mkdir -p "$STAGE/examples/data"
cp crates/brightfield-shell/tests/data/edgar_gleif_reduced.parquet crates/brightfield-shell/tests/data/edgar_gleif_reduced.json "$STAGE/examples/data/"
stage_finetype "$STAGE/finetype" joined
stage_engine "$STAGE/engine/duckdb"
stage_notices "$STAGE/licenses" full-tarball
cat > "$STAGE/README.txt" <<EOF
brightfield ${VERSION} (${TARGET})

One native application. No server, no webview, no language runtime, and no network
needed to run: the only thing it asks of the machine is a working graphics
driver. Nothing is sent unless you turn on usage sending in Brightfield (see
https://github.com/meridian-online/brightfield/blob/main/docs/telemetry.md);
otherwise it reaches out only when a spec names a remote source, a DuckLake
catalog or a spatial source, or when you open a gallery card that says "over
the network".

Everything under examples/ is local and self-contained EXCEPT examples/remote/,
which is where the specs that fetch are kept, so that "does this need a
connection" is a fact about a path rather than something you find out by
running one. With no connection a remote spec does not open: it exits non-zero
having named the network and the URL it could not reach, and nothing else in
here is affected.

Start on the bundled gallery:

  ./brightfield

Or run it on a bundled example:

  ./brightfield examples/bars.yaml

Open a Protocol manifest (rendered from the manifest alone, no run):

  BRIGHTFIELD_PROTOCOL_OFFLINE=1 ./brightfield examples/protocol/edgar_gleif/arcform.yaml

Open a data file — a Parquet or a CSV — as a table and a chart for its columns:

  ./brightfield examples/data/edgar_gleif_reduced.parquet

Chart the published EDGAR-GLEIF crosswalk (this one needs a connection):

  ./brightfield examples/remote/edgar-gleif-crosswalk.yaml

Unattended smoke test (renders, screenshots itself, exits; exit 0 means the
PNG landed):

  ./brightfield examples/bars.yaml --shot-after 45 --shot-out smoke.png

Flags: [SPEC.yaml] [--theme light|dark] [--flow vertical|horizontal]
       [--shot-out PATH] [--shot-after N]

licenses/ holds the third-party licence notices for the Rust crates and
bundled DuckDB compiled into brightfield (licenses/README.txt says what is
where).
EOF

# Written only when there is one, so the README never describes a directory the
# reader cannot find. The claim above — nothing here needs a connection — is
# what makes this worth spelling out: the classifier is a local model file in
# the package, not a service.
if [ -n "$FINETYPE_BUNDLE" ]; then
  cat >> "$STAGE/README.txt" <<'EOF'

finetype/ holds a semantic type classifier: the model and DuckDB extension that
let Brightfield say a column holds email addresses rather than just VARCHAR, and
check the column's values against that before drawing from it. It runs entirely
inside this package — nothing is downloaded, and deleting the directory only
costs you the labels.
EOF
fi

if [ -n "$DUCKDB_CLI" ]; then
  cat >> "$STAGE/README.txt" <<EOF

engine/duckdb is the DuckDB command-line shell, ${DUCKDB_VERSION}, the official build as
the DuckDB Foundation signed it. Brightfield hands it a Protocol's SQL steps
when you press Run on a data file, so a run needs nothing installed. It is the
second executable in this package, and Brightfield starts it only for a run.
EOF
fi

# The tarball's Mach-O is signed only when a real identity is given. With none,
# it keeps the ad-hoc signature the linker gave it — which is what ships today,
# and re-signing it ad-hoc would change the code-signing identifier for no gain.
if [ -n "$SIGN_IDENTITY" ]; then
  case "$TARGET" in
    *-apple-darwin)
      echo "== sign: ${STAGE}/brightfield"
      codesign --force --options runtime --timestamp \
        --entitlements packaging/Brightfield.entitlements \
        --sign "$SIGN_IDENTITY" "$STAGE/brightfield"
      ;;
  esac
fi

echo "== archive"
tar -czf "dist/${NAME}.tar.gz" -C dist "$NAME"
(cd dist && shasum -a 256 "${NAME}.tar.gz" > "${NAME}.tar.gz.sha256")
rm -rf "$STAGE"

case "$TARGET" in
  *-apple-darwin)
    APPSTAGE="dist/${NAME}.image"
    APP="$APPSTAGE/Brightfield Studio.app"

    echo "== bundle: ${APP}"
    rm -rf "$APPSTAGE"
    mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/examples"
    cp "$BIN" "$APP/Contents/MacOS/brightfield"
    cp packaging/Info.plist "$APP/Contents/Info.plist"
    cp packaging/Brightfield.icns "$APP/Contents/Resources/Brightfield.icns"
    cp LICENSE "$APP/Contents/Resources/LICENSE"
    cp examples/*.yaml "$APP/Contents/Resources/examples/"
    cp -R examples/protocol "$APP/Contents/Resources/examples/protocol"
    cp -R examples/remote "$APP/Contents/Resources/examples/remote"
    mkdir -p "$APP/Contents/Resources/examples/data"
    cp crates/brightfield-shell/tests/data/edgar_gleif_reduced.parquet crates/brightfield-shell/tests/data/edgar_gleif_reduced.json \
      "$APP/Contents/Resources/examples/data/"
    # Resources/, not MacOS/: an app launched from /Applications has no sibling
    # directory, and `semantic::bundle_beside` looks in both places for exactly
    # this reason.
    stage_finetype "$APP/Contents/Resources/finetype" split
    # Contents/Helpers/, the bundle's place for a helper tool: codesign seals
    # nested code there as code, where a Mach-O under Resources/ is sealed as
    # a data file.
    stage_engine "$APP/Contents/Helpers/duckdb"
    stage_notices "$APP/Contents/Resources/licenses" full-app

    # The system floor is read out of the executable rather than declared, so a
    # toolchain that moves its deployment target moves this with it. An empty
    # reading is a hard failure: LSMinimumSystemVersion is what stops the bundle
    # launching on a system its own Mach-O will not run on.
    #
    # Both load commands are read because the two darwin targets in the release
    # matrix do not agree on which one they carry. Measured on this toolchain:
    # aarch64-apple-darwin emits `LC_BUILD_VERSION` with a `minos` field,
    # x86_64-apple-darwin emits the older `LC_VERSION_MIN_MACOSX` with a
    # `version` field, and neither carries the other's. `want` is cleared at
    # every `cmd` line so a field of the same name in some later load command
    # — LC_SOURCE_VERSION also has a `version` — cannot be read as this one.
    MINOS=$(otool -l "$BIN" | awk '
      $1 == "cmd" && $2 == "LC_BUILD_VERSION"     { want = "minos";   next }
      $1 == "cmd" && $2 == "LC_VERSION_MIN_MACOSX" { want = "version"; next }
      $1 == "cmd"                                  { want = "";       next }
      want != "" && $1 == want                     { print $2; exit }
    ')
    [ -n "$MINOS" ] || {
      echo "package.sh: no macOS version floor in ${BIN} — neither" >&2
      echo "  LC_BUILD_VERSION nor LC_VERSION_MIN_MACOSX was readable, so" >&2
      echo "  LSMinimumSystemVersion cannot be set honestly." >&2
      exit 1; }
    plutil -replace CFBundleShortVersionString -string "$CRATE_VERSION" "$APP/Contents/Info.plist"
    plutil -replace CFBundleVersion -string "$CRATE_VERSION" "$APP/Contents/Info.plist"
    plutil -replace LSMinimumSystemVersion -string "$MINOS" "$APP/Contents/Info.plist"
    plutil -lint "$APP/Contents/Info.plist"

    # online.meridian.brightfield is the Mac App Store edition's. Sharing it
    # makes Finder list the two editions as one app, so a full edition that
    # carries it costs a build.
    BUNDLE_ID=$(plutil -extract CFBundleIdentifier raw "$APP/Contents/Info.plist")
    [ "$BUNDLE_ID" != online.meridian.brightfield ] || {
      echo "package.sh: ${APP} names the Store edition's bundle identifier," >&2
      echo "  online.meridian.brightfield; the full edition needs its own." >&2
      exit 1; }

    # Finder shows CFBundleDisplayName only when it matches the bundle's file
    # name, and the Dock and Spotlight read the plist, so a name that differs
    # from the file's would show the app under two names.
    for key in CFBundleName CFBundleDisplayName; do
      BUNDLE_NAME=$(plutil -extract "$key" raw "$APP/Contents/Info.plist")
      [ "$BUNDLE_NAME" = "$(basename "$APP" .app)" ] || {
        echo "package.sh: ${key} is '${BUNDLE_NAME}', but the bundle is ${APP}." >&2
        exit 1; }
    done

    # CFBundleIconFile is a name, not a path, and a name that resolves to
    # nothing costs an icon rather than a build. Resolve it here so it costs a
    # build instead.
    ICON=$(plutil -extract CFBundleIconFile raw "$APP/Contents/Info.plist")
    [ -f "$APP/Contents/Resources/${ICON}.icns" ] || {
      echo "package.sh: CFBundleIconFile '${ICON}' resolves to no .icns under" >&2
      echo "  ${APP}/Contents/Resources." >&2
      exit 1; }

    echo "== sign: ${APP}"
    if [ -n "$SIGN_IDENTITY" ]; then
      codesign --force --options runtime --timestamp \
        --entitlements packaging/Brightfield.entitlements --sign "$SIGN_IDENTITY" "$APP"
    else
      codesign --force --entitlements packaging/Brightfield.entitlements --sign - "$APP"
    fi
    codesign --verify --strict "$APP"

    STAPLED=""
    if [ -n "$SIGN_IDENTITY" ] && [ -n "$NOTARY_PROFILE" ]; then
      echo "== notarize: ${APP}"
      ZIP="dist/${NAME}.submission.zip"
      rm -f "$ZIP"
      # ditto -c -k --keepParent is the form notarytool accepts: a zip that
      # preserves the bundle's symlinks, extended attributes and top directory.
      ditto -c -k --keepParent "$APP" "$ZIP"
      notary_xcrun notarytool submit "$ZIP" --keychain-profile "$NOTARY_PROFILE" \
        ${NOTARY_KEYCHAIN:+--keychain "$NOTARY_KEYCHAIN"} --wait
      notary_xcrun stapler staple "$APP"
      rm -f "$ZIP"
      STAPLED=1
    fi

    # syspolicy_check is the local gate: it reads the ticket off the bundle and
    # reaches a verdict without a network round trip, which is what disqualifies
    # `stapler validate` (an online check) and `spctl --assess` (which accepted a
    # bundle whose ticket file had been removed).
    #
    # It is a gate only once a ticket is supposed to be there. An ad-hoc build
    # has none by design, so its verdict is printed and not acted on.
    if command -v syspolicy_check >/dev/null 2>&1; then
      echo "== distribution check: ${APP}"
      sp_status=0
      syspolicy_check distribution "$APP" || sp_status=$?
      if [ -n "$STAPLED" ]; then
        [ "$sp_status" -eq 0 ] || {
          echo "package.sh: syspolicy_check distribution failed (${sp_status}) on a" >&2
          echo "  notarized and stapled bundle. Do not ship this image." >&2
          exit 1; }
      else
        echo "   (unsigned build: reported, not gated — exit ${sp_status})"
      fi
    else
      if [ -n "$STAPLED" ]; then
        echo "package.sh: syspolicy_check is required to verify a notarized and stapled bundle." >&2
        exit 1
      fi
      echo "== distribution check: skipped (no syspolicy_check on this machine; unsigned build)"
    fi

    # The alias a stranger drags the bundle onto. A symlink is what Finder
    # renders as the Applications folder on a mounted image.
    ln -s /Applications "$APPSTAGE/Applications"

    echo "== image: dist/${NAME}.dmg"
    # -format ULFO is pinned: it is the LZFSE-compressed UDIF format, and it
    # produced a smaller image than UDZO over the same payload when the two were
    # measured against each other. Nothing in this repo reddens if the flag is
    # dropped, so it is commented here rather than left to look incidental.
    #
    # -size is pinned for a harder reason. Left to size the volume from
    # -srcfolder on its own, hdiutil failed intermittently on this payload with
    # "create failed - No space left on device" partway through copying the
    # executable — on inputs identical to a run that had just succeeded. So the
    # volume is sized from the staged bytes plus headroom for the filesystem's
    # own metadata. ULFO is a compressed read-only conversion, and unused blocks
    # do not survive it.
    rm -f "dist/${NAME}.dmg"
    stage_kb=$(du -sk "$APPSTAGE" | awk '{print $1}')
    scripts/hdiutil-limited.sh create -volname "Brightfield Studio" -srcfolder "$APPSTAGE" \
      -size "$((stage_kb + 65536))k" -format ULFO -ov "dist/${NAME}.dmg"
    (cd dist && shasum -a 256 "${NAME}.dmg" > "${NAME}.dmg.sha256")
    rm -rf "$APPSTAGE"
    ;;
esac

echo "== done"
ls -lh "dist/${NAME}.tar.gz" "dist/${NAME}.tar.gz.sha256"
echo "verify air-gapped: scripts/verify-airgapped.sh dist/${NAME}.tar.gz"
if [ -f "dist/${NAME}.dmg" ]; then
  ls -lh "dist/${NAME}.dmg" "dist/${NAME}.dmg.sha256"
  echo "verify air-gapped: scripts/verify-airgapped.sh dist/${NAME}.dmg"
fi
