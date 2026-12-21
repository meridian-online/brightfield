# Compare a vendored crate with the one crates.io publishes. Sourced, not run,
# by scripts/check-vendored-libduckdb-sys.sh and scripts/check-vendored-winit.sh,
# which set, beside HERE (the scripts directory):
#
#   CRATE, VERSION  the crate, vendored in vendor/$CRATE
#   CRATE_SHA256    the sha256 crates.io's index records for its archive
#   CHANGED         the files vendor/$CRATE/BRIGHTFIELD.patch changes
#   ADDED           the files Brightfield added, the patch among them
#   LEFT_OUT        published files the vendored copy does without
#
# It exits 1 on any difference those do not account for.
VENDORED="${HERE}/../vendor/${CRATE}"
URL="https://static.crates.io/crates/${CRATE}/${CRATE}-${VERSION}.crate"

fail() { echo "check-vendored-${CRATE}: $*" >&2; exit 1; }

[ -d "$VENDORED" ] || fail "no vendored crate at ${VENDORED}"

SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT

sha256_of() { shasum -a 256 "$1" | awk '{print $1}'; }

# The published archive is kept in the target directory, so a warm run needs no
# network. A kept copy is hashed on each use, and one that does not match is
# downloaded again. A new copy is hashed before it is moved into place.
CACHE="${CARGO_TARGET_DIR:-${HERE}/../target}/vendored-crates"
ARCHIVE="${CACHE}/${CRATE}-${VERSION}.crate"
if [ ! -f "$ARCHIVE" ] || [ "$(sha256_of "$ARCHIVE")" != "$CRATE_SHA256" ]; then
  mkdir -p "$CACHE"
  curl -fsSL --retry 3 -o "${SCRATCH}/download" "$URL" || fail "could not download ${URL}"
  got=$(sha256_of "${SCRATCH}/download")
  [ "$got" = "$CRATE_SHA256" ] || fail "${URL} has sha256 ${got}, not the published ${CRATE_SHA256}"
  staged=$(mktemp "${ARCHIVE}.XXXXXX")
  cp "${SCRATCH}/download" "$staged"
  mv -f "$staged" "$ARCHIVE"
fi
tar -xzf "$ARCHIVE" -C "$SCRATCH"
PUBLISHED="${SCRATCH}/${CRATE}-${VERSION}"
# -V none: no backup file, from GNU patch and from macOS's alike. The crate
# ships a Cargo.toml.orig of its own, which a backup would overwrite.
(cd "$PUBLISHED" && patch -s -p0 -V none < "${VENDORED}/BRIGHTFIELD.patch") \
  || fail "BRIGHTFIELD.patch does not apply to the published crate"
patched=$(grep -E '^\+\+\+ ' "${VENDORED}/BRIGHTFIELD.patch" | awk '{print $2}' | sort | tr '\n' ' ')
[ "$patched" = "$(printf '%s\n' $CHANGED | sort | tr '\n' ' ')" ] \
  || fail "BRIGHTFIELD.patch changes '${patched}', not the files listed as changed: ${CHANGED}"

listed() { case " $2 " in *" $1 "*) return 0 ;; esac; return 1; }

problems=0
while IFS= read -r -d '' file; do
  rel=${file#"${PUBLISHED}/"}
  if listed "$rel" "$LEFT_OUT"; then
    continue
  fi
  if [ ! -f "${VENDORED}/${rel}" ]; then
    echo "missing from the vendored crate: ${rel}" >&2
    problems=$((problems + 1))
  elif ! cmp -s "$file" "${VENDORED}/${rel}"; then
    if listed "$rel" "$CHANGED"; then
      echo "differs from the published file with BRIGHTFIELD.patch applied: ${rel}" >&2
    else
      echo "differs from the published crate: ${rel}" >&2
    fi
    problems=$((problems + 1))
  fi
done < <(find "$PUBLISHED" -type f -print0)

while IFS= read -r -d '' file; do
  rel=${file#"${VENDORED}/"}
  if [ ! -e "${PUBLISHED}/${rel}" ] && ! listed "$rel" "$ADDED"; then
    echo "not in the published crate, and not listed as added: ${rel}" >&2
    problems=$((problems + 1))
  fi
done < <(find "$VENDORED" -type f -print0)

for rel in $ADDED; do
  [ -f "${VENDORED}/${rel}" ] || { echo "listed as added but missing: ${rel}" >&2; problems=$((problems + 1)); }
done

[ "$problems" -eq 0 ] || fail "${problems} difference(s) from crates.io's ${CRATE} ${VERSION} beyond Brightfield's change"
echo "vendor/${CRATE} is crates.io's ${CRATE} ${VERSION} (sha256 ${CRATE_SHA256}) with BRIGHTFIELD.patch applied to ${CHANGED}, and ${ADDED} added"
