#!/usr/bin/env bash
# Check the Mac App Store package scripts/package-store.sh makes.
#
#   scripts/package-store-selftest.sh           build the package ad-hoc, then check it
#   scripts/package-store-selftest.sh APP       check the Brightfield.app at APP
#
# BRIGHTFIELD_STORE_APP, when set, names APP in place of the argument, so the
# `package-store-selftest` step checks a package a workflow signed for the
# Store rather than building its own.
#
# What it requires of the bundle:
#
#   - the app's signature carries exactly the five entitlements
#     packaging/store/Brightfield.entitlements names, plus the application and
#     team identifiers when a provisioning profile is embedded;
#   - each helper's carries exactly app-sandbox and inherit;
#   - Contents/Helpers/duckdb is the pinned DuckDB build: its --version prints
#     what DuckDB v2.0.1's release prints, which arc checks, and its built-in
#     FineType answers finetype_version() matching packaging/finetype-pin.env;
#   - no .duckdb_extension file is anywhere in the bundle;
#   - no program or library in the bundle imports a CGS or SLS function, the
#     private window server interfaces App Review refuses;
#   - Brightfield and its helper copy link Meridian's DuckDB by @rpath and find
#     it in Contents/Frameworks;
#   - FineType's manifest names files, none of them an extension file, and
#     they hash as recorded;
#   - running the bundle under macOS App Sandbox with --check-type-source brings
#     up the built-in FineType extension, semantically types a multi-column CSV
#     (coordinates, country names, mixed numeric/sentinel values) through the
#     own-files Protocol path, and surfaces the failed-cast rows in
#     airports__failed;
#   - Resources/licenses carries the third-party notices: GEOS's and
#     libmariadb's LGPL-2.1 texts, and SOURCE.txt files naming each library in
#     Frameworks and the commit its source is at; the C libraries' licences
#     (including libpq); and the Rust crates compiled into Brightfield, into
#     the library with FineType and into FineType's command line;
#   - Info.plist names the Store edition's identifier,
#     online.meridian.brightfield, not the full edition's;
#   - Info.plist answers App Store Connect's encryption question, declares
#     LSApplicationCategoryType as public.app-category.productivity to match
#     the Store listing's Primary Category, and its LSMinimumSystemVersion is
#     no lower than any binary in the bundle needs, and at least 12.0 when no
#     binary carries an Intel slice;
#   - codesign --verify --strict --deep passes on the app.
#
# Then it shows the checks can fail: a copy of the bundle with one helper
# re-signed with the app's entitlements, a copy carrying an extension file, a
# copy whose GEOS notice is gone, a copy declaring macOS 11.0, a copy carrying
# the full edition's identifier, a copy declaring the wrong category, and a
# copy with a helper that imports a private function are each refused.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
EXPECTED_VERSION="v2.0.1 (Cyanoptera) 8d78114e90"
FINETYPE_TAG="$("$ROOT/scripts/finetype-pin.sh" --tag)"
EXPECTED_FINETYPE="finetype ${FINETYPE_TAG#v}"
APP_KEYS="com.apple.security.app-sandbox com.apple.security.files.bookmarks.app-scope com.apple.security.files.downloads.read-write com.apple.security.files.user-selected.read-write com.apple.security.network.client"
PROFILE_KEYS="com.apple.application-identifier com.apple.developer.team-identifier"
HELPER_KEYS="com.apple.security.app-sandbox com.apple.security.inherit"
HELPERS="brightfield-helper duckdb finetype"

APP="${BRIGHTFIELD_STORE_APP:-${1:-}}"
if [ -z "$APP" ]; then
  "$ROOT/scripts/package-store.sh" || { echo "package-store-selftest: scripts/package-store.sh failed" >&2; exit 1; }
  APP="$ROOT/dist/store/Brightfield.app"
fi
[ -d "$APP/Contents" ] || { echo "package-store-selftest: no app bundle at ${APP}" >&2; exit 1; }

SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/bf-store-selftest.XXXXXX")"
trap 'rm -rf "$SCRATCH"' EXIT

# The entitlement keys in PATH's signature whose value is true or a string,
# sorted and on one line.
entitlement_keys() {
  codesign -d --entitlements - --xml "$1" 2>/dev/null | python3 -I -c '
import plistlib, sys
data = sys.stdin.buffer.read()
ents = plistlib.loads(data) if data.strip() else {}
print(" ".join(sorted(k for k, v in ents.items() if v is True or isinstance(v, str))))
'
}

sorted_words() { tr ' ' '\n' <<<"$*" | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//'; }

# at_least A B: A is version B or later.
at_least() { [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -1)" = "$2" ]; }

# The macOS floor in a Mach-O's LC_BUILD_VERSION, or nothing.
macho_floor() {
  otool -l "$1" 2>/dev/null | awk '
    $1 == "cmd" && $2 == "LC_BUILD_VERSION" { want = 1; next }
    $1 == "cmd"                             { want = 0; next }
    want && $1 == "minos"                   { print $2; exit }'
}

# check APP: print "ok"/"FAIL" lines; exit 1 if any check failed.
check() {
  local app="$1" failed=0 want got helper
  ok() { echo "ok   $*"; }
  bad() { echo "FAIL $*"; failed=1; }

  want="$APP_KEYS"
  if [ -f "$app/Contents/embedded.provisionprofile" ]; then want="$APP_KEYS $PROFILE_KEYS"; fi
  want="$(sorted_words "$want")"
  got="$(entitlement_keys "$app")"
  if [ "$got" = "$want" ]; then ok "the app's entitlements are exactly: $got"
  else bad "the app's entitlements are '$got', not '$want'"; fi

  for helper in $HELPERS; do
    local path="$app/Contents/Helpers/$helper"
    if [ ! -x "$path" ]; then bad "no helper at Contents/Helpers/$helper"; continue; fi
    got="$(entitlement_keys "$path")"
    if [ "$got" = "$(sorted_words "$HELPER_KEYS")" ]; then ok "Contents/Helpers/$helper's entitlements are exactly: $got"
    else bad "Contents/Helpers/$helper's entitlements are '$got', not app-sandbox and inherit"; fi
  done

  # A helper signed with inherit is stopped when it is started by anything but
  # a sandboxed parent, so the version is read from a copy signed with no
  # entitlements, laid out with the bundle's Frameworks beside it.
  local probe="$SCRATCH/version/Contents"
  rm -rf "$SCRATCH/version"; mkdir -p "$probe/Helpers"
  cp -R "$app/Contents/Frameworks" "$probe/Frameworks"
  cp "$app/Contents/Helpers/duckdb" "$probe/Helpers/duckdb"
  codesign --force --sign - "$probe/Helpers/duckdb" 2>/dev/null
  got="$(DUCKDB_AGENT_MODE=0 "$probe/Helpers/duckdb" --version 2>&1)"
  if [ "$got" = "$EXPECTED_VERSION" ]; then ok "Contents/Helpers/duckdb --version prints $got"
  else bad "Contents/Helpers/duckdb --version prints '$got', not '$EXPECTED_VERSION'"; fi
  mkdir -p "$SCRATCH/version-home"
  got="$(HOME="$SCRATCH/version-home" DUCKDB_AGENT_MODE=0 "$probe/Helpers/duckdb" -no-init -batch -noheader -list -c "SELECT finetype_version();" 2>&1 || true)"
  # The version is followed by the model's identity in brackets.
  if [ "${got%% (*}" = "$EXPECTED_FINETYPE" ]; then ok "Contents/Helpers/duckdb finetype_version() prints $got"
  else bad "Contents/Helpers/duckdb finetype_version() prints '$got', not '$EXPECTED_FINETYPE'"; fi
  # dyld prints the library's resolved path, with no `..` and through /private.
  local frameworks loaded
  frameworks="$(cd "$probe/Frameworks" && pwd -P)"
  loaded="$(DYLD_PRINT_LIBRARIES=1 DUCKDB_AGENT_MODE=0 "$probe/Helpers/duckdb" --version 2>&1 | grep 'libduckdb.dylib' || true)"
  if [ "$(wc -l <<<"$loaded" | tr -d ' ')" = 1 ] && [[ "$loaded" == *" $frameworks/libduckdb.dylib" ]]; then
    ok "Contents/Helpers/duckdb loads libduckdb.dylib from Contents/Frameworks"
  else bad "Contents/Helpers/duckdb does not load libduckdb.dylib from Contents/Frameworks"; fi

  got="$(find "$app" -name '*.duckdb_extension')"
  if [ -z "$got" ]; then ok "no .duckdb_extension file in the bundle"
  else bad "extension files in the bundle: $got"; fi

  # App Review scans every binary for these, called or not (vendor/winit's
  # BRIGHTFIELD.md). A binary nm cannot read fails rather than passing unread.
  local macho imports private="" scanned=0
  while IFS= read -r macho; do
    file -b "$macho" | grep -q 'Mach-O' || continue
    if ! imports="$(nm -u "$macho" 2>/dev/null)"; then
      private="$private ${macho#"$app"/}:unreadable"; continue
    fi
    scanned=$((scanned + 1))
    got="$(grep -oE '(^|[[:space:]])_(CGS|SLS)[A-Z][A-Za-z0-9_]*' <<<"$imports" | sort -u | tr -d ' \t' | tr '\n' ' ')"
    if [ -n "$got" ]; then private="$private ${macho#"$app"/}:${got% }"; fi
  done < <(find "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Frameworks" -type f 2>/dev/null)
  if [ -z "$private" ] && [ "$scanned" -gt 0 ]; then ok "none of the bundle's $scanned binaries imports a private CGS or SLS function"
  else bad "private window server imports in $scanned binaries read:${private:- no binary found}"; fi

  local exe
  for exe in "$app/Contents/MacOS/brightfield" "$app/Contents/Helpers/brightfield-helper"; do
    if otool -L "$exe" | grep -q '@rpath/libduckdb.dylib' \
       && otool -l "$exe" | grep -A2 LC_RPATH | grep -q '@executable_path/../Frameworks'; then
      ok "${exe#"$app"/} links @rpath/libduckdb.dylib with the rpath @executable_path/../Frameworks"
    else bad "${exe#"$app"/} does not link Meridian's DuckDB from Contents/Frameworks"; fi
  done
  if [ -f "$app/Contents/Frameworks/libduckdb.dylib" ]; then ok "Contents/Frameworks holds libduckdb.dylib"
  else bad "no Contents/Frameworks/libduckdb.dylib"; fi

  local ft="$app/Contents/Resources/finetype" manifest
  manifest="$ft/bundle-manifest.sha256"
  if [ ! -s "$manifest" ]; then bad "no FineType manifest at Resources/finetype/bundle-manifest.sha256"
  elif grep -Eq '  (finetype\.duckdb_extension|finetype\.dylib|finetype\.duckdb_extension\.trailer)$' "$manifest"; then
    bad "FineType's manifest names an extension file"
  elif ! grep -q '  model/model.safetensors$' "$manifest" || ! grep -q '  taxonomy-schemas.json$' "$manifest"; then
    bad "FineType's manifest does not name the model and the catalogue"
  elif (cd "$ft" && shasum -a 256 -c --quiet bundle-manifest.sha256 >/dev/null 2>&1); then
    ok "FineType's manifest names $(wc -l < "$manifest" | tr -d ' ') files, no extension file, and they hash as recorded"
  else bad "a file in Resources/finetype does not hash as its manifest records"; fi

  local notices="$app/Contents/Resources/licenses" lib named=1 file
  if [ -f "$notices/README.txt" ]; then ok "Resources/licenses/README.txt says what the notices are"
  else bad "no Resources/licenses/README.txt"; fi
  if grep -q 'GNU LESSER GENERAL PUBLIC LICENSE' "$notices/GEOS/COPYING" 2>/dev/null \
     && grep -q 'Version 2.1' "$notices/GEOS/COPYING"; then ok "Resources/licenses/GEOS/COPYING is the LGPL version 2.1"
  else bad "Resources/licenses/GEOS/COPYING is missing or is not the LGPL version 2.1"; fi
  for lib in "$app"/Contents/Frameworks/libgeos*.dylib; do
    grep -qF "Contents/Frameworks/$(basename "$lib")" "$notices/GEOS/SOURCE.txt" 2>/dev/null || named=0
  done
  if [ "$named" = 1 ] && grep -Eq 'libgeos/geos/tree/[0-9a-f]{40}' "$notices/GEOS/SOURCE.txt" \
     && grep -q 'OFFER OF THE SOURCE' "$notices/GEOS/SOURCE.txt"; then
    ok "Resources/licenses/GEOS/SOURCE.txt names each GEOS library, its source's commit, and the offer of it"
  else bad "Resources/licenses/GEOS/SOURCE.txt does not name each GEOS library in Frameworks, its source's commit and the offer"; fi
  if grep -q 'GNU LESSER GENERAL PUBLIC LICENSE' "$notices/libmariadb/COPYING" 2>/dev/null \
     && grep -q 'Version 2.1' "$notices/libmariadb/COPYING"; then ok "Resources/licenses/libmariadb/COPYING is the LGPL version 2.1"
  else bad "Resources/licenses/libmariadb/COPYING is missing or is not the LGPL version 2.1"; fi
  local mariadb_named=1 mariadb_libs=0
  for lib in "$app"/Contents/Frameworks/libmariadb*.dylib; do
    [ -f "$lib" ] || continue
    mariadb_libs=$((mariadb_libs + 1))
    grep -qF "Contents/Frameworks/$(basename "$lib")" "$notices/libmariadb/SOURCE.txt" 2>/dev/null || mariadb_named=0
  done
  if [ "$mariadb_libs" -gt 0 ] && [ "$mariadb_named" = 1 ] \
     && grep -Eq 'mariadb-corporation/mariadb-connector-c/tree/[0-9a-f]{40}' "$notices/libmariadb/SOURCE.txt" \
     && grep -q 'OFFER OF THE SOURCE' "$notices/libmariadb/SOURCE.txt"; then
    ok "Resources/licenses/libmariadb/SOURCE.txt names each libmariadb library, its source's commit, and the offer of it"
  else bad "Resources/licenses/libmariadb/SOURCE.txt does not name each libmariadb library in Frameworks, its source's commit and the offer"; fi
  if [ -s "$notices/c-libraries/libpq.txt" ]; then
    ok "Resources/licenses/c-libraries/libpq.txt holds libpq's licence"
  else bad "no Resources/licenses/c-libraries/libpq.txt"; fi
  if [ -n "$(find "$notices/c-libraries" -name '*.txt' 2>/dev/null)" ]; then
    ok "Resources/licenses/c-libraries holds $(find "$notices/c-libraries" -name '*.txt' | wc -l | tr -d ' ') C libraries' licences"
  else bad "no C library licences in Resources/licenses/c-libraries"; fi
  for file in brightfield finetype-in-libduckdb finetype-command-line; do
    if grep -q '^Licence: ' "$notices/rust-crates/$file.txt" 2>/dev/null; then
      ok "Resources/licenses/rust-crates/$file.txt lists $(grep -c '^Licence: ' "$notices/rust-crates/$file.txt") crates"
    else bad "no crates in Resources/licenses/rust-crates/$file.txt"; fi
  done

  # The Store's App ID and App Store Connect record name this identifier;
  # packaging/Info.plist carries the full edition's, which the Store refuses.
  got="$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist" 2>/dev/null)"
  if [ "$got" = online.meridian.brightfield ]; then ok "Info.plist's CFBundleIdentifier is online.meridian.brightfield"
  else bad "Info.plist's CFBundleIdentifier is '${got}', not online.meridian.brightfield"; fi

  # The full edition is Brightfield Studio; the Store's is plain Brightfield.
  for key in CFBundleName CFBundleDisplayName; do
    got="$(plutil -extract "$key" raw "$app/Contents/Info.plist" 2>/dev/null)"
    if [ "$got" = Brightfield ]; then ok "Info.plist's $key is Brightfield"
    else bad "Info.plist's $key is '${got}', not Brightfield"; fi
  done

  if [ "$(plutil -extract ITSAppUsesNonExemptEncryption raw "$app/Contents/Info.plist" 2>/dev/null)" = false ]; then
    ok "Info.plist sets ITSAppUsesNonExemptEncryption to false"
  else bad "Info.plist does not set ITSAppUsesNonExemptEncryption to false"; fi

  got="$(plutil -extract LSApplicationCategoryType raw "$app/Contents/Info.plist" 2>/dev/null)"
  if [ "$got" = public.app-category.productivity ]; then
    ok "Info.plist's LSApplicationCategoryType is public.app-category.productivity"
  else bad "Info.plist's LSApplicationCategoryType is '${got}', not public.app-category.productivity"; fi

  # App Store Connect refuses an Apple-silicon-only Mac app that declares a
  # floor below macOS 12.0, and a binary that needs a later macOS than the
  # bundle declares would be launched where it cannot run.
  local declared needed=0 intel=0 bin floor
  declared="$(plutil -extract LSMinimumSystemVersion raw "$app/Contents/Info.plist" 2>/dev/null)"
  while IFS= read -r bin; do
    file -b "$bin" | grep -q 'Mach-O' || continue
    floor="$(macho_floor "$bin")"
    if [ -n "$floor" ] && ! at_least "$needed" "$floor"; then needed="$floor"; fi
    if lipo -archs "$bin" 2>/dev/null | grep -qw x86_64; then intel=1; fi
  done < <(find "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Frameworks" -type f 2>/dev/null)
  if [ "$intel" = 0 ] && ! at_least "$needed" 12.0; then needed=12.0; fi
  if [ -n "$declared" ] && at_least "$declared" "$needed"; then
    ok "Info.plist's LSMinimumSystemVersion is $declared, no lower than $needed"
  else bad "Info.plist's LSMinimumSystemVersion is '${declared}', lower than the $needed the bundle needs"; fi

  if codesign --verify --strict --deep "$app" 2>"$SCRATCH/verify.txt"; then ok "codesign --verify --strict --deep passes"
  else bad "codesign --verify --strict --deep: $(tr '\n' ' ' < "$SCRATCH/verify.txt")"; fi

  return "$failed"
}

# check_sandboxed_typing APP: run --check-type-source on an ad-hoc sandboxed
# copy of APP (stripping any distribution provisioning profile so the copy can
# launch on any Mac under the exact App Sandbox entitlements) and verify that
# built-in FineType opens, classifies the multi-column CSV semantically, and
# surfaces failed-cast sentinel rows.
check_sandboxed_typing() {
  local app="$1" runtime="$SCRATCH/runtime.app" out rc=0 lib helper
  rm -rf "$runtime"
  cp -R "$app" "$runtime"
  rm -f "$runtime/Contents/embedded.provisionprofile"
  for lib in "$runtime"/Contents/Frameworks/*.dylib; do
    codesign --force --sign - "$lib" 2>/dev/null
  done
  for helper in $HELPERS; do
    codesign --force --sign - --identifier "online.meridian.brightfield.${helper}" \
      --entitlements "$ROOT/packaging/store/Helper.entitlements" \
      "$runtime/Contents/Helpers/${helper}" 2>/dev/null
  done
  codesign --force --sign - --entitlements "$ROOT/packaging/store/Brightfield.entitlements" \
    "$runtime" 2>/dev/null

  out="$("$runtime/Contents/MacOS/brightfield" --check-type-source 2>&1)" || rc=$?
  if [ "$rc" -ne 0 ]; then
    echo "FAIL sandboxed --check-type-source exited $rc: $(printf '%s' "$out" | tr '\n' ' ')"
    return 1
  fi
  if ! grep -qF "check-type-source: ${EXPECTED_FINETYPE} (" <<<"$out"; then
    echo "FAIL sandboxed --check-type-source did not report '${EXPECTED_FINETYPE}': $(printf '%s' "$out" | tr '\n' ' ')"
    return 1
  fi
  if ! grep -qF "opening airports.csv via open_any semantically typed 6/6 columns and surfaced 2 failed-cast rows in airports__failed" <<<"$out"; then
    echo "FAIL sandboxed --check-type-source did not verify CSV semantic typing and failed-cast rows: $(printf '%s' "$out" | tr '\n' ' ')"
    return 1
  fi
  echo "ok   sandboxed --check-type-source verified ${EXPECTED_FINETYPE}, multi-column CSV semantic typing, and airports__failed rows"
  return 0
}

echo "== the package: ${APP}"
check "$APP"
status=$?

echo "== sandboxed semantic typing and failed-cast surfacing"
check_sandboxed_typing "$APP" || status=1

echo "== the checks refuse a bundle whose FineType catalogue is tampered"
cp -R "$APP" "$SCRATCH/bad-finetype.app"
printf '[]\n' > "$SCRATCH/bad-finetype.app/Contents/Resources/finetype/taxonomy-schemas.json"
refused="$(check_sandboxed_typing "$SCRATCH/bad-finetype.app")"
if grep -q "^FAIL sandboxed --check-type-source" <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle with a tampered FineType catalogue passed"; status=1; fi

echo "== the checks refuse a helper signed with the app's entitlements"
cp -R "$APP" "$SCRATCH/wrong-helper.app"
codesign --force --sign - --entitlements "$ROOT/packaging/store/Brightfield.entitlements" \
  "$SCRATCH/wrong-helper.app/Contents/Helpers/duckdb" 2>/dev/null
codesign --force --sign - --entitlements "$ROOT/packaging/store/Brightfield.entitlements" \
  "$SCRATCH/wrong-helper.app" 2>/dev/null
# Each check's output is read whole: it fails, and pipefail would make a
# pipeline into grep fail with it.
refused="$(check "$SCRATCH/wrong-helper.app")"
if grep -q "^FAIL Contents/Helpers/duckdb's entitlements" <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a helper with the app's entitlements passed"; status=1; fi

echo "== the checks refuse a bundle carrying an extension file"
cp -R "$APP" "$SCRATCH/extension.app"
touch "$SCRATCH/extension.app/Contents/Resources/finetype/finetype.duckdb_extension"
refused="$(check "$SCRATCH/extension.app")"
if grep -q '^FAIL extension files in the bundle' <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle with an extension file passed"; status=1; fi

echo "== the checks refuse a bundle without GEOS's source notice"
cp -R "$APP" "$SCRATCH/no-source.app"
rm "$SCRATCH/no-source.app/Contents/Resources/licenses/GEOS/SOURCE.txt"
refused="$(check "$SCRATCH/no-source.app")"
if grep -q '^FAIL Resources/licenses/GEOS/SOURCE.txt' <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle without GEOS's source notice passed"; status=1; fi

echo "== the checks refuse a bundle without libmariadb's source notice"
cp -R "$APP" "$SCRATCH/no-mariadb-source.app"
rm "$SCRATCH/no-mariadb-source.app/Contents/Resources/licenses/libmariadb/SOURCE.txt"
refused="$(check "$SCRATCH/no-mariadb-source.app")"
if grep -q '^FAIL Resources/licenses/libmariadb/SOURCE.txt' <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle without libmariadb's source notice passed"; status=1; fi

echo "== the checks refuse a bundle declaring macOS 11.0"
cp -R "$APP" "$SCRATCH/old-floor.app"
plutil -replace LSMinimumSystemVersion -string 11.0 "$SCRATCH/old-floor.app/Contents/Info.plist"
refused="$(check "$SCRATCH/old-floor.app")"
if grep -q "^FAIL Info.plist's LSMinimumSystemVersion" <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle declaring macOS 11.0 passed"; status=1; fi

echo "== the checks refuse a bundle carrying the full edition's identifier"
cp -R "$APP" "$SCRATCH/full-id.app"
plutil -replace CFBundleIdentifier -string online.meridian.brightfield.direct "$SCRATCH/full-id.app/Contents/Info.plist"
refused="$(check "$SCRATCH/full-id.app")"
if grep -q "^FAIL Info.plist's CFBundleIdentifier" <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle carrying the full edition's identifier passed"; status=1; fi

echo "== the checks refuse a bundle carrying the full edition's name"
cp -R "$APP" "$SCRATCH/full-name.app"
plutil -replace CFBundleName -string "Brightfield Studio" "$SCRATCH/full-name.app/Contents/Info.plist"
refused="$(check "$SCRATCH/full-name.app")"
if grep -q "^FAIL Info.plist's CFBundleName" <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle carrying the full edition's name passed"; status=1; fi

echo "== the checks refuse a bundle declaring the wrong app category"
cp -R "$APP" "$SCRATCH/wrong-category.app"
plutil -replace LSApplicationCategoryType -string public.app-category.developer-tools "$SCRATCH/wrong-category.app/Contents/Info.plist"
refused="$(check "$SCRATCH/wrong-category.app")"
if grep -q "^FAIL Info.plist's LSApplicationCategoryType" <<<"$refused"; then
  echo "ok   refused"
else echo "FAIL a bundle declaring the wrong app category passed"; status=1; fi

echo "== the checks refuse a bundle with a helper that imports a private function"
cp -R "$APP" "$SCRATCH/private-api.app"
printf 'extern int CGSMainConnectionID(void);\nint main(void) { return CGSMainConnectionID(); }\n' > "$SCRATCH/private.c"
if cc -Wl,-U,_CGSMainConnectionID -o "$SCRATCH/private-api.app/Contents/Helpers/private-probe" "$SCRATCH/private.c"; then
  refused="$(check "$SCRATCH/private-api.app")"
  if grep -q '^FAIL private window server imports.*Contents/Helpers/private-probe:_CGSMainConnectionID' <<<"$refused"; then
    echo "ok   refused"
  else echo "FAIL a bundle with a private import passed"; status=1; fi
else echo "FAIL could not build a program with a private import"; status=1; fi

if [ "$status" -eq 0 ]; then echo "package-store-selftest: all checks passed"
else echo "package-store-selftest: FAILED" >&2; fi
exit "$status"
