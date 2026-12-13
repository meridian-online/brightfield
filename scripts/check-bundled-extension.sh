#!/usr/bin/env bash
# Refuse a FineType bundle that would not load.
#
#   scripts/check-bundled-extension.sh BUNDLE_DIR [EXPECTED_PLATFORM] [EXPECTED_VERSION]
#
# A bundle is three things and this reads all of them:
#
#   finetype.duckdb_extension   the DuckDB loadable extension, or the same
#                               file in two parts (see THE SPLIT LAYOUT below)
#   model/                      what FINETYPE_MODEL_DIR is pointed at, including
#                               model2vec/ (loaded unconditionally) and, when
#                               the config names one, the optional second
#                               encoder in `value_embed_model`
#   taxonomy-schemas.json       one JSON Schema per label, for value checking
#
# THIS IS A PRE-FLIGHT AND NOT THE EVIDENCE. It reads a file tree and a
# metadata trailer; it never asks whether the bundle LOADS, and a file list
# cannot be made to. The evidence that a release carries a working type source
# is scripts/check-artifact-type-source.sh running the packaged binary's
# `--check-type-source` against the unpacked artefact, which loads the
# extension, loads the model and puts a label on a column. That distinction is
# not academic: a bundle assembled to satisfy an earlier version of the list
# below passed here and then failed to load. Do not add a filename here and
# conclude the bundle works.
#
# Two callers, one reading. scripts/package.sh runs it over the bundle it is
# about to stage, with the DuckDB platform name for the target being packaged;
# scripts/verify-airgapped.sh runs it over the bundle it found INSIDE a built
# artifact, with no platform argument (the artifact does not know which target
# it is, and package.sh already decided). Neither re-implements the trailer
# offsets, which is the point of the file.
#
# WHAT EACH CHECK IS FOR — none of these is a formality:
#
#   The metadata trailer. DuckDB will not LOAD a shared library that was never
#   stamped, and the failure surfaces at runtime as an extension that simply
#   is not there.
#
#   C_STRUCT or C_STRUCT_UNSTABLE. C_STRUCT is DuckDB's stable C API, where the
#   stamped DuckDB version is a floor. C_STRUCT_UNSTABLE is DuckDB's unstable
#   v2 C API (used by FineType v0.6.69+ for function metadata and built-in
#   system-catalog table macros), which loads only on the exact DuckDB release
#   it was built for; `semantic::check_abi` enforces exact version equality for
#   C_STRUCT_UNSTABLE at load time. Other ABIs (such as CPP) remain refused.
#
#   The platform. Cross-packaging is the failure mode: a packaging run on an
#   arm64 machine that produces the x86_64 artifact with an arm64 extension in
#   it yields a tarball that fails on every machine it was built FOR and works
#   on the one machine it will never be tested on.
#
#   The version, when the caller declares one. scripts/package.sh passes the
#   tag from packaging/finetype-pin.env, so the extension's own version stamp
#   — written by FineType's build, not by anything in this repository — is
#   compared against the pin. Without that the pin is a string two scripts
#   agree about, and a bundle assembled from some other release stages happily
#   under a declaration that says otherwise. scripts/verify-airgapped.sh
#   passes no version: it reads a bundle inside a built artifact and the
#   packaging run already made that comparison against the pin of the commit
#   that built it, which is not necessarily the pin of the checkout reading it.
#
#   Symlinks. A model fetched through a content-addressed cache is a tree of
#   links into that cache. `cp -R` copies the links; the artifact then works
#   perfectly on the packaging machine and nowhere else, so no amount of
#   testing where it was built will show it.
#
#   The manifest, when the bundle carries one. scripts/package.sh records a
#   hash per staged file; a mismatch means the artifact is not carrying the
#   bytes that were packaged. It is not a signature — it sits in the directory
#   it describes — and a bundle nobody has packaged has none, so the check is
#   conditional on its presence and strict once it is there.
#
# THE SPLIT LAYOUT. The app ships the extension as two files, because
# codesign cannot sign a file with bytes after its Mach-O and DuckDB puts its
# metadata trailer exactly there:
#
#   finetype.dylib                     the Mach-O alone, signed
#   finetype.duckdb_extension.trailer  the trailer, as data
#
# scripts/split-extension.sh makes them and the engine joins them before LOAD.
# The layouts are told apart as the engine tells them apart: the joined file
# wins when it is there, and otherwise either part makes the bundle split, so a
# bundle that lost one part is refused naming it rather than as a bundle with
# no extension. In a split bundle the stamp is read from the trailer file, and
# the library must pass `codesign --verify --strict` on its own: that is the
# property the split exists to give the app, and a library that has lost it
# would sink notarisation while loading fine here. codesign is a macOS tool, so
# a split bundle read where there is none is refused rather than passed
# unverified.
#
# WHAT IT DOES NOT CHECK, AND SHOULD: the extension's own load commands. This
# reads the metadata trailer and the file tree; it never asks what the shared
# library needs in order to load. An extension linking a non-system dylib — a
# vendored OpenSSL, a Homebrew libomp — would pass every check here and fail to
# open on a machine that does not have it, which is the same shape of failure as
# the symlink case above and is caught by none of the same checks.
#
# Measured on the extension this branch bundles, so the gap is recorded rather
# than asserted: its five LC_LOAD_DYLIB entries are all system paths
# (Security, SystemConfiguration, CoreFoundation, libiconv, libSystem), so that
# artifact is portable. What it does carry is an LC_ID_DYLIB of
# `<builder>/finetype/target/release/deps/libfinetype.dylib` — the file's own
# install name, not a dependency it loads, so it does not stop the extension
# opening anywhere. It does put an absolute path from the build machine inside a
# public release artifact.
#
# Adding the check is a separate piece of work: it needs an OS allowlist per
# target, which scripts/package.sh already maintains for the executable and
# which would have to be shared rather than duplicated.
#
# WHAT IT DOES NOT CHECK: that the model is a model. A file of the right name
# and the wrong bytes passes here (unless a manifest contradicts it) and is
# caught at runtime by the canary in
# `brightfield_engine::semantic::FinetypeBundle::open`, which makes the loaded
# extension classify three email addresses before the bundle is accepted. It
# also does not compare the trailer's DuckDB version against the DuckDB this
# workspace links — only the linked library knows its own version, so that
# comparison lives in `semantic::check_abi`.
set -euo pipefail

BUNDLE="${1:?usage: scripts/check-bundled-extension.sh BUNDLE_DIR [EXPECTED_PLATFORM] [EXPECTED_VERSION]}"
WANT_PLATFORM="${2:-}"
WANT_VERSION="${3:-}"

fail() { echo "check-bundled-extension: $*" >&2; exit 1; }

[ -d "$BUNDLE" ] || fail "no such directory: ${BUNDLE}"

# The layout, decided the way `brightfield_engine::semantic::FinetypeBundle::open`
# decides it. STAMPED is the file whose last 512 bytes are the trailer.
EXT="${BUNDLE}/finetype.duckdb_extension"
SPLIT_LIBRARY=finetype.dylib
SPLIT_TRAILER=finetype.duckdb_extension.trailer
if [ ! -f "$EXT" ] && { [ -f "${BUNDLE}/${SPLIT_LIBRARY}" ] || [ -f "${BUNDLE}/${SPLIT_TRAILER}" ]; }; then
  layout="split"
  extension_files="${SPLIT_LIBRARY} ${SPLIT_TRAILER}"
  STAMPED="${BUNDLE}/${SPLIT_TRAILER}"
else
  layout="joined"
  extension_files=finetype.duckdb_extension
  STAMPED="$EXT"
fi

# WHAT THE LOADER OPENS, NOT WHAT THE CONFIG DECLARES, and the difference cost
# a review round. `model2vec/` is loaded unconditionally by FineType's model
# loader — it is not named anywhere in the model's config and it is not
# optional — while `value_embed_model` names a SECOND, optional encoder that a
# single-encoder model does not have at all.
#
# A previous revision of this file had it exactly backwards: it dropped the
# mandatory directory from this list because the config does not mention it,
# and required the optional one because the config does. A bundle assembled to
# satisfy that check passed here and then failed to load, with the loader
# reporting `Model2Vec resources not found. Checked: model_dir/model2vec/,
# models/model2vec/`. Measured by an independent review pass against a real
# extension, a real model and a real catalogue.
#
# The lesson is not the two filenames. It is that a required-file list derived
# from a model's own declaration cannot see what the code that consumes it
# opens, and a list is the wrong primary evidence either way — see the note at
# the foot of this comment block and scripts/check-artifact-type-source.sh,
# which runs the binary.
# shellcheck disable=SC2086  # extension_files is a list of fixed names
for required in \
  $extension_files \
  model/model.safetensors \
  model/config.json \
  model/label_map.json \
  model/model2vec/model.safetensors \
  model/model2vec/tokenizer.json \
  taxonomy-schemas.json
do
  [ -f "${BUNDLE}/${required}" ] || fail "${BUNDLE} carries no ${required}"
done

# The optional second encoder. ABSENT IS VALID — FineType's loader returns
# "no value encoder" for a model whose config does not name one, so refusing
# that would be this check asserting a property the product does not have. Named
# and missing is not valid: the loader would go looking for a directory the
# bundle does not carry.
embed=$(sed -n 's/.*"value_embed_model"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
  "${BUNDLE}/model/config.json" | head -1)
if [ -n "$embed" ]; then
  case "$embed" in
    */*|..|.) fail "${BUNDLE}/model/config.json declares value_embed_model '${embed}', which is \
a path rather than a directory name beside the model" ;;
  esac
  for required in model.safetensors tokenizer.json; do
    [ -f "${BUNDLE}/model/${embed}/${required}" ] \
      || fail "${BUNDLE} carries no model/${embed}/${required}, which model/config.json names \
through value_embed_model"
  done
fi

# Self-containedness. -type l finds symlinks whether or not they resolve, so a
# link that happens to work on this machine still fails.
strays=$(find "$BUNDLE" -type l | wc -l | tr -d ' ')
if [ "$strays" -ne 0 ]; then
  find "$BUNDLE" -type l | sed 's/^/  /' >&2
  fail "${strays} symlink(s) inside the bundle — it is not self-contained (use cp -RL)"
fi

# The DuckDB metadata trailer: the last 512 bytes are eight 32-byte NUL-padded
# ASCII fields written LAST-FIRST, then 256 bytes of signature space. Field 1
# (the magic, "4") therefore lands at offset 224, and below it sit the platform
# (192), the DuckDB version (160), the extension version (128) and the ABI type
# (96). `brightfield_engine::semantic::read_stamp` reads the same offsets.
field() { tail -c 512 "$STAMPED" | dd bs=1 skip="$1" count=32 2>/dev/null | tr -d '\0'; }

size=$(wc -c < "$STAMPED" | tr -d ' ')
[ "$size" -ge 512 ] || fail "${STAMPED} is ${size} bytes — shorter than the metadata trailer"

magic=$(field 224)
[ "$magic" = "4" ] || fail "${STAMPED} carries no DuckDB metadata trailer (magic '${magic}'); \
an unstamped shared library will not LOAD"

abi=$(field 96)
case "$abi" in
  C_STRUCT|C_STRUCT_UNSTABLE) ;;
  *) fail "${STAMPED} declares ABI '${abi}', not C_STRUCT or C_STRUCT_UNSTABLE — only DuckDB's C API ABIs are accepted" ;;
esac

platform=$(field 192)
version=$(field 128)
duckdb_version=$(field 160)

# The split library, signed on its own. Strict, because notarisation reads it
# strictly: a signature that verifies only leniently is one Apple refuses.
layout_note="joined"
if [ "$layout" = split ]; then
  command -v codesign >/dev/null 2>&1 \
    || fail "${BUNDLE} is a split bundle and codesign is not on PATH to verify ${SPLIT_LIBRARY} \
(it is a macOS tool)"
  codesign --verify --strict "${BUNDLE}/${SPLIT_LIBRARY}" 2>&1 | sed 's/^/  /' >&2 \
    || fail "${BUNDLE}/${SPLIT_LIBRARY} does not pass codesign --verify --strict, so the app \
carrying it would not notarise"
  layout_note="split, ${SPLIT_LIBRARY} verifies"
fi

# The manifest scripts/package.sh writes over the staged copy. Absent for a
# locally assembled bundle nobody has packaged, which is why this is
# conditional; present and disagreeing means the artifact is not carrying the
# bytes that were packaged, which no other check here can see. The application
# verifies the same file before it loads the extension.
manifest="${BUNDLE}/bundle-manifest.sha256"
manifest_note="no manifest"
if [ -f "$manifest" ]; then
  lines=$(grep -c . "$manifest" || true)
  [ "${lines:-0}" -gt 0 ] || fail "${manifest} names no files, so it verifies nothing"
  ( cd "$BUNDLE" && shasum -a 256 -c --status bundle-manifest.sha256 ) \
    || fail "${BUNDLE} does not match its own manifest — the bundle is not the one that \
was packaged (run 'shasum -a 256 -c bundle-manifest.sha256' in it to see which file)"
  manifest_note="${lines} files match the manifest"
fi

if [ -n "$WANT_PLATFORM" ] && [ "$platform" != "$WANT_PLATFORM" ]; then
  fail "${STAMPED} is built for '${platform}' and this artifact needs '${WANT_PLATFORM}' — \
DuckDB would refuse to load it on every machine the artifact is for"
fi

# Compared with a leading `v` stripped from both sides, because a git tag
# carries one and a DuckDB extension version stamp does not have to. Nothing
# else is normalised: a stamp of `0.6.57` under a pin of `v0.6.58` is the
# defect this exists to catch, and a tolerant comparison would let it through.
if [ -n "$WANT_VERSION" ]; then
  want_core="${WANT_VERSION#v}"
  have_core="${version#v}"
  [ "$want_core" = "$have_core" ] || fail "${STAMPED} is stamped version '${version}' and the pin in \
packaging/finetype-pin.env declares '${WANT_VERSION}' — this bundle is not the FineType release \
this repository says it stages"
fi

if [ "$abi" = "C_STRUCT_UNSTABLE" ]; then
  duckdb_label="DuckDB ${duckdb_version} (exact)"
else
  duckdb_label="DuckDB floor ${duckdb_version}"
fi
echo "check-bundled-extension: finetype ${version}, ${abi}, ${platform}, ${duckdb_label}, ${layout_note}, no symlinks, ${manifest_note}."
