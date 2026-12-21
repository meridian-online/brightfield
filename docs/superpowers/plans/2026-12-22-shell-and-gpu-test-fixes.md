# Shell, Managed, and GPU End-to-End Test Fixes Implementation Plan

> **For agentic workers:** Execute each task in order, running its verification command and `cargo xtask ci --step fmt`, `--step clippy`, and `--step comment-citations` after committing, and closing roborev's commit review before moving on.

**Goal:** Fix all failing `brightfield-shell` `shell`, `managed`, `managed-edition`, and `gpu` tests on `main` (3 production defects, stale assertions from merged changes, contention-sensitive deadlines, and drifted pixel baselines / start thumbnails) so all four test targets pass with zero failures.

**Architecture:** Group work into five clean, self-contained tasks: (1) production fixes (`pipeline/compose.rs`, `beyond_edition.rs`, `ask_grant.rs`/`window/grants.rs`/`token_discipline.rs`), (2) countries-backdrop test and protocol YAML fixture updates, (3) interactive spine, ribbon, Model Drop, Join workbench, chart checks, Report navigation, Columns tab, header warm-up, shelf capture, and timeout updates, (4) pixel baseline and start thumbnail regeneration on M5 Max, and (5) full-suite verification, spec/plan cleanup, PR gate, and branch review.

**Tech Stack:** Rust, `cargo-nextest`, `egui`/`egui_kittest`, `arcform`, DuckDB v2.0.1 CLI (`ARC_DUCKDB_BIN`).

---

## Task Dependency Order

Task 1 (production fixes) -> Task 2 (backdrop test & protocol fixture updates) -> Task 3 (behaviour/assertion/timeout test updates) -> Task 4 (M5 Max baseline & start thumbnail redraws) -> Task 5 (full suite verification, cleanup, gate & branch review).

Task 4 depends on Tasks 1 to 3 so pixel baselines capture the final production behaviour.

---

### Task 1: Fix production defects (`empty_extent_navigation`, `beyond_edition` `opendal_fetch`, and `token_discipline` native modal blocker)

**Files:**
- Modify: `crates/brightfield-shell/src/pipeline/compose.rs`
- Modify: `crates/brightfield-shell/src/beyond_edition.rs`
- Modify: `crates/brightfield-shell/src/unknown_operator.rs`
- Modify: `crates/brightfield-protocol/src/graph.rs`
- Modify: `crates/brightfield-shell/src/ask_grant.rs`
- Modify: `crates/brightfield-shell/src/window/grants.rs`
- Modify: `crates/brightfield-shell/tests/token_discipline.rs`

**Steps:**
1. In `crates/brightfield-shell/src/pipeline/compose.rs`, update the empty-under-navigation fallback so that when a plot has at least one non-backdrop mark (`!super::is_countries_backdrop(marks[mi])`) and zero non-backdrop marks returned a batch while `plot_extent.is_some() && no_faults && any_real_batch`, synthetic empty `RecordBatch`es are attached for the missing non-backdrop marks (preserving any drawn countries backdrop underneath), recording `plot_x_column`, `plot_y_column`, `plot_fill_column`, and `plot_stroke_column`, and setting `navigated_empty = true`.
2. In `crates/brightfield-shell/src/beyond_edition.rs`, add `UNRUNNABLE_OPERATORS: &[&str] = &["opendal_fetch"]` (documenting that `arc` keeps it in its catalog for reading while Brightfield builds without the `opendal` transport feature), return `Some(Reason::UnknownOperator(op_ref.trim().to_string()))` in `operator_beyond`, update the module doc and `Reason::UnknownOperator` doc to note this, and add a unit test asserting `opendal_fetch@1` is flagged in both `Edition::Full` and `Edition::Managed`. Update the stale comments in `crates/brightfield-shell/src/unknown_operator.rs` and `crates/brightfield-protocol/src/graph.rs` to state that `arc` catalogues `opendal_fetch` in every build and refuses it at run time when the `opendal` feature is off.
3. Move `draw_native_panel_modal_blocker` and `NATIVE_FOLDER_SHEET_MODAL_ID` from `crates/brightfield-shell/src/window/grants.rs` to `crates/brightfield-shell/src/ask_grant.rs`, call it from `src/window/grants.rs`, add its exact `egui::Area::new(egui::Id::new(NATIVE_FOLDER_SHEET_MODAL_ID))` entry to `OVERLAY_ALLOW` in `crates/brightfield-shell/tests/token_discipline.rs`, and add `a_second_hand_rolled_overlay_in_ask_grant_is_still_a_violation`.
4. Run verification, commit, run `cargo xtask ci --step comment-citations`, and close roborev commit review.

**Verification:**
```bash
export ARC_DUCKDB_BIN="$PWD/target/duckdb-cli/duckdb"
cargo xtask ci --step fmt && cargo xtask ci --step clippy
cargo test --locked -p brightfield-shell --lib beyond_edition::
cargo nextest run --locked -p brightfield-shell --test shell -E 'test(/^empty_extent_navigation::/) | test(=open_hand_written::opendal_fetch_and_uv_open_through_arc_with_their_edges_and_no_chip) | test(/^token_discipline::/)'
```
Expected: 0 failures across `beyond_edition` unit tests, `empty_extent_navigation::`, `open_hand_written`, and `token_discipline::`.

---

### Task 2: Update countries-backdrop test expectations and generated YAML capture

**Files:**
- Modify: `crates/brightfield-protocol/tests/chart_text/generated_california_housing.yaml`
- Modify: `crates/brightfield-protocol/tests/chart_text.rs` (if mark ordinals in `chart_text.rs` assume no backdrop)
- Modify: `crates/brightfield-shell/tests/canvas_pane_group.rs`
- Modify: `crates/brightfield-shell/tests/shelf_band.rs`
- Modify: `crates/brightfield-shell/tests/shelf_edit_scheme.rs`
- Modify: `crates/brightfield-shell/tests/shelf_edit_written.rs`
- Modify: `crates/brightfield-shell/tests/shelf_rebind.rs`
- Modify: `crates/brightfield-shell/tests/shelf_undo.rs`
- Modify: `crates/brightfield-shell/tests/operation_from_the_cursor.rs`
- Modify: `crates/brightfield-shell/tests/save_records_operation.rs`

**Steps:**
1. Update mark indices from ghost=0 / subset=1 to backdrop=0 / ghost=1 / subset=2 in `canvas_pane_group.rs`, `shelf_band.rs`, and `shelf_edit_scheme.rs` (`HIGHLIGHTED = 2`).
2. Update `operation_from_the_cursor.rs` and `save_records_operation.rs` to expect `opened` reading the load's housing file alongside the bundled `countries` backdrop source.
3. Update `crates/brightfield-protocol/tests/chart_text/generated_california_housing.yaml` (and any affected mark ordinals in `crates/brightfield-protocol/tests/chart_text.rs`) to match the current generator output with the `countries` data entry and leading `geo` backdrop layer.
4. Update `shelf_edit_written.rs`, `shelf_rebind.rs`, and `shelf_undo.rs` so `with_capture_path` normalises both `opened:` and `countries:` file lines, expected YAML after rebinding `x` off `longitude` strips the removed `geo` backdrop block alongside `projectionType: equirectangular`, and `the_shelfs_x_edit_put_back_gives_the_generated_text` verifies the restored YAML parses back to the exact generated `Spec` while preserving non-hero sections verbatim.
5. Run verification, commit, run `cargo xtask ci --step comment-citations`, and close roborev commit review.

**Verification:**
```bash
export ARC_DUCKDB_BIN="$PWD/target/duckdb-cli/duckdb"
cargo xtask ci --step fmt && cargo xtask ci --step clippy
cargo nextest run --locked -p brightfield-protocol --test chart_text
cargo nextest run --locked -p brightfield-shell --test shell -E 'test(=canvas_pane_group::the_rows_pane_lists_the_rows_the_brush_selects) | test(=operation_from_the_cursor::filter_from_the_cursor_end_to_end) | test(=save_records_operation::a_view_leaves_charts_on_the_load) | test(/^shelf_edit_scheme::/) | test(/^shelf_edit_written::/) | test(=shelf_rebind::save_writes_the_kept_column_and_not_the_one_backed_out_of) | test(/^shelf_undo::/)'
cargo nextest run --locked -p brightfield-shell --test gpu --test-threads 1 -E 'test(=shelf_band::a_colour_written_as_a_literal_is_no_column_and_reads_as_empty)'
```
Expected: 0 failures across `brightfield-protocol::chart_text` and all 14 updated shell/gpu tests (13 `shell`, 1 `gpu`).

---

### Task 3: Update tests for interactive spine, collapsed ribbon, Model Drop, Join workbench, chart checks, Report navigation, Columns tab, header warm-up, headless shelf capture, and contention timeouts

**Files:**
- Modify: `crates/brightfield-shell/tests/inline_key_cleaning.rs`
- Modify: `crates/brightfield-shell/tests/named_controls.rs`
- Modify: `crates/brightfield-shell/tests/navigator_spine.rs`
- Modify: `crates/brightfield-shell/tests/spine_beside_the_model.rs`
- Modify: `crates/brightfield-shell/tests/chart_contract.rs`
- Modify: `crates/brightfield-shell/tests/remove_step.rs`
- Modify: `crates/brightfield-shell/tests/cmd_s_saves_the_protocol.rs`
- Modify: `crates/brightfield-shell/tests/operation_registry.rs`
- Modify: `crates/brightfield-shell/tests/operation_header.rs`
- Modify: `crates/brightfield-shell/tests/shipped_protocol_start.rs`
- Modify: `crates/brightfield-shell/tests/report_view.rs`
- Modify: `crates/brightfield-shell/tests/managed_csv_typing.rs`
- Modify: `crates/brightfield-shell/tests/shelf_band_window.rs`
- Modify: `crates/brightfield-shell/tests/first_launch_onboarding.rs`

**Steps:**
1. Interactive spine: update `inline_key_cleaning.rs` to click the Asset row, `named_controls.rs` to assert `california_housing_sample` instead of `grid`, `navigator_spine.rs:690-695` to replace the vacuous `SpineRole::View` filter with a non-vacuous assertion, and `spine_beside_the_model.rs` to filter clickable table rows by `SpineRole::Asset`.
2. Collapsed ribbon: remove `arrangement::RIBBON_BAND_HEIGHT` from `chart_contract.rs`'s default-boot content-box check; increase places count from 12 to 14 in `remove_step.rs`.
3. Model Drop & Join workbench: update `cmd_s_saves_the_protocol::dropping_a_materialised_join_removes_its_unshared_step_from_manifest` to select the relationship in Model view, click `Drop` in the workbench, and click `Also remove step <step>`; update `operation_registry::every_place_names_an_operation_by_its_title` to expect the docked `Join Profile:` workbench (with right rail on `Columns`) for `join-tables`.
4. Header warm-up: pass an actual column (preferring a column with nulls when present) in `operation_header.rs::window()` so `fill-nulls`'s description is fetched during warm-up.
5. Chart checks, Report navigation, Columns tab, Shelf band capture, and Timeouts:
   - `shipped_protocol_start.rs`: assert zero blocking/advisory diagnostics and `mark_faults`, and assert the sole banner/diagnostic is the documented `ZeroBaseline` check on the log-scaled depth histogram.
   - `report_view.rs`: update `switching_to_report_over_edited_draft_prompts_close_question` to verify `Leaving::OpenReport`'s Versions-backed contract (refusal banner without history store; seamless transition preserving edits in Versions with history store), and bump every worker preview or run wait deadline (including 15 s, 20 s, 30 s, and 45 s waits) to 90 s.
   - `managed_csv_typing.rs`: switch right rail to `Inspector` tab before asserting `FINETYPE` and `geography.location.country`.
   - `shelf_band_window.rs`: inspect pixels inside the map pane's top shelf-band strip (44 pt tall) rather than counting incidental pixels across the full window.
   - `first_launch_onboarding.rs`: replace every run or worker-open iteration-count poll loop (including 80-, 120-, and 400-iteration loops) with a `Duration::from_secs(60)` wall-clock deadline.
6. Run verification, commit, run `cargo xtask ci --step comment-citations`, and close roborev commit review.

**Verification:**
```bash
export ARC_DUCKDB_BIN="$PWD/target/duckdb-cli/duckdb"
cargo xtask ci --step fmt && cargo xtask ci --step clippy
cargo nextest run --locked -p brightfield-shell --test shell -E 'test(=inline_key_cleaning::single_file_protocol_reopen_restores_join_profile_and_key_cleaning) | test(=named_controls::the_list_names_the_first_screens_controls_by_name) | test(/^spine_beside_the_model::every_table_/) | test(=chart_contract::the_window_is_sized_from_the_inspector_rails_declared_width) | test(=remove_step::a_long_list_of_places_scrolls_in_its_share_of_the_pane) | test(=cmd_s_saves_the_protocol::dropping_a_materialised_join_removes_its_unshared_step_from_manifest) | test(=operation_registry::every_place_names_an_operation_by_its_title) | test(=operation_header::a_click_on_the_type_and_on_the_missing_count_start_theirs) | test(=shipped_protocol_start::the_earthquake_map_draws_over_countries)'
cargo nextest run --locked -p brightfield-shell --test managed -E 'test(/^managed_csv_typing::/) | test(/^first_launch_onboarding::/)'
cargo nextest run --locked -p brightfield-shell --features managed-edition --test managed -E 'test(/^managed_csv_typing::/) | test(/^first_launch_onboarding::/)'
cargo nextest run --locked -p brightfield-shell --test gpu --test-threads 1 -E 'test(/^navigator_spine::/) | test(/^report_view::/) | test(=shelf_band_window::a_headless_capture_of_the_dashboard_draws_no_band)'
```
Expected: 0 failures across every updated test.

---

### Task 4: Redraw drifted pixel baselines and start thumbnails on Apple M5 Max

**Files:**
- Modify: `crates/brightfield-shell/tests/snapshots/{geo_quantile,legend_heatmap_density,legend_hexbin_count,mark_options,legend_hero_with_item,legend_hero_diverging,legend_hero_below,legend_short_chart,legend_short_diverging,legend_ring_right_rows,legend_ring_below,typed_formats,typed_sql_spine}_{light,dark}.png`, `protocol_steps_light.png`, and any `front_door*_{light,dark}.png` affected by updated start thumbnails
- Modify: `crates/brightfield-shell/assets/starts/*.png` (updated start thumbnails)

**Steps:**
1. Run the affected `shell` and `gpu` snapshot tests and `front_door::every_shipped_start_still_renders_and_its_*thumbnail_is_current` with `UPDATE_SNAPSHOTS=1` on this Apple M5 Max.
2. Visually inspect representative updated PNGs and confirm zero unintended regressions (only the documented `#779`, `#818`, `#821`, `#822`, `#831`, and countries-backdrop changes).
3. Re-run `front_door::` (and all redrawn baseline tests) WITHOUT `UPDATE_SNAPSHOTS=1` to confirm exact M5 Max passes (`0` failed pixels); if updating `assets/starts/*.png` moved `front_door_{light,dark}` or `front_door_return_{light,dark}`, redraw and verify those too.
4. Commit the redrawn baselines, run `cargo xtask ci --step comment-citations`, and close roborev commit review.

**Verification:**
```bash
export ARC_DUCKDB_BIN="$PWD/target/duckdb-cli/duckdb"
cargo nextest run --locked -p brightfield-shell --test shell -E 'test(/^geo_quantile_baseline::/) | test(/^legend_ring_baseline::/) | test(/^legend_transform_baseline::/) | test(/^mark_options::/) | test(/^typed_formats_baseline::/) | test(/^typed_sql_baseline::/)'
cargo nextest run --locked -p brightfield-shell --test gpu --test-threads 1 -E 'test(/^front_door::/) | test(/^legend_baseline::/) | test(/^legend_below_baseline::/) | test(/^legend_short_chart::/) | test(=surfaces::protocol_steps_light_surface)'
```
Expected: 0 failures without `UPDATE_SNAPSHOTS`.

---

### Task 5: Full-suite verification, cleanup, PR gate, and branch review

**Steps:**
1. Delete `docs/superpowers/specs/2026-12-22-shell-and-gpu-test-fixes-design.md` and `docs/superpowers/plans/2026-12-22-shell-and-gpu-test-fixes.md` (and fold any durable doc note if needed — none expected since docs already reflect the settled behaviour).
2. Re-run the FULL `shell`, `managed`, `managed-edition`, and `gpu` (`--test-threads 1`) suites to prove 0 failures across all ~4,000 shell tests.
3. Push the branch, open a PR (keeping all private planning refs out of public PR text), run `cargo xtask gate <pr>`, run `roborev review --branch --wait --agent claude-code`, fix or answer any Medium+ findings, re-run the gate and branch review if code changed, and wait for `gh pr checks <pr> --watch`.
