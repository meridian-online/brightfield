#!/usr/bin/env bash
# The tests the push suites deliberately do not run, because they need the
# network or a FineType bundle fetched over it. It runs in one of two modes,
# each a step of `cargo xtask ci` that only the nightly runs, and
# nightly-network.yml runs both:
#
#   nightly-network.sh [alarm]   `--step nightly-network`: what a reader would
#                                see fail, then the pinned bundle tests
#   nightly-network.sh drift     `--step nightly-drift`: comparisons with
#                                published data, a report and never an alarm
#
# The nightly posts each on its own commit status. An alarm failure flags its
# Kata issue for Hugh; a drift finding opens or comments on its own issue
# without asking for anyone, and is fixed in a batch. Neither makes main red.
#
# WHAT THIS COVERS: every `#[ignore]`d test in the workspace whose reason is
# the network, enumerated from the source (`grep -rn '#\[ignore' crates/`):
#
# ALARM (a start a reader opens, or the layer under it, failing):
#
#   crates/brightfield-shell/tests/crosswalk_chart.rs
#     the_crosswalk_chart_start_opens_over_the_network_drawing_every_row
#       - the shipped crosswalk start composes over the network with both
#         marks accounting for the same number of rows.
#
#   crates/brightfield-shell/tests/operator_forecast_recommend_forms.rs
#     the_saved_forecast_and_recommend_steps_run_through_uv
#       - the forecast and recommend forms' steps, saved from the window and
#         run for real: arc starts each through `uv`, which resolves
#         statsforecast and Surprise from the network. It fails, naming `uv`,
#         when `uv` is not installed.
#
#   crates/brightfield-shell/tests/operator_model_forms.rs
#     the_saved_ydf_ydf_apply_and_sklearn_linear_steps_run_through_uv
#       - the YDF, YDF apply, and scikit-learn linear forms' steps, saved from
#         the window and run for real through `uv`. It fails, naming `uv`, when
#         `uv` is not installed.
#
#   crates/brightfield-engine/src/lib.rs  (unit tests)
#     remote_https_parquet_executes_via_httpfs
#     ducklake_catalog_attaches_read_only_over_https
#       - the layer underneath: DuckDB httpfs reads the published parquet the
#         crosswalk start reads, and the published DuckLake catalog attaches
#         read-only. Engine red and shell red together points at the host or
#         the data; shell red alone points at the start.
#
#   crates/brightfield-engine/tests/preview_extensions.rs
#     pre_lock_core_extension_fts_loads_and_runs_post_lock_model
#     pre_lock_community_extension_webbed_loads_and_preserves_post_lock_isolation
#     pre_lock_query_farm_extension_loads_and_preserves_post_lock_isolation
#     installed_unvetted_community_extension_is_refused_never_missing
#     pin_mismatch_on_community_extension_refuses_naming_arc_upgrade
#     warm_preview_loads_external_core_extension_pre_lock
#       - pre-lock DuckDB extension loading over real core, community, and
#         Query.Farm extensions installed into a fresh HOME.
#
#   crates/brightfield-shell/tests/operator_matching_forms.rs
#     international_addresses_run_with_the_real_model
#       - the international address form's step run with libpostal's real
#         model, which the gate never downloads. The model is fetched first
#         when the store lacks it (763 MB, 1.9 GB on disk), through
#         Brightfield's own binary as arc, into the store named below.
#     splink_runs_and_writes_the_scored_pairs
#       - the Splink form's step run through `uv`, which resolves Splink from
#         the network. It needs `uv` on PATH.
#
#   crates/brightfield-engine/tests/mosaic_transform_oracle.rs
#     centroids_and_outlines_give_mosaics_rows
#     sketches_give_mosaics_rows
#       - the transforms that need an extension give the rows Mosaic's SQL
#         gives, and opening a chart with a sketch installs `datasketches` from
#         Query.Farm.
#
#   the conformance binary, with --require-all
#       - each published Mosaic example compared with what Mosaic made of it.
#         Seven read their data with DuckDB's spatial extension, which a
#         pull request's gate leaves out with a network or without; here a
#         missing extension fails.
#
# PINNED (inputs fixed by this repo, run in alarm mode whatever the tests
# above did, so a network failure never hides them):
#
#   crates/brightfield-engine/tests/finetype_bundle.rs
#     a_label_arrives_that_a_database_type_could_not_have_produced
#     a_column_whose_values_contradict_its_label_is_unusable_and_not_merely_unlabelled
#     the_bundled_extension_and_the_bundled_duckdb_agree
#     repeated_cold_opens_of_an_airports_csv_produce_identical_semantic_labels
#       - engine semantic typing, validation rejection, ABI agreement, and
#         deterministic repeated cold-open classification over the pinned
#         FineType bundle.
#
#   crates/brightfield-shell/tests/column_header_band.rs
#     the_full_band_names_what_a_varchar_column_means
#     one_process_opens_one_file_with_a_type_source_and_without_one
#       - the grid's header band stating a column's meaning rather than its
#         storage type, which needs a real FineType bundle, fetched at the
#         pinned tag and refused unless it is the pinned one.
#
# DRIFT (a committed copy or a sizing argument checked against the world):
#
#   crates/brightfield-shell/tests/front_door.rs
#     statlib_still_serves_the_housing_archive_the_fixture_is
#       - StatLib still serves California Housing's archive with the size and
#         sha256 recorded beside the committed copy. Red means replace the
#         copy, update the provenance file and re-shoot the thumbnails.
#
#   crates/brightfield-shell/tests/crosswalk_chart.rs
#     the_published_crosswalk_is_still_past_the_drawn_primitive_ceiling
#       - the published table is still big enough that the chart's aggregating
#         marks are the right choice: a row-count range, so a shape check.
#
# DELIBERATELY NOT COVERED: `vello_bump_ceiling.rs`'s counter ladder. It is an
# instrument rather than a gate, and ignored for GPU reasons, not network ones.
#
# THE GUARD: `cargo test -- --ignored` with a filter that matches nothing exits
# 0 and prints "0 passed", and a run that goes green having executed no tests
# reads as coverage. So each target's executed count is parsed back out of the
# harness summary and held to a floor, per target rather than only in total: a
# single total would stay green if one target silently ran nothing while
# another still ran. The floors are floors, not equalities, so a new network
# test does not redden the run for being new; a covered test being renamed,
# deleted or filtered away to nothing does. A target that names a test runs it
# with `--exact`, so a rename executes nothing and trips the floor.
#
# THE FLOORS ARE LITERALS and nothing pins them to the source: deleting a test
# and its floor together would be green.
#
# Environment this reads:
#   BRIGHTFIELD_FINETYPE_BUNDLE  where the pinned FineType bundle is, or is
#                                fetched to when the directory is absent;
#                                default ${TMPDIR}/finetype-bundle. Only that
#                                default is deleted and refetched when it is
#                                refused; a bundle named here never is.
#   BRIGHTFIELD_BUNDLE_TARGET    the bundle's target triple; default
#                                aarch64-apple-darwin
#   BRIGHTFIELD_LIBPOSTAL_ASSETS_DIR
#                                the asset store libpostal's model is fetched
#                                into and read from. The nightly names a folder
#                                of the gate's own here, since its HOME is a
#                                scratch folder deleted when the run ends and
#                                the model would otherwise download every
#                                night. It is set as ARCFORM_ASSETS_DIR for the
#                                fetch and the one test that reads the model,
#                                and for nothing else. Unset, both use arc's
#                                own store under HOME.
set -u

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root" || exit 1

tmp="${TMPDIR:-/tmp}"
tmp="${tmp%/}"

# A failure line: a GitHub annotation in CI, a plain `error:` line elsewhere.
error() {
  local title="$1" message="$2"
  if [ -n "${GITHUB_ACTIONS:-}" ]; then
    echo "::error title=${title}::${message}"
  else
    echo "error: ${title}: ${message}"
  fi
}

# libtest's summary line, copied from a real run rather than remembered:
#   test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 9.92s
# The number before the literal "passed;" is what executed, as opposed to what
# was compiled or filtered out. The match is anchored to the start of a line,
# so the phrase mid-line in a test's own output does not add to the count.
executed() {
  awk '/^test result:/ { for (i = 1; i <= NF; i++) if ($i == "passed;") n += $(i - 1) } END { print n + 0 }' "$1"
}

mode="${1:-alarm}"

# label | cargo target selector | test name filter, empty for every ignored
# test in the target | how many ignored tests must run. brightfield-shell's
# targets are suites, one executable for many test files, so a filter there
# is `<file>::<test>` and is never empty.
# A fifth field names what the target needs put in place first: `libpostal`
# fetches the address model and points the test at its store.
case "$mode" in
  alarm)
    targets=(
      "crosswalk_start|-p brightfield-shell --test shell|crosswalk_chart::the_crosswalk_chart_start_opens_over_the_network_drawing_every_row|1"
      "forecast_recommend_run|-p brightfield-shell --test shell|operator_forecast_recommend_forms::the_saved_forecast_and_recommend_steps_run_through_uv|1"
      "model_uv_run|-p brightfield-shell --test shell|operator_model_forms::the_saved_ydf_ydf_apply_and_sklearn_linear_steps_run_through_uv|1"
      "engine_httpfs|-p brightfield-engine --lib||2"
      "engine_preview_extensions|-p brightfield-engine --test preview_extensions||6"
      "international_addresses|-p brightfield-shell --test shell|operator_matching_forms::international_addresses_run_with_the_real_model|1|libpostal"
      "splink_run|-p brightfield-shell --test shell|operator_matching_forms::splink_runs_and_writes_the_scored_pairs|1"
      "engine_mosaic_transforms|-p brightfield-engine --test mosaic_transform_oracle||2"
    )
    ;;
  drift)
    targets=(
      "front_door|-p brightfield-shell --test gpu|front_door::statlib_still_serves_the_housing_archive_the_fixture_is|1"
      "crosswalk_ceiling|-p brightfield-shell --test shell|crosswalk_chart::the_published_crosswalk_is_still_past_the_drawn_primitive_ceiling|1"
    )
    ;;
  *)
    error "unknown mode" "usage: scripts/nightly-network.sh [alarm|drift], not ${mode}"
    exit 2
    ;;
esac

# Fetch libpostal's model into the store the address test reads, through
# Brightfield's own binary run as arc. A pack already installed is left as it
# is and nothing is downloaded. Returns non-zero when the binary does not build
# or the fetch fails; the caller fails the step and goes on, so the test then
# says the pack is absent and the targets after it still run.
fetch_libpostal() {
  local log="${tmp}/libpostal-pull.log" code=0
  cargo build --locked -p brightfield-shell --bin brightfield-shell >"$log" 2>&1 || code=$?
  if [ "$code" -ne 0 ]; then
    cat "$log"
    error "libpostal fetch" "brightfield-shell did not build (cargo exited ${code})"
    return 1
  fi
  local bin="${CARGO_TARGET_DIR:-${root}/target}/debug/brightfield-shell"
  # shellcheck disable=SC2086
  env ${store_env[@]+"${store_env[@]}"} BRIGHTFIELD_RUN_AS_ARC=1 NO_COLOR=1 \
    "$bin" assets pull libpostal --json >"$log" 2>&1 || code=$?
  cat "$log"
  if [ "$code" -ne 0 ]; then
    error "libpostal fetch" "assets pull libpostal exited ${code} - read the log above"
    return 1
  fi
}

# ARCFORM_ASSETS_DIR for the commands that read libpostal's model, when the
# caller names a store; empty otherwise, and arc uses its own.
store_env=()
if [ -n "${BRIGHTFIELD_LIBPOSTAL_ASSETS_DIR:-}" ]; then
  mkdir -p "$BRIGHTFIELD_LIBPOSTAL_ASSETS_DIR"
  store_env=("ARCFORM_ASSETS_DIR=${BRIGHTFIELD_LIBPOSTAL_ASSETS_DIR}")
fi

failed=0
total=0
expected_total=0

for entry in "${targets[@]}"; do
  IFS='|' read -r label selector filter expected needs <<<"$entry"
  expected_total=$((expected_total + expected))
  log="${tmp}/ignored-${label}.log"

  filter_args=()
  [ -n "$filter" ] && filter_args=("$filter" --exact)

  # The exit code is captured, never masked: no pipe into head/tail, output
  # redirected to a file, the code kept in a variable and the file printed
  # afterwards.
  target_env=()
  if [ "${needs:-}" = libpostal ]; then
    fetch_libpostal || failed=1
    target_env=(${store_env[@]+"${store_env[@]}"})
  fi

  code=0
  # shellcheck disable=SC2086
  env ${target_env[@]+"${target_env[@]}"} cargo test --locked $selector -- ${filter_args[@]+"${filter_args[@]}"} --ignored --test-threads=1 >"$log" 2>&1 || code=$?
  cat "$log"

  ran=$(executed "$log")
  echo "--- ${label}: cargo exited ${code}, ${ran} test(s) executed (floor ${expected})"

  if [ "$code" -ne 0 ]; then
    error "${label} failed" "cargo test exited ${code} for ${label} - read the log above"
    failed=1
  fi

  if [ "$ran" -lt "$expected" ]; then
    error "${label} executed too few tests" "expected at least ${expected} ignored test(s) to execute in ${label}, ${ran} executed - the filter matched nothing, or a covered test was renamed, deleted or un-ignored. A green run here would prove nothing."
    failed=1
  fi

  total=$((total + ran))
done

if [ "$total" -lt "$expected_total" ]; then
  error "too few network-gated tests executed" "expected at least ${expected_total} ${mode} test(s) across all targets, ${total} executed"
  failed=1
fi

if [ "$failed" -eq 0 ]; then
  echo "${total} ${mode} test(s) executed and passed (floor ${expected_total})"
fi

if [ "$mode" = drift ]; then
  exit "$failed"
fi

conformance_code=0
cargo run --locked --bin conformance -- --layers 3,4 --corpus observed --require-all || conformance_code=$?
if [ "$conformance_code" -ne 0 ]; then
  error "the Mosaic examples were not all compared, or differ" "conformance --require-all exited ${conformance_code} - read the lines marked FAIL and the 'not compared' line above"
  failed=1
fi

# A failure above is remembered, not acted on yet: the bundle tests below run
# whatever the network tests did, so a host being down never hides them.
network_failed=$failed

# ------------------------------------------------------------------
# THE BUNDLE-PRESENT CONFIGURATION, which nothing else runs.
#
# brightfield's differentiating claim is that the grid states what a column
# means rather than how DuckDB stored it, and all of it depends on a FineType
# bundle being present. `LoadOptions::packaged` looks beside the running
# executable; a test binary has nothing there, so the labelled branch is
# reachable by a shipped binary and by no test a pull request's checks run.
#
# The fetch is two hosts that can be down while the commit is fine, so it
# lives here with the other network-dependent checks.
# ------------------------------------------------------------------
# A bundle the caller named is theirs: a contributor may point the variable at
# one they assembled, so it is never deleted. Only the script's own default
# directory is disposable.
default_bundle="${tmp}/finetype-bundle"
bundle="${BRIGHTFIELD_FINETYPE_BUNDLE:-$default_bundle}"
own_bundle=0
[ "$bundle" = "$default_bundle" ] && own_bundle=1
target="${BRIGHTFIELD_BUNDLE_TARGET:-aarch64-apple-darwin}"

pin_tag="$(./scripts/finetype-pin.sh --tag)"
platform="$(./scripts/duckdb-platform.sh "$target")"

# Read the bundle before trusting it, restored or freshly fetched alike. A
# cache entry is not an attestation: it is whatever a previous run left. This
# is the pre-flight scripts/package.sh runs over the bundle it stages, with the
# pinned tag, so a bundle from a different release is refused by name rather
# than by a puzzling assertion in a test.
bundle_is_pinned() {
  ./scripts/check-bundled-extension.sh "$bundle" "$platform" "$pin_tag"
}

fetch_bundle() {
  ./scripts/fetch-finetype-bundle.sh "$target" "$bundle" || {
    error "the FineType bundle did not fetch" "scripts/fetch-finetype-bundle.sh failed for ${target}"
    exit 1
  }
}

if [ ! -d "$bundle" ]; then
  fetch_bundle
elif ! bundle_is_pinned >/dev/null 2>&1; then
  if [ "$own_bundle" -eq 1 ]; then
    # What a pin bump leaves behind in the default directory: fetch it again.
    rm -rf "$bundle"
    fetch_bundle
  else
    error "the bundle is not the pinned one" "BRIGHTFIELD_FINETYPE_BUNDLE=${bundle} is refused by check-bundled-extension; fix or unset it"
    exit 1
  fi
fi

bundle_is_pinned || {
  error "the bundle is not the pinned one" "scripts/check-bundled-extension.sh refused ${bundle}"
  exit 1
}

failed=$network_failed

engine_floor=4
engine_log="${tmp}/finetype-bundle-engine.log"

engine_code=0
BRIGHTFIELD_FINETYPE_BUNDLE="$bundle" cargo test --locked -p brightfield-engine --test finetype_bundle \
  -- --ignored --test-threads=1 --nocapture >"$engine_log" 2>&1 || engine_code=$?
cat "$engine_log"

engine_ran=$(executed "$engine_log")
echo "--- finetype_bundle --ignored: cargo exited ${engine_code}, ${engine_ran} test(s) executed (floor ${engine_floor})"

if [ "$engine_code" -ne 0 ]; then
  error "engine FineType bundle tests failed" "cargo test exited ${engine_code} over the pinned FineType bundle in brightfield-engine::finetype_bundle."
  failed=1
fi

if [ "$engine_ran" -lt "$engine_floor" ]; then
  error "executed too few engine bundle tests" "expected at least ${engine_floor} ignored test(s) to execute in finetype_bundle, ${engine_ran} executed — a covered test was renamed, deleted or un-ignored."
  failed=1
fi

if [ "$engine_code" -eq 0 ] && [ "$engine_ran" -ge "$engine_floor" ]; then
  echo "${engine_ran} engine FineType bundle test(s) executed and passed (floor ${engine_floor})"
fi

# The same guard shape as above. The floor is 2 because column_header_band.rs
# carries two `#[ignore]`d tests today.
floor=2
log="${tmp}/column-header-band-typed.log"

code=0
BRIGHTFIELD_FINETYPE_BUNDLE="$bundle" cargo test --locked -p brightfield-shell --test shell \
  -- --ignored --test-threads=1 --nocapture column_header_band:: >"$log" 2>&1 || code=$?
cat "$log"

ran=$(executed "$log")
echo "--- column_header_band --ignored: cargo exited ${code}, ${ran} test(s) executed (floor ${floor})"

if [ "$code" -ne 0 ]; then
  error "the grid does not name what a column means" "cargo test exited ${code} over a real FineType bundle. The failure above names the column and quotes what the band drew; a header reading the storage type in both halves of its leaf-and-storage row is the regression this covers."
  failed=1
fi

if [ "$ran" -lt "$floor" ]; then
  error "executed too few tests" "expected at least ${floor} ignored test(s) to execute in column_header_band, ${ran} executed — the filter matched nothing, or a covered test was renamed, deleted or un-ignored. A green run here would prove nothing."
  failed=1
fi

if [ "$code" -eq 0 ] && [ "$ran" -ge "$floor" ]; then
  echo "${ran} bundle-present band test(s) executed and passed (floor ${floor})"
fi

exit "$failed"
