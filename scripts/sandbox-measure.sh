#!/usr/bin/env bash
# Measure what App Sandbox does to Brightfield, ad-hoc signed, with no Apple
# enrolment: the kernel applies the sandbox from the entitlements in the
# signature, whoever signed it.
#
#   scripts/sandbox-measure.sh baseline [--package APP] [BINARY]
#                                                  a build in .app variants
#   scripts/sandbox-measure.sh premises [APP]      the bookmark probe
#   scripts/sandbox-measure.sh assets [--package APP] [BINARY]
#                                                  downloaded asset packs
#                                                  in the app's container
#   scripts/sandbox-measure.sh secrets [--package APP] [BINARY]
#                                                  macOS Keychain and
#                                                  --secrets-stdin handoff
#                                                  to brightfield-helper
#
# assets runs BINARY (brightfield-shell, or with --package the package's own
# Contents/MacOS/brightfield) as arc under the Store entitlements, and pulls,
# verifies, reads and removes a fixture pack served from 127.0.0.1 in the store
# the managed edition hands arc. BINARY defaults to the debug build, the only
# one with the test-only operator the run rows use. It exits 1 when a row comes
# out otherwise, and 3 when it could not measure the run rows.
#
# With --package, the variants are the Mac App Store package's: each carries
# APP's Contents/Frameworks (Meridian's DuckDB library), Contents/Helpers and
# Contents/Resources, around BINARY, which is then the managed edition's
# brightfield-shot that scripts/package-store.sh builds beside the app
# (dist/store/brightfield-shot). Given APP, premises runs the package's own
# DuckDB CLI, with its library, in place of the pinned release CLI.
#
# Results print as tab-separated rows. docs/app-sandbox.md records a run and
# says what each row means. The subject Protocol is copied outside the repo,
# to ~/Library/Caches/bf-sandbox-measure, so nothing tracked is touched.
#
# The baseline runs brightfield-shot, which renders offscreen, and the probe is
# background-only: neither opens a window. Each case's preferences also answer
# the default-app offer, so nothing asks macOS to change a default.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
ents="$here/sandbox-measure/entitlements"
work="${BF_SANDBOX_WORK:-$HOME/Library/Caches/bf-sandbox-measure}"
subject="$work/edgar_gleif"
apps="$work/apps"

fresh_subject() {
    # A run stopped between its chmod 000 and the chmod back leaves models/
    # unreadable, and rm cannot descend into it.
    [ -d "$subject/models" ] && chmod 755 "$subject/models"
    rm -rf "$subject"
    mkdir -p "$work"
    cp -R "$root/examples/protocol/edgar_gleif" "$subject"
}

# The Store package the variants are laid out from, when baseline is given one.
package=""
downloads=""

# make_app NAME ENTITLEMENTS BINARY: a throwaway bundle around BINARY.
# ENTITLEMENTS names a file in sandbox-measure/entitlements/, or is a path.
make_app() {
    local name="$1" ent="$2" bin="$3" app="$apps/$1.app" part entfile
    entfile="$ents/$2.plist"
    [ -f "$ent" ] && entfile="$ent"
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS"
    cp "$bin" "$app/Contents/MacOS/brightfield"
    if [ -n "$package" ]; then
        for part in Frameworks Helpers Resources; do
            [ -d "$package/Contents/$part" ] && cp -R "$package/Contents/$part" "$app/Contents/$part"
        done
        # Inside out, as package-store.sh signs: the libraries and helpers ad-hoc
        # again, so the variant's own seal covers them.
        if [ -d "$app/Contents/Frameworks" ]; then
            find "$app/Contents/Frameworks" -type f -name '*.dylib' -exec codesign --force --sign - {} \; 2>/dev/null
        fi
        if [ -d "$app/Contents/Helpers" ]; then
            find "$app/Contents/Helpers" -type f -perm -u+x -exec codesign --force --sign - \
                --entitlements "$ents/helper-inherit.plist" {} \; 2>/dev/null
        fi
    fi
    cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>online.meridian.sandlab.$name</string>
  <key>CFBundleExecutable</key><string>brightfield</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
PLIST
    sed "s|@SUBJECT@|$subject|g" "$entfile" > "$work/$name.entitlements"
    codesign --force --sign - --entitlements "$work/$name.entitlements" "$app" 2>/dev/null
    echo "$app"
}

container_of() { echo "$HOME/Library/Containers/online.meridian.sandlab.$1/Data"; }

# shot NAME APP PATH: open PATH for eight frames, print stderr's protocol line,
# the exit status and the PNG's hash.
shot() {
    local name="$1" app="$2" path="$3" data cfg png err status line
    data="$(container_of "$name")"
    if [ "$name" = unsandboxed ]; then data="$work/unsandboxed-data"; fi
    cfg="$data/bf-config-$RANDOM"; png="${SHOT_INTO:-$data/shot.png}"
    # --version exits before any window, and its launch makes the container.
    "$app/Contents/MacOS/brightfield" --help >/dev/null 2>&1 || true
    mkdir -p "$cfg"
    # An answered first-launch question, so the default-app offer never asks macOS
    # to change which app opens CSV, Parquet or DuckDB files.
    echo '{"default_app_asked": "declined"}' > "$cfg/preferences.json"
    err="$work/$name.stderr"
    set +e
    BRIGHTFIELD_PROTOCOL_OFFLINE=1 BRIGHTFIELD_CONFIG_DIR="$cfg" \
        "$app/Contents/MacOS/brightfield" --spec "$path" --out "$png" 2>"$err"
    status=$?
    set -e
    line="$(grep -E '^protocol |Error|refused|not permitted' "$err" | head -1 || true)"
    local hash="-"
    [ -f "$png" ] && hash="$(shasum -a 256 "$png" | cut -c1-12)" && rm -f "$png"
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "${png#$work/}" "$status" "$hash" "${line:-<no line>}"
}

baseline_cleanup() {
    if [ -d "$subject/models" ]; then chmod 755 "$subject/models"; fi
    if [ -n "$downloads" ]; then rm -rf "$downloads"; fi
}

baseline() {
    if [ "${1:-}" = "--package" ]; then
        package="${2:?--package needs the path of the Store package, Brightfield.app}"
        [ -d "$package/Contents/Frameworks" ] || { echo "$package has no Contents/Frameworks: not a Store package" >&2; exit 2; }
        shift 2
    fi
    # brightfield-shot boots the real shell and renders offscreen: no window opens.
    local default="${CARGO_TARGET_DIR:-$root/target}/release/brightfield-shot"
    # The package's own renderer, which package-store.sh leaves beside it.
    [ -n "$package" ] && default="$(dirname "$package")/brightfield-shot"
    local bin="${1:-$default}"
    local hint="cargo build --release -p brightfield-shell"
    [ -n "$package" ] && hint="scripts/package-store.sh, which writes the managed edition's brightfield-shot beside the app"
    [ -x "$bin" ] || { echo "no binary at $bin; build with: $hint" >&2; exit 2; }
    fresh_subject
    # models/ is set to mode 000 below; an interrupted run puts it back.
    # A CSV is put in ~/Downloads for the Store case below; it goes too.
    downloads="$HOME/Downloads/bf-sandbox-measure"
    # An interrupted run cleans up and stops, rather than printing rows measured
    # with models/ readable again or the CSV gone.
    trap 'baseline_cleanup' EXIT
    trap 'baseline_cleanup; exit 130' INT TERM
    mkdir -p "$apps"
    printf 'case\twritten to\texit\tpng\tdetector\n'
    local plain; plain="$(make_app unsandboxed sandbox "$bin")"
    codesign --force --sign - "$plain" 2>/dev/null # no entitlements at all
    local m="$subject/arcform.yaml"
    shot unsandboxed "$plain" "$m"                 # the reference picture
    chmod 000 "$subject/models"
    shot unsandboxed "$plain" "$m"                 # models refused, no sandbox
    chmod 755 "$subject/models"
    shot sandbox "$(make_app sandbox sandbox "$bin")" "$m"            # nothing granted
    shot file-only "$(make_app file-only file-only "$bin")" "$m"      # the file alone
    shot dir-ro "$(make_app dir-ro dir-ro "$bin")" "$m"               # the folder, read-only
    shot dir-rw "$(make_app dir-rw dir-rw "$bin")" "$m"               # the folder, read-write
    chmod 000 "$subject/models"
    shot dir-rw "$apps/dir-rw.app" "$m"                               # folder granted, models refused
    chmod 755 "$subject/models"
    SHOT_INTO="$subject/export.png" shot dir-ro "$apps/dir-ro.app" "$m"   # writing into a read-only grant
    SHOT_INTO="$subject/export.png" shot dir-rw "$apps/dir-rw.app" "$m"   # writing into a read-write grant
    if [ -n "$package" ]; then
        # The Store's own entitlements, verbatim, with no grant at all: the
        # Protocol is refused, and a CSV in Downloads opens, through
        # files.downloads.read-write alone, while the same CSV elsewhere does not.
        local store; store="$(make_app store "$root/packaging/store/Brightfield.entitlements" "$bin")"
        shot store "$store" "$m"
        mkdir -p "$downloads"
        printf 'name,count\nalpha,1\nbeta,2\n' > "$downloads/downloads.csv"
        cp "$downloads/downloads.csv" "$work/not-downloads.csv"
        shot store "$store" "$downloads/downloads.csv"
        shot store "$store" "$work/not-downloads.csv"
    fi
}

premises() {
    local package="${1:-}"
    local src="$here/sandbox-measure/probe/main.swift" app="$apps/Probe.app" folder="$work/probe-folder"
    local data="$HOME/Library/Containers/online.meridian.sandlab.probe/Data"
    mkdir -p "$apps" "$folder"
    mkdir -p "$work/probe-control"; echo "never-granted" > "$work/probe-control/probe.txt"
    echo "granted-by-open" > "$folder/probe.txt"
    rm -rf "$app"; mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers"
    swiftc -O -o "$app/Contents/MacOS/Probe" "$src" 2>&1 | grep -v warning || true
    cp "$app/Contents/MacOS/Probe" "$app/Contents/Helpers/probe-child"
    local cli="${BF_DUCKDB_CLI:-$root/target/duckdb-cli/duckdb}"
    if [ -n "$package" ]; then
        cli="$package/Contents/Helpers/duckdb"
        # The package's CLI links Meridian's DuckDB library from ../Frameworks.
        cp -R "$package/Contents/Frameworks" "$app/Contents/Frameworks"
        find "$app/Contents/Frameworks" -type f -name '*.dylib' -exec codesign --force --sign - {} \; 2>/dev/null
    fi
    [ -x "$cli" ] || { echo "no DuckDB CLI at $cli: set BF_DUCKDB_CLI or run scripts/fetch-duckdb-cli.sh" >&2; exit 2; }
    cp "$cli" "$app/Contents/Helpers/duckdb"
    cp "$cli" "$folder/duckdb"; cp "$cli" "$work/probe-control/duckdb"
    rm -f "$folder/written.csv"
    cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>online.meridian.sandlab.probe</string>
  <key>CFBundleExecutable</key><string>Probe</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSBackgroundOnly</key><true/>
  <key>CFBundleDocumentTypes</key><array><dict>
    <key>CFBundleTypeRole</key><string>Viewer</string>
    <key>LSItemContentTypes</key><array><string>public.folder</string></array>
  </dict></array>
</dict></plist>
PLIST
    codesign --force --sign - -i online.meridian.sandlab.probe.child \
        --entitlements "$ents/helper-inherit.plist" "$app/Contents/Helpers/probe-child"
    cp "$cli" "$app/Contents/Helpers/duckdb-inherit"
    codesign --force --sign - -i online.meridian.sandlab.probe.duckdb \
        --entitlements "$ents/helper-inherit.plist" "$app/Contents/Helpers/duckdb-inherit"
    codesign --force --sign - --entitlements "$ents/app.plist" "$app"
    rm -f "$data/tmp/probe.log" "$data/tmp/scoped.bookmark"
    # A folder handed over by `open -a`, then passed to children.
    open -W -a "$app" "$folder"
    # The relaunch case: no document, resolve the saved security-scoped bookmark.
    open -W -a "$app"
    cat "$data/tmp/probe.log"
}

assets_cleanup() {
    if [ -n "${assets_server:-}" ]; then kill "$assets_server" 2>/dev/null || true; fi
}

# arc_in NAME APP ARGS...: run APP as arc (BRIGHTFIELD_RUN_AS_ARC) under the
# sandbox, with HOME at the container as launchd sets it for a sandboxed app,
# and the fixture catalogue. Output goes to $work/NAME.out; prints the exit
# status. An app sandboxed from its own signature starts in its container's
# Data folder, whatever directory it was started from, so arc's current
# directory is the container, where the probe Protocol is written.
arc_in() {
    local name="$1" app="$2"; shift 2
    local status
    set +e
    (env -u ARCFORM_OFFLINE -u ARCFORM_ASSETS_DIR \
        HOME="$assets_data" BRIGHTFIELD_RUN_AS_ARC=1 NO_COLOR=1 \
        ARCFORM_ASSETS_CATALOGUE="$assets_data/tmp/bf-assets-catalogue.json" \
        ARCFORM_TEST_PACK_PROBE=1 ARCFORM_ASSETS_DIR="$assets_store" \
        "$app/Contents/MacOS/brightfield" "$@" >"$work/$name.out" 2>&1 </dev/null)
    status=$?
    set -e
    echo "$status"
}

# row CASE EXIT RESULT EXPECTED [WANT]: one tab-separated result row. A RESULT
# that does not start with EXPECTED, or an EXIT other than WANT (0, nonzero, or
# - for no check), counts as a failure, and the probe exits 1.
assets_failed=0
row() {
    local ok=1
    case "$3" in "$4"*) ;; *) ok=0 ;; esac
    case "${5:--}" in
        0) [ "$2" = 0 ] || ok=0 ;;
        nonzero) [ "$2" != 0 ] || ok=0 ;;
    esac
    printf '%s\t%s\t%s\n' "$1" "$2" "$3"
    [ "$ok" = 1 ] || assets_failed=$((assets_failed + 1))
}

# verified NAME: "ok" when NAME's `assets verify --json` report passed every
# revision, else "refused: <arc's reason>". arc follows a failed report with an
# error line, so only the first JSON value is read.
verified() {
    python3 -I -c 'import json,sys
r,_=json.JSONDecoder().raw_decode(open(sys.argv[1]).read().lstrip())
res=r.get("results") or []
bad=[x for x in res if not x["ok"]]
print("no revisions verified" if not res else "ok" if not bad else "refused: "+str(bad[0].get("error"))[:140])' "$work/$1.out" 2>/dev/null || why "$1"
}

# A run row's result when the build has no pack_probe, the test-only operator
# that reads a pack: only a debug build has it, and no shipped operator reads
# a pack yet.
no_probe() { grep -q "unknown operator 'pack_probe'" "$work/$1.out"; }
assets_skipped=0

# The first line of NAME's output that says why, for a row's result.
why() { grep -m1 -E 'rror|refused|not permitted|missing|Missing|pull' "$work/$1.out" | cut -c1-160 || true; }

assets() {
    local bin="" store_app=""
    if [ "${1:-}" = "--package" ]; then
        store_app="${2:?--package needs the path of the Store package, Brightfield.app}"
        bin="$store_app/Contents/MacOS/brightfield"
        package="$store_app"
        shift 2
    fi
    # A debug build by default: only it has pack_probe, which the run rows need.
    bin="${1:-${bin:-${CARGO_TARGET_DIR:-$root/target}/debug/brightfield-shell}}"
    [ -x "$bin" ] || { echo "no binary at $bin; build with: cargo build -p brightfield-shell --bin brightfield-shell" >&2; exit 2; }
    command -v python3 >/dev/null || { echo "python3 is needed to serve the fixture pack" >&2; exit 2; }
    mkdir -p "$apps"
    trap 'assets_cleanup' EXIT
    trap 'assets_cleanup; exit 130' INT TERM

    # The Store's own entitlements, verbatim: app-sandbox, network.client, the
    # user-selected and bookmark grants and Downloads, and nothing for the store.
    local app; app="$(make_app assets "$root/packaging/store/Brightfield.entitlements" "$bin")"
    assets_data="$(container_of assets)"
    # A first launch makes the container.
    BRIGHTFIELD_RUN_AS_ARC=1 "$app/Contents/MacOS/brightfield" --version >/dev/null 2>&1 || true
    [ -d "$assets_data" ] || { echo "no container at $assets_data after a first launch" >&2; exit 1; }
    mkdir -p "$assets_data/tmp"

    # The fixture pack: one file of data, served from 127.0.0.1.
    local serve="$work/assets-serve" port file_sha pack_sha
    rm -rf "$serve"; mkdir -p "$serve"
    head -c 262144 /dev/urandom > "$serve/data.bin"
    port="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
    python3 -I -m http.server "$port" --bind 127.0.0.1 --directory "$serve" >/dev/null 2>&1 &
    assets_server=$!
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        curl -sf -o /dev/null "http://127.0.0.1:$port/data.bin" && break
        sleep 0.3
    done
    file_sha="$(shasum -a 256 "$serve/data.bin" | cut -d' ' -f1)"
    pack_sha="$(printf 'data.bin\0%s\n' "$file_sha" | shasum -a 256 | cut -d' ' -f1)"
    cat > "$assets_data/tmp/bf-assets-catalogue.json" <<JSON
[{"id": "fixture", "name": "Sandbox fixture", "description": "Sandbox probe pack",
  "operators": ["pack_probe"], "policy": "rolling",
  "revisions": [{"rev": "2026-01", "released_at": "2026-01-01",
    "source": {"Files": [{"rel_path": "data.bin", "url": "http://127.0.0.1:$port/data.bin",
      "sha256": "$file_sha", "download_bytes": 262144}]},
    "pack_sha256": "$pack_sha", "licence": "MIT",
    "attribution_url": "https://example.invalid/pack"}]}]
JSON

    # A Protocol at the container's root, where arc starts, whose one operator
    # step reads the pack.
    assets_cwd="$assets_data"
    rm -rf "$assets_cwd/build" "$assets_cwd/.arcform"
    printf 'name: packs\nengine: duckdb\nsteps:\n  - name: probe\n    op: pack_probe@1\n    with:\n      packs: [fixture]\n      out: build/probe.tsv\n' \
        > "$assets_cwd/arcform.yaml"

    # The store the managed edition hands arc: assets::managed_assets_dir under
    # the container's HOME.
    local store="$assets_data/Library/Application Support/Brightfield/assets"
    rm -rf "$store"
    assets_store="$store"
    local s out installed

    printf 'case\texit\tresult\n'
    s="$(arc_in assets-run-missing "$app" run --no-download-assets)"
    if no_probe assets-run-missing; then
        printf 'run-missing\t%s\tskipped: no pack_probe in this build\n' "$s"; assets_skipped=$((assets_skipped + 1))
    else
        if [ "$s" != 0 ] && [ ! -d "$store/packs/fixture" ] && grep -q 'needs fixture' "$work/assets-run-missing.out"; then
            out="refused, nothing downloaded: $(grep -m1 'needs fixture' "$work/assets-run-missing.out" | sed 's/^ *//')"
        else out="not refused: $(why assets-run-missing)"; fi
        row run-missing "$s" "$out" refused nonzero
    fi

    s="$(arc_in assets-pull "$app" assets pull fixture --json)"
    installed=""
    if [ -d "$store/packs/fixture" ]; then
        installed="$(find "$store/packs/fixture" -name data.bin -type f 2>/dev/null | head -1 || true)"
    fi
    if [ -n "$installed" ] && cmp -s "$installed" "$serve/data.bin"; then out="installed under ${installed#$assets_data/}"
    else out="not installed: $(why assets-pull)"; fi
    row pull "$s" "$out" installed 0

    if xattr -p com.apple.metadata:com_apple_backup_excludeItem "$store" >/dev/null 2>&1; then
        out="set on ${store#$assets_data/}; tmutil: $(tmutil isexcluded "$store" 2>/dev/null | awk '{print $1}')"
    else out="not set"; fi
    row backup-excluded - "$out" set

    s="$(arc_in assets-verify "$app" assets verify fixture --json)"
    out="$(verified assets-verify)"
    row verify "$s" "$out" ok 0

    s="$(arc_in assets-run "$app" run --no-download-assets)"
    if no_probe assets-run; then
        printf 'run-installed\t%s\tskipped: no pack_probe in this build\n' "$s"; assets_skipped=$((assets_skipped + 1))
    else
        if [ "$s" = 0 ] && grep -q "^fixture" "$assets_cwd/build/probe.tsv" 2>/dev/null; then out="ran; the step read the pack"
        else out="did not run: $(why assets-run)"; fi
        row run-installed "$s" "$out" ran 0
    fi

    # The same length, one byte changed: only a re-hash notices.
    if [ -n "$installed" ]; then
        python3 -I -c 'import sys
with open(sys.argv[1], "r+b") as f:
    f.seek(4096); b = f.read(1); f.seek(4096); f.write(bytes([b[0] ^ 0xFF]))' "$installed"
        cmp -s "$installed" "$serve/data.bin" && { echo "the tamper left $installed unchanged" >&2; exit 1; }
    fi
    s="$(arc_in assets-verify-tampered "$app" assets verify fixture --json)"
    out="$(verified assets-verify-tampered)"
    row verify-tampered "$s" "$out" refused nonzero

    s="$(arc_in assets-remove "$app" assets remove fixture --json)"
    if [ -z "$(find "$store/packs" -mindepth 1 -maxdepth 1 2>/dev/null)" ]; then out="packs/ empty"
    else out="left: $(ls "$store/packs")"; fi
    row remove "$s" "$out" "packs/ empty" 0

    # The control: a store outside the container, which nothing granted.
    local outside="$work/outside-assets"
    rm -rf "$outside"
    assets_store="$outside"
    s="$(arc_in assets-outside "$app" assets pull fixture --json)"
    if [ -e "$outside/packs/fixture" ]; then out="installed: the sandbox let it through"
    elif grep -q 'Operation not permitted' "$work/assets-outside.out"; then out="refused: store I/O at ${outside#$HOME/}: Operation not permitted"
    else out="not refused by the sandbox: $(why assets-outside)"; fi
    row outside-container "$s" "$out" refused nonzero
    [ "$assets_failed" -eq 0 ] || { echo "$assets_failed row(s) did not come out as expected; their output is in $work/assets-*.out" >&2; exit 1; }
    # A release build, the Store package's included, cannot read a pack until a
    # shipped operator does: its run rows are not measured, and it says so.
    [ "$assets_skipped" -eq 0 ] || { echo "$assets_skipped run row(s) skipped: this build has no pack_probe; give a debug build to measure them" >&2; exit 3; }
}

secrets_cleanup() {
    if [ -n "${secrets_server:-}" ]; then kill "$secrets_server" 2>/dev/null || true; fi
}

secrets() {
    local bin="" store_app=""
    if [ "${1:-}" = "--package" ]; then
        store_app="${2:?--package needs the path of the Store package, Brightfield.app}"
        bin="$store_app/Contents/MacOS/brightfield"
        package="$store_app"
        shift 2
    fi
    bin="${1:-${bin:-${CARGO_TARGET_DIR:-$root/target}/debug/brightfield-shell}}"
    [ -x "$bin" ] || { echo "no binary at $bin; build with: cargo build -p brightfield-shell --bin brightfield-shell" >&2; exit 2; }
    command -v python3 >/dev/null || { echo "python3 is needed to run the local probe HTTP server" >&2; exit 2; }
    mkdir -p "$apps"
    trap 'secrets_cleanup' EXIT
    trap 'secrets_cleanup; exit 130' INT TERM

    # Build a throwaway bundle carrying verbatim Mac App Store entitlements:
    # Contents/MacOS/brightfield with packaging/store/Brightfield.entitlements and
    # Contents/Helpers/brightfield-helper with packaging/store/Helper.entitlements
    # (zero keychain-access-groups on either binary).
    local app; app="$(make_app secrets "$root/packaging/store/Brightfield.entitlements" "$bin")"
    if [ ! -x "$app/Contents/Helpers/brightfield-helper" ]; then
        mkdir -p "$app/Contents/Helpers"
        cp "$bin" "$app/Contents/Helpers/brightfield-helper"
        chmod 755 "$app/Contents/Helpers/brightfield-helper"
    fi
    codesign --force --sign - -i online.meridian.sandlab.secrets.helper \
        --entitlements "$root/packaging/store/Helper.entitlements" \
        "$app/Contents/Helpers/brightfield-helper" 2>/dev/null
    codesign --force --sign - \
        --entitlements "$root/packaging/store/Brightfield.entitlements" \
        "$app" 2>/dev/null

    local secrets_data; secrets_data="$(container_of secrets)"
    # A first launch makes the sandbox container.
    BRIGHTFIELD_RUN_AS_ARC=1 "$app/Contents/MacOS/brightfield" --version >/dev/null 2>&1 || true
    [ -d "$secrets_data" ] || { echo "no container at $secrets_data after a first launch" >&2; exit 1; }

    local proto_dir="$secrets_data/tmp/bf-secrets-proto"
    local scrub_dir="$secrets_data/tmp/bf-secrets-scrub"
    local creds_dir="$secrets_data/tmp/bf-secrets-config"
    local probe_tmpdir="$secrets_data/tmp/bf-secrets-tmp"
    local probe_db="$secrets_data/tmp/bf-secrets-db"
    local probe_cache="$secrets_data/tmp/bf-secrets-cache"
    local probe_history="$secrets_data/tmp/bf-secrets-history"
    local outside_control="$work/secrets-outside-control.txt"
    local server_report="$work/secrets-server-report.json"
    rm -rf "$proto_dir" "$scrub_dir" "$creds_dir" "$probe_tmpdir" "$probe_db" "$probe_cache" "$probe_history" "$server_report"
    mkdir -p "$proto_dir" "$scrub_dir" "$creds_dir" "$probe_tmpdir" "$probe_db" "$probe_cache" "$probe_history"
    printf 'never-granted\n' > "$outside_control"

    # Ephemeral high-entropy token for this measurement only.
    local token; token="bf-sandlab-secret-$(python3 -I -c 'import secrets; print(secrets.token_hex(16))')"
    local port; port="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"

    BF_PROBE_TOKEN="$token" BF_PROBE_PORT="$port" BF_PROBE_REPORT="$server_report" \
        python3 -I -c '
import http.server, json, os, pathlib

token = os.environ["BF_PROBE_TOKEN"]
port = int(os.environ["BF_PROBE_PORT"])
report_path = pathlib.Path(os.environ["BF_PROBE_REPORT"])
state = {"secret_check_ok": False, "scrub_hop0_ok": False, "redirect_stripped_ok": False}

def write_report():
    tmp = report_path.with_suffix(".tmp")
    tmp.write_text(json.dumps(state))
    tmp.replace(report_path)

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass
    def do_GET(self):
        auth = self.headers.get("Authorization")
        if self.path == "/health":
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"ok\n")
        elif self.path == "/secret-check":
            if auth == f"Bearer {token}":
                state["secret_check_ok"] = True
                write_report()
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"authenticated\n")
            else:
                self.send_response(401)
                self.end_headers()
                self.wfile.write(b"unauthorized\n")
        elif self.path == "/scrub-check":
            if auth == f"Bearer {token}":
                state["scrub_hop0_ok"] = True
                write_report()
                self.send_response(302)
                self.send_header("Location", f"http://127.0.0.1:{port}/echo-fail/{token}")
                self.end_headers()
            else:
                self.send_response(401)
                self.end_headers()
                self.wfile.write(b"unauthorized\n")
        elif self.path == f"/echo-fail/{token}":
            if auth is None:
                state["redirect_stripped_ok"] = True
                write_report()
            self.send_response(400)
            self.end_headers()
            self.wfile.write(b"rejected\n")
        else:
            self.send_response(404)
            self.end_headers()

write_report()
http.server.HTTPServer(("127.0.0.1", port), Handler).serve_forever()
' >/dev/null 2>&1 &
    secrets_server=$!
    local ready=0
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
        if curl -sf -o /dev/null "http://127.0.0.1:$port/health"; then
            ready=1
            break
        fi
        sleep 0.2
    done
    [ "$ready" = 1 ] || { echo "probe HTTP server did not come up on 127.0.0.1:$port" >&2; exit 1; }

    cat > "$proto_dir/arcform.yaml" <<YAML
name: secrets_sandbox_probe
engine: duckdb
steps:
  - name: fetch_authenticated
    op: http_fetch@1
    with:
      url: "http://127.0.0.1:$port/secret-check"
      out: build/fetched.txt
      headers_env:
        Authorization:
          env: PROBE_API_TOKEN
          prefix: "Bearer "
YAML

    cat > "$scrub_dir/arcform.yaml" <<YAML
name: secrets_sandbox_scrub_probe
engine: duckdb
steps:
  - name: fetch_scrub
    op: http_fetch@1
    with:
      url: "http://127.0.0.1:$port/scrub-check"
      out: build/scrub.txt
      headers_env:
        Authorization:
          env: PROBE_API_TOKEN
          prefix: "Bearer "
YAML

    printf 'case\texit\tresult\n'
    local probe_out="$work/secrets-probe.out"
    local probe_err="$work/secrets-probe.err"
    local probe_status=0
    set +e
    printf '%s\n' "$token" | env -u PROBE_API_TOKEN -u BRIGHTFIELD_RUN_AS_ARC -u BRIGHTFIELD_RUN_AS_DOVETAIL \
        HOME="$secrets_data" \
        TMPDIR="$probe_tmpdir" \
        BRIGHTFIELD_SECRETS_SANDBOX_PROBE=1 \
        NO_COLOR=1 \
        ARCFORM_DB_DIR="$probe_db" \
        ARCFORM_FETCH_CACHE="$probe_cache" \
        ARCFORM_HISTORY_DIR="$probe_history" \
        "$app/Contents/MacOS/brightfield" \
        "$proto_dir" "$scrub_dir" "$creds_dir/credentials.json" "$outside_control" \
        >"$probe_out" 2>"$probe_err"
    probe_status=$?
    set -e

    cat "$probe_out"
    if [ -s "$probe_err" ]; then
        cat "$probe_err" >&2
    fi

    local server_ok=0
    local server_msg=""
    server_msg="$(python3 -I -c '
import json, sys
try:
    d = json.loads(open(sys.argv[1]).read())
except Exception as e:
    print(f"missing server report: {e}")
    sys.exit(1)
ok = bool(d.get("secret_check_ok")) and bool(d.get("scrub_hop0_ok")) and bool(d.get("redirect_stripped_ok"))
if ok:
    print("Bearer token received on /secret-check and /scrub-check; stripped on redirect hop")
    sys.exit(0)
print(f"incomplete server checks: {d}")
sys.exit(1)
' "$server_report" 2>&1)" && server_ok=1 || server_ok=0

    if [ "$server_ok" = 1 ]; then
        printf 'server-verified\t0\t%s\n' "$server_msg"
    else
        printf 'server-verified\t1\t%s\n' "$server_msg"
    fi

    local container_ok=0
    local container_msg=""
    container_msg="$(BF_PROBE_TOKEN="$token" python3 -I -c '
import os, pathlib, sys
needle = os.environ["BF_PROBE_TOKEN"].encode()
root = pathlib.Path(sys.argv[1])
scanned = 0
hits = []
for p in sorted(root.rglob("*")):
    if not p.is_file() or p.is_symlink():
        continue
    try:
        data = p.read_bytes()
    except OSError:
        continue
    scanned += 1
    if needle in data:
        hits.append(str(p.relative_to(root)))
if hits:
    print(f"raw secret bytes found in container: {hits}")
    sys.exit(1)
print(f"0 raw secret bytes across {scanned} file(s) in sandbox container")
' "$secrets_data" 2>&1)" && container_ok=1 || container_ok=0

    if [ "$container_ok" = 1 ]; then
        printf 'container-clean\t0\t%s\n' "$container_msg"
    else
        printf 'container-clean\t1\t%s\n' "$container_msg"
    fi

    local missing_rows=""
    for expected_row in sandbox-control keychain-set keychain-get explicit-unbound helper-runner stdin-handoff no-temp-files scrub-logs keychain-delete; do
        if ! grep -q "^${expected_row}	0	" "$probe_out"; then
            missing_rows="${missing_rows} ${expected_row}"
        fi
    done

    if [ "$probe_status" -ne 0 ] || [ "$server_ok" -ne 1 ] || [ "$container_ok" -ne 1 ] || [ -n "$missing_rows" ]; then
        echo "secrets sandbox probe failed (probe_exit=$probe_status, server_ok=$server_ok, container_ok=$container_ok, missing_or_failed:${missing_rows:- none}); logs in $work/secrets-probe.{out,err}" >&2
        exit 1
    fi
}

case "${1:-}" in
    baseline) shift; baseline "$@" ;;
    premises) shift; premises "$@" ;;
    assets) shift; assets "$@" ;;
    secrets) shift; secrets "$@" ;;
    *) echo "usage: $0 baseline [--package APP] [BINARY] | premises [APP] | assets [--package APP] [BINARY] | secrets [--package APP] [BINARY]" >&2; exit 2 ;;
esac
