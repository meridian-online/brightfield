# Shell, Managed, and GPU End-to-End Test Fixes

## Goal

Restore the `brightfield-shell` `shell`, `managed` (default and `managed-edition`), and `gpu` integration suites to zero failures on `main`, fixing the three underlying production defects surfaced by the failures, updating stale end-to-end test assertions to match merged behaviour documented in `docs/`, hardening contention-sensitive timeouts, and redrawing pixel baselines and start thumbnails on Apple M5 Max.

## Non-goals

- Changing user-visible behaviour already settled and documented in `docs/` (countries backdrop, collapsed default ribbon, interactive Protocol spine without `grid` View sub-rows, Versions-backed internal navigation, docked Join Profile workbench, explicit workbench confirmation for dropping materialised join steps, zero-baseline chart checks, or default Columns tab on Grid).
- Rewriting unrelated tests or expanding coverage outside the failing tests and the three production bugs they expose.
- Modifying `meridian-egui` or `arcform` upstream dependencies.

## Current Baseline Inventory

Measured on `main` (`07950074`, fast-forwarded to `9ae91cf6` with no shell/render changes) on Apple M5 Max with the pinned DuckDB v2.0.1 CLI (`--no-fail-fast`):

- `shell`: 3,202 passed, **42 failed**, 9 skipped.
- `managed` (default): 114 passed, **1 failed**, 4 skipped.
- `managed` (`--features managed-edition`): 114 passed, **2 failed**, 3 skipped.
- `gpu` (`--test-threads 1`): 541 passed, **18 failed**, 1 skipped (of which 2 `report_view` timeout failures passed when re-run uncontended).
- Plus 1 vacuous assertion in `navigator_spine.rs` (`SpineRole::View` filter now always empty after interactive spine dropped `grid` View sub-rows).

Several failures originally listed against `34fd8928` are already fixed on `main` (`surfaces::every_modal_layer_the_shell_shows_is_covered`, `surfaces::shell_palette_open_{light,dark}_surface`, `door_tree::door_tree_{light,dark}_surface`, `shelf_column_route::a_column_selected_on_the_dashboard_moves_the_outlines_cursor_to_its_row`, `typed_sql_baseline::typed_sql_palette_{light,dark}_surface`) and are left untouched.

## Design

### 1. Production Code Fixes

#### 1a. Navigated-empty detection on point maps with a countries backdrop (`crates/brightfield-shell/src/pipeline/compose.rs`)

Generated point maps prepend a literal-filled `geo` countries backdrop mark (`is_countries_backdrop`) at mark ordinal 0. When a reader pans the map past every data row, the data marks return empty (`None` in `batches`), while the countries backdrop still returns polygons. Because `chart_data` is non-empty (holding the backdrop), the empty-under-navigation fallback (`if chart_data.is_empty()`) never runs: `navigated_empty` stays `false`, the data marks' synthetic schemas are omitted, and `plot_fill_column` is lost.

Fix: track whether the plot group contains any non-backdrop mark (`!is_countries_backdrop(marks[mi])`) and whether any non-backdrop mark produced a real batch. When `plot_extent.is_some() && no_faults && any_real_batch` and the plot has at least one non-backdrop mark yet zero non-backdrop marks produced a batch, run the empty-under-navigation fallback for the missing non-backdrop marks: fetch each missing non-backdrop mark's schema from `session.mark_schema(mi)`, push synthetic empty `ChartData` entries (preserving any already-drawn backdrop layer underneath so country outlines stay visible while panned past data), record `plot_x_column`, `plot_y_column`, `plot_fill_column`, and `plot_stroke_column` from those marks, and set `navigated_empty = true`. Because the synthetic data marks have zero rows, no colour scale is fitted, so no legend is drawn and no right legend band is carved.

#### 1b. Feature-gated unrunnable operators in `beyond_edition` (`crates/brightfield-shell/src/beyond_edition.rs`)

Pinned `arcform` now registers `opendal_fetch@1` in its manifest catalog in every build so manifests validate and declare asset edges without the `opendal` transport feature, refusing only at run time (`transport_missing`). Brightfield's `Cargo.toml` enables only `http-fetch` on `arc`, leaving `opendal` disabled. Because `unknown_operator::is_known` probes `Manifest::from_yaml_str`, it now returns `true` for `opendal_fetch@1`, causing `beyond_edition::operator_beyond` to return `None` in `Edition::Full`.

Fix: keep `unknown_operator::is_known` unchanged (so `load_protocol_through_arc` continues reading `opendal_fetch@1` natively with its edges and no opaque chip), and in `beyond_edition::operator_beyond` check a dedicated `UNRUNNABLE_OPERATORS: &[&str] = &["opendal_fetch"]` list of catalog operators whose transport feature this Brightfield build omits, returning `Some(Reason::UnknownOperator(op_ref.trim().to_string()))` in both Full and Managed editions. Update the module doc and `Reason::UnknownOperator` doc in `beyond_edition.rs` to state that `Reason::UnknownOperator` also covers operators `arc` catalogues but this build cannot run, and update the stale comments in `crates/brightfield-shell/src/unknown_operator.rs` and `crates/brightfield-protocol/src/graph.rs` that claimed `opendal_fetch` is absent from the catalog. Add a focused unit test in `beyond_edition.rs` covering `opendal_fetch@1` in both editions.

#### 1c. Native folder-sheet modal blocker token discipline (`crates/brightfield-shell/src/ask_grant.rs`, `src/window/grants.rs`, `tests/token_discipline.rs`)

`src/window/grants.rs` builds an invisible full-viewport `egui::Area::new(egui::Id::new("bf-native-folder-sheet-modal"))` hit-test blocker while a native macOS folder-grant or Protocols-folder sheet is active. `tests/token_discipline.rs` enforces both that `src/window/*` holds zero hand-rolled overlays (`the_window_files_allow_no_hand_rolled_overlays`) and that every `egui::Area::new` outside `meridian-egui` is explicitly justified in `OVERLAY_ALLOW` (capped at five entries, currently four). `meridian-egui`'s `ModalLayer` always paints a scrim and modal card and dismisses on outside click, which is wrong for an OS-rendered sheet that must stay strictly modal without duplicate chrome.

Fix: move the invisible blocker helper `draw_native_panel_modal_blocker` (with `pub(crate) const NATIVE_FOLDER_SHEET_MODAL_ID: &str = "bf-native-folder-sheet-modal"`) out of `src/window/grants.rs` into `src/ask_grant.rs` (which already owns native folder-grant panel plumbing), call it from `src/window/grants.rs`, add its exact `egui::Area::new(egui::Id::new(NATIVE_FOLDER_SHEET_MODAL_ID))` line to `OVERLAY_ALLOW` in `tests/token_discipline.rs` (bringing the allowlist to 5 of 5), and add a negative test verifying that any second hand-rolled overlay in `src/ask_grant.rs` is still caught as a violation.

### 2. Stale Test Expectations Matching Merged Behaviour

#### 2a. Countries backdrop mark ordinals and YAML text (14 tests: 13 `shell`, 1 `gpu`)

- `canvas_pane_group::the_rows_pane_lists_the_rows_the_brush_selects`: update hero mark indices from ghost=0 / subset=1 to backdrop=0 / ghost=1 / subset=2 (`presenting_rows_mark` already returns 2).
- `shelf_band::a_colour_written_as_a_literal_is_no_column_and_reads_as_empty`: target mark ordinal 2 (the highlighted dot layer) instead of 1 (ghost layer).
- `shelf_edit_scheme` (4 tests): update `const HIGHLIGHTED: usize = 2` (backdrop=0, ghost=1, highlighted=2).
- `operation_from_the_cursor::filter_from_the_cursor_end_to_end` and `save_records_operation::a_view_leaves_charts_on_the_load`: assert that the `"opened"` source reads the load's housing file and the only additional source is the bundled `"countries"` backdrop.
- `crates/brightfield-protocol/tests/chart_text/generated_california_housing.yaml` plus `crates/brightfield-protocol/tests/chart_text.rs`, `shelf_edit_written` (3 tests), `shelf_rebind` (1 test), and `shelf_undo` (2 tests): refresh the captured generated YAML to include the `countries` data source and leading `geo` backdrop layer; update `with_capture_path` to normalise both `opened:` and `countries:` `file:` lines; update `expected` text for moving `x` off `longitude` to also strip the removed `geo` backdrop block; and in `the_shelfs_x_edit_put_back_gives_the_generated_text`, assert that re-inserting `longitude` parses back to the exact generated `Spec` (since prepending the backdrop at ordinal 0 uses `rewrite_plot_list`'s block YAML style) while preserving every surrounding tile and header comment verbatim.

#### 2b. Interactive spine, ribbon, Model Drop, Join workbench, Chart checks, Report navigation, Columns tab, Header warm-up, and Timeouts (16 distinct tests: 10 `shell`, 4 `gpu`, 2 `managed` [1 in both default and `managed-edition`, 1 in `managed-edition`], plus 1 vacuous assertion)

- **Interactive spine (`docs/chrome.md`, PR #822):**
  - `inline_key_cleaning::single_file_protocol_reopen_restores_join_profile_and_key_cleaning`: click the `world_cities_joined_countries` `SpineRole::Asset` row directly instead of a removed `grid` `SpineRole::View` sub-row.
  - `named_controls::the_list_names_the_first_screens_controls_by_name`: assert the table's Asset row (`california_housing_sample`) alongside `dashboard` instead of the removed `grid` row.
  - `navigator_spine.rs:690-695`: replace the now-vacuous `SpineRole::View` filter with an explicit assertion that no `grid` View row is emitted and that non-graph rows (`SpineRole::Asset` vs `SpineRole::View`) match the interactive spine contract.
  - `spine_beside_the_model::every_table_of_a_protocol_with_no_saved_model_opens_from_its_row` and `every_table_of_the_retail_model_opens_from_its_row`: filter clickable table rows by `row.role == SpineRole::Asset && row.control` (since `SpineRole::Step` rows are now clickable controls too).
- **Collapsed default ribbon (`window/boot.rs`):**
  - `chart_contract::the_window_is_sized_from_the_inspector_rails_declared_width`: stop subtracting `arrangement::RIBBON_BAND_HEIGHT` because the ribbon starts collapsed by default.
  - `remove_step::a_long_list_of_places_scrolls_in_its_share_of_the_pane`: open 14 saved statement places instead of 12 so the list height (364 pt) overflows the 320 pt share left by the collapsed ribbon and exercises scrolling.
- **Model Drop & Join Profile workbench (`docs/model-joins.md`):**
  - `cmd_s_saves_the_protocol::dropping_a_materialised_join_removes_its_unshared_step_from_manifest`: drive the Join Profile workbench's `Drop` -> `Also remove step <step>` confirmation bar (matching `model_view_join_creation.rs`, which holds that direct `ModelAction::Drop` intentionally keeps the Protocol step).
  - `operation_registry::every_place_names_an_operation_by_its_title`: for `join-tables`, assert it opens the docked `"Join Profile:"` workbench above the grid (and keeps the right rail on `Columns`) instead of opening the Inspector `Operation` section.
- **Header description warm-up:**
  - `operation_header::a_click_on_the_type_and_on_the_missing_count_start_theirs`: pass a real column from the fixture (preferring a column with nulls when present, such as `"house_age"` for `WITH_NULLS`) in `window()`'s warm-up loop so `availability` does not short-circuit `fill-nulls` before `description_of` fetches arc's description.
- **Chart quality checks (`docs/chart-checks.md`):**
  - `shipped_protocol_start::the_earthquake_map_draws_over_countries`: assert zero blocking or advisory diagnostics and zero `mark_faults`, and assert the only banner and diagnostic is the documented `ZeroBaseline` check on the log-scaled depth histogram.
- **Versions-backed internal navigation (`window/closing.rs`):**
  - `report_view::switching_to_report_over_edited_draft_prompts_close_question`: verify both paths of `Leaving::OpenReport` over an edited draft: (1) with no history store configured, switching refuses with the warning banner and preserves the edited draft on canvas; (2) with a Versions history store configured, switching preserves the draft in Versions history and transitions cleanly to `CanvasHolds::Report` with no blocking modal and renders report pages.
- **Columns tab default on Grid (`docs/column-explorer.md`):**
  - `managed_csv_typing::opening_a_csv_populates_semantic_column_types_and_surfaces_failed_cast_rows`: switch the right rail to the `Inspector` tab before asserting `FINETYPE` and `geography.location.country` are drawn in the Inspector.
- **Headless capture shelf check:**
  - `shelf_band_window::a_headless_capture_of_the_dashboard_draws_no_band`: inspect the map pane's top band strip (where the shelf band actually draws, ~6,000 px per cell when present) rather than counting incidental pixels across the entire window where compact header tints share `[230, 238, 235]`.
- **Contention-resilient deadlines:**
  - `first_launch_onboarding.rs`: replace every run or worker-open iteration-count poll loop (including the 80-, 120-, and 400-iteration loops) with a wall-clock `Duration::from_secs(60)` deadline matching sibling worker tests (`first_launch_onboarding::save_and_close_on_staged_protocol_reopens_synchronously_for_add_source_and_focus_on_worker`).
  - `report_view.rs`: raise every worker preview or run wait deadline (including the 15 s, 20 s, 30 s, and 45 s waits) to 90 s so concurrent CPU load does not cause spurious timeouts (`report_view::failed_or_unrun_protocol_shows_status_panel_with_run_action` and `report_view::selecting_report_node_renders_preview_pages_on_worker`).

### 3. Pixel Baselines and Start Thumbnails (M5 Max; 28 tests: 15 `shell`, 13 `gpu`)

Redraw every affected baseline on Apple M5 Max after all code changes land, and visually verify each updated image:

- **Inspector copy rewording (`#831`, 15 PNGs):** `geo_quantile_{light,dark}`, `legend_heatmap_density_{light,dark}`, `legend_hexbin_count_{light,dark}`, `mark_options_{light,dark}`, `legend_hero_with_item_{light,dark}`, `legend_hero_diverging_{light,dark}`, `legend_hero_below_{light,dark}`, `protocol_steps_light`.
- **Y-axis tick placement (`#779`, 6 PNGs):** `typed_formats_{light,dark}`, `legend_short_chart_{light,dark}`, `legend_short_diverging_{light,dark}`.
- **Compact band + floating shelf card + interactive spine + countries backdrop (`#818`, `#821`, `#822`, 6 PNGs):** `legend_ring_right_rows_{light,dark}`, `legend_ring_below_{light,dark}`, `typed_sql_spine_{light,dark}`.
- **Shipped start thumbnails (`assets/starts/*.png` and `*-dark.png`) and any `front_door*` snapshots that embed them:** regenerate with `UPDATE_SNAPSHOTS=1` and re-run `front_door::` in full to confirm both light/dark thumbnail checks and front door surfaces match.

## Calls Made on Hugh's Behalf

Each call below is reversible and preserves documented product behaviour:

1. **Keep `bf-native-folder-sheet-modal` in `src/ask_grant.rs` with an `OVERLAY_ALLOW` entry (5 of 5)** rather than opening a cross-repo `meridian-egui` PR for an invisible native-sheet hit blocker. Reversible by adding a blocker primitive to `meridian-egui` later and removing the allowlist entry.
2. **Keep `opendal_fetch@1` mapped to `Reason::UnknownOperator` in `beyond_edition::operator_beyond`** via a `UNRUNNABLE_OPERATORS` constant rather than adding a new `Reason` variant or upstream `arc::spec` export. Reversible if Brightfield later enables `opendal` or `arc::spec` exports `missing_feature`.
3. **Update `report_view::switching_to_report_over_edited_draft_prompts_close_question` to test `Leaving::OpenReport`'s Versions-backed contract** (refusal without history store, seamless transition with history store) rather than reverting `window/closing.rs` to modal prompts. Matches every sibling internal-navigation test in the suite.
4. **Update `cmd_s_saves_the_protocol::dropping_a_materialised_join_removes_its_unshared_step_from_manifest` to exercise the Join Profile workbench's `Drop` -> `Also remove step` confirmation bar** rather than changing `ModelAction::Drop` to delete steps without confirmation (which `model_view_join_creation.rs` explicitly forbids).
