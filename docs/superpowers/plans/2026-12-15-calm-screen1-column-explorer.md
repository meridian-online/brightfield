# Calm Two-Surface Screen 1 and Unified Column Explorer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Transform Brightfield's Screen 1 on single-file open at 1440x900 into a calm two-surface workspace (Data Grid with compact distribution headers and layered column shading beside a unified zero-click Column Explorer rail with a collapsible pinned auto-chart mini-map), with a thin growing Protocol spine, collapsed ribbon and console defaults, live self-excluding cross-filter recomputation, and inline chart shelf encoding popovers.

**Architecture:** Extend `meridian-design` with semantic `ColumnShading` tokens, extend `brightfield-engine` profiling in-place within `SCANS_PER_SOURCE = 3` (adding Pass-3 exact top-10 categorical counts, 24-bin temporal bucketing, clamped distinct counts, and on-demand `log`/`symlog` re-binning), then rebuild Screen 1 defaults, the thin pending-step spine, the pure-egui `[Columns | Inspector]` right rail, the auto-hiding mini-map card, `WarmPreview` live cross-filter recomputation, and inline shelf popovers in `brightfield-workbench` and `brightfield-shell`.

**Tech Stack:** Rust 1.95+, `egui 0.35`, `meridian-design` / `meridian-egui`, DuckDB (`1.20001.0`), `egui_kittest`, `cargo-nextest`.

**Spec:** `docs/superpowers/specs/2026-12-15-calm-screen1-column-explorer-design.md`

## Global Constraints

- **Arrangement single source of truth:** Every band and rail measure is declared once in `crates/brightfield-workbench/src/arrangement.rs` and verified by `the_drawn_regions_match_the_declared_arrangement`; `no_shipped_region_floats` continues to hold.
- **Design system tokens only:** All colours, type inks, resting column washes, active role washes, and bar fills come from `meridian-design` / `meridian-egui` semantic tokens clearing >= 4.5:1 text contrast in both Light and Dark modes. Zero hardcoded RGB literals in `brightfield-shell`.
- **Engine scan ceiling:** Full-table and filtered profiling must never exceed `SCANS_PER_SOURCE = 3` physical leaf scans per 64-column chunk, and displayed `distinct` must satisfy `distinct <= non_null.min(row_count)`.
- **Public repository hygiene:** Zero private planning identifiers, local filesystem paths, or competitor product names in code, doc comments, commit messages, or docs.
- **Doc comments and verification:** Keep `///` doc blocks attached directly to their target items (`cargo xtask ci --step comment-citations`), run touched `brightfield-shell` `shell` and `gpu` tests before pushing, and redraw visual baselines only on local Apple Silicon.

## Review Focus

1. **SQL-special categorical values (`\N`, `O'Hare`, empty string `""`, SQL `NULL`):** Clicking a categorical bar with quotes, backslashes, empty strings, or `NULL` must emit valid DuckDB SQL without syntax errors or conflating string `"NULL"` with SQL `NULL` (pinned in Task 8).
2. **Wide (> 64 columns), 0-row, and all-null tables:** Pass-3 top-value counting and temporal bucketing must preserve `SCANS_PER_SOURCE = 3` across 64-column chunks and render 0-row / all-null columns cleanly without division by zero or panics (pinned in Tasks 2 and 6).
3. **In-flight filter races, document swaps, and unrun 128-row previews:** Stale worker profiles arriving after a brush clear or file switch must be dropped by revision key, and unrun steps must disable bar-click filtering and histogram brushing with the honest preview notice (pinned in Task 8).
4. **Legacy persisted layouts (`grid_layout: list|charts`, absent `ribbon_collapsed`):** Older workspace layout files must deserialise cleanly, default absent `ribbon_collapsed` to `true`, and map retired `list`/`charts` grid layouts onto `rows` with an open `Columns` rail (pinned in Tasks 3 and 6).
5. **Viewport-clamped inline encoding popovers on multi-step Protocols:** Opening `mark`, `x`, `y`, or `colour` near window edges or on a 5+ step Protocol must anchor beside the shelf pill with >= 180 pt visible scroll area and never clip to zero rows (pinned in Task 9).

## Task Dependency Order

```
Task 1 (design tokens + pin) ──┬──► Task 5 (grid column shading + compact categorical headers)
Task 2 (engine profiling)   ───┼──► Task 6 (unified [Columns | Inspector] rail) ──► Task 7 (mini-map card)
Task 3 (Screen 1 defaults)  ───┼──► Task 4 (thin spine pending marks + failed-rows badge)
                               └──► Task 8 (cross-filter + WarmPreview recomputation) [after 2, 4, 6, 7]
                               └──► Task 9 (inline shelf popovers, docs fold, baselines, full gate) [after 4..8]
```

Tasks 1, 2, and 3 are independent and may run in parallel.

---

### Task 1: Add `ColumnShading` Semantic Tokens in `design` and Bump Pin

**Files:**
- Modify (in `meridian-online/design`): `meridian-design/src/semantic.rs`
- Test (in `meridian-online/design`): `meridian-design/src/semantic.rs` (contrast gate tests)
- Modify (in `brightfield`): `Cargo.toml`, `Cargo.lock`

**Interfaces:**
- Produces (in `meridian_design::semantic`):
  - `pub struct ColumnShading` on `Semantic` (`pub column_shading: ColumnShading`) with fields: `numeric_ink`, `text_ink`, `temporal_ink`, `sentinel_ink`, `sentinel_fill`, `numeric_wash`, `text_wash`, `temporal_wash`, `numeric_accent`, `text_accent`, `temporal_accent`, `source_wash`, `source_bar`, `preview_wash`, `preview_bar`, `invalid_wash`, `numeric_bar_fill`, `numeric_bar_stroke`, `categorical_bar_fill`, `temporal_bar_fill`, `other_hatch` (all `Rgba`).

- [ ] **Step 1: Write failing contrast tests in `meridian-design/src/semantic.rs`**

Add `column_shading_inks_clear_aa_contrast_on_all_column_washes`: for both `LIGHT` and `DARK`, assert `contrast_ratio(numeric_ink, numeric_wash) >= 4.5`, `contrast_ratio(text_ink, text_wash) >= 4.5`, `contrast_ratio(temporal_ink, temporal_wash) >= 4.5`, `contrast_ratio(text_ink, source_wash) >= 4.5`, `contrast_ratio(text_ink, preview_wash) >= 4.5`, and `contrast_ratio(sentinel_ink, sentinel_fill) >= 4.5`, and assert `numeric_wash != text_wash && text_wash != temporal_wash`.

- [ ] **Step 2: Run design test suite to verify failure**

Run (in `design`): `cargo test -p meridian-design column_shading`
Expected: FAIL (`no field column_shading on type Semantic`).

- [ ] **Step 3: Define `ColumnShading` and populate `LIGHT` and `DARK` in `meridian-design/src/semantic.rs`**

Derive every token from `design`'s existing light/dark scales (`GREEN_*`, `BLUE_*`, `MARITIME_*`, `AMBER_*`, `RED_*`, `GRAY_*`, and violet/purple ramp if present, or muted maritime/indigo accent) with 3 to 5% alpha/luminance separation for resting washes and clean override contrast for `source_wash` / `preview_wash` / `invalid_wash`.

- [ ] **Step 4: Run `design` full test suite and commit + push `design` PR, then bump `meridian-design` and `meridian-egui` rev in `brightfield/Cargo.toml`**

Run (in `design`): `cargo test` (~5s)
Run (in `brightfield`): `cargo check -p brightfield-shell` (~15s incremental)
Expected: PASS.

- [ ] **Step 5: Commit in `brightfield`**

```bash
git add Cargo.toml Cargo.lock
git commit -m "Bump design tokens pin for grid column shading and explorer fills"
```

---

### Task 2: Engine Profiling Extensions (`top_values`, Temporal Bucketing, Clamped Distinct, Re-Bin)

**Files:**
- Modify: `crates/brightfield-engine/src/profile.rs`
- Modify: `crates/brightfield-engine/src/profiler.rs`
- Test: `crates/brightfield-engine/tests/` (or inline tests in `profiler.rs`)

**Interfaces:**
- Produces (in `brightfield_engine::profile`):
  - `pub struct TopValue { pub value: String, pub count: u64 }`
  - `pub struct TemporalDistribution { pub min_us: i64, pub max_us: i64, pub bins: [u64; DISPLAY_BINS] }`
  - On `ColumnProfile`: `pub top_values: Vec<TopValue>`, `pub distinct_approximate: bool`, and on `TemporalQuantiles`: `pub distribution: Option<TemporalDistribution>`.
  - On `Session` / `Profiler`: `pub fn rebin_numeric_column(&self, table: &str, column: &str, where_sql: Option<&str>, scale: RebinScale) -> Result<NumericRebin, String>` (`RebinScale::{Log, Symlog}`, returning 24 bin edges + counts).

- [ ] **Step 1: Write failing engine tests**

Add tests in `crates/brightfield-engine/src/profiler.rs`:
1. `top_values_counts_exact_frequencies_and_preserves_scan_budget`: profile a table containing `\N` (21% of rows), repeated categories, a constant 1-value column, and a numeric column; assert `top_values[0] == TopValue { value: "\\N", count: ... }`, constant column has `top_values.len() == 1` with `count == row_count`, `top == Some("\\N")`, and DuckDB `EXPLAIN` leaf-scan count stays `<= SCANS_PER_SOURCE` (`3`).
2. `distinct_count_is_clamped_to_non_null_rows`: profile a high-cardinality string column where `approx_count_distinct` overshoots; assert `col.distinct <= col.non_null.min(row_count)` and `col.distinct_approximate` is set accurately.
3. `temporal_column_produces_24_bins_in_pass_three`: profile a table with `DATE` and `TIMESTAMP` columns; assert `temporal.distribution` holds `DISPLAY_BINS` counts summing to `non_null` within `SCANS_PER_SOURCE = 3`.
4. `wide_empty_and_all_null_tables_profile_cleanly`: profile a 70-column table (> 64 chunk), a 0-row table, and an all-null string/date/number table; assert zero errors, `SCANS_PER_SOURCE` respected per chunk, and empty `top_values` / `None` distributions.
5. `rebin_numeric_column_handles_log_and_symlog`: verify 24 transformed bins for skewed positive data (`Log`) and negative-to-positive data (`Symlog`, e.g. `-1266` to `14472`).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-engine top_values_counts_exact` (~10s)
Expected: FAIL (missing `top_values` field).

- [ ] **Step 3: Implement Pass-2 candidate list, Pass-3 exact top-10 counts + temporal 24-bin bucketing, distinct clamping, and `rebin_numeric_column`**

In `profiler.rs`:
- Pass 2: select full `approx_top_k("col", 10)` list (encoded as JSON/array text) instead of `[1]`, extracting up to 10 candidate strings per categorical column; clamp `distinct` to `non_null.min(row_count)` and track `distinct_approximate`.
- Pass 3 (single scan per 64-column chunk): append `COUNT(*) FILTER (WHERE CAST("col" AS VARCHAR) = '<escaped>')` for each Pass-2 candidate value (using single-quote SQL escaping) and `width_bucket` / `floor` 24-bin `epoch_us` counts for each temporal column with `min_us < max_us`. Sort `top_values` by `(Reverse(count), value)` and derive `top` from `top_values.first()`.
- Implement `rebin_numeric_column` using DuckDB `ln(val)` for `Log` (`WHERE val > 0`) and `sign(val) * ln(1 + abs(val))` for `Symlog`.

- [ ] **Step 4: Run `brightfield-engine` tests and clippy**

Run: `cargo nextest run -p brightfield-engine && cargo xtask ci --step clippy` (~20s)
Expected: PASS, including existing `SCANS_PER_SOURCE` scan-count assertions.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-engine/src/profile.rs crates/brightfield-engine/src/profiler.rs
git commit -m "Add exact top-10 categorical counts, temporal bins, and clamped distinct to profiler"
```

---

### Task 3: Calm Screen 1 Layout Defaults and Arrangement Updates

**Files:**
- Modify: `crates/brightfield-workbench/src/arrangement.rs`
- Modify: `crates/brightfield-workbench/src/persist.rs`
- Modify: `crates/brightfield-shell/src/spine.rs`
- Modify: `crates/brightfield-shell/src/window/boot.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Modify: `crates/brightfield-shell/src/window/rails.rs`
- Test: `crates/brightfield-workbench/tests/layout_file.rs`, `crates/brightfield-shell/tests/calm_screen1.rs` (new, registered in `Cargo.toml` / `tests/shell.rs` per `docs/shell-tests.md`)

**Interfaces:**
- Produces:
  - `arrangement::INSPECTOR_RAIL_WIDTH = 348.0`, `arrangement::INSPECTOR_RAIL_MIN_WIDTH = 220.0`.
  - `SavedLayout::ribbon_collapsed` defaults to `true` (including deserialising legacy files without the key).
  - `MeridianApp` open-document initialiser distinguishes raw single-file drop (`NodeView::Grid` with `GridDensity::Compact`, `SpineWidth::Thin`, `LEDGER_RAIL` collapsed, right rail open) vs authored saved/getting-started Protocol (authored dashboard/chart, `SpineWidth::List`, `ribbon_collapsed = true`, `LEDGER_RAIL` collapsed, right rail collapsed on pure dashboard).

- [ ] **Step 1: Write failing layout and Screen 1 default tests**

Add in `crates/brightfield-shell/tests/calm_screen1.rs` (and update `crates/brightfield-workbench/tests/layout_file.rs`):
1. `single_file_drop_opens_calm_two_surface_screen1_at_1440x900`: open a multi-column CSV via `Boot::data_file`, render at 1440x900, and assert `ribbon_collapsed == true`, `spine_width() == SpineWidth::Thin`, `LEDGER_RAIL` collapsed, `INSPECTOR_RAIL` open at ~348 pt, active canvas view is `NodeView::Grid` with `GridDensity::Compact`, and `>= 4` whole grid columns drawn.
2. `authored_protocol_opens_dashboard_with_calm_chrome`: open a getting-started Protocol carrying an authored dashboard; assert authored dashboard is on canvas, `ribbon_collapsed == true`, `LEDGER_RAIL` collapsed, `spine_width() == SpineWidth::List`.
3. `legacy_layout_file_without_ribbon_field_defaults_collapsed`: deserialise a layout JSON lacking `ribbon_collapsed` and assert `ribbon_collapsed == true`; explicit `ribbon_collapsed: false` is respected.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-workbench --test layout_file && cargo nextest run -p brightfield-shell --test shell calm_screen1::` (~25s)
Expected: FAIL (`ribbon_collapsed == false`, `SpineWidth::List`, split dashboard on open).

- [ ] **Step 3: Update arrangement constants, `SavedLayout` default, and raw-file vs authored-Protocol boot defaults**

- Update `INSPECTOR_RAIL_WIDTH` (`348.0`) and `INSPECTOR_RAIL_MIN_WIDTH` (`220.0`) in `arrangement.rs`.
- Default `SavedLayout::ribbon_collapsed` to `true` via `#[serde(default = "default_true")]` in `persist.rs`.
- On raw single-file open (`Boot::data_file` / `Boot::of_one_source` with no saved chart/dashboard), boot canvas onto `NodeView::Grid` (keeping the generated auto-chart in `ChartDoc` for the mini-map and `Chart ⌥⌘C` / Split `⌘\`!), set `spine_width = SpineWidth::Thin`, collapse `LEDGER_RAIL`, keep right rail open, and use `GridDensity::Compact` in `window/frame.rs` instead of forcing `GridDensity::Full`.
- Update existing unit/shell tests that pinned the previous open-ribbon / `SpineWidth::List` / 4-pane defaults (`tests/ribbon.rs`, `tests/spine_widths.rs`, `tests/arrangement.rs`).

- [ ] **Step 4: Run verification tests**

Run: `cargo nextest run -p brightfield-workbench && cargo nextest run -p brightfield-shell --test shell calm_screen1:: ribbon:: spine_widths:: arrangement::` (~45s)
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-workbench/ crates/brightfield-shell/
git commit -m "Default single-file Screen 1 to calm Grid, thin spine, and collapsed ribbon and console"
```

---

### Task 4: Thin Protocol Spine Pending Draft Marks (Option 2A) and Failed-Rows Quarantine Badge

**Files:**
- Modify: `crates/brightfield-shell/src/spine.rs`
- Modify: `crates/brightfield-shell/src/protocol/spine.rs`
- Modify: `crates/brightfield-shell/src/protocol/outline_pane.rs`
- Modify: `crates/brightfield-shell/src/window/grid_pane.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Test: `crates/brightfield-shell/tests/calm_screen1.rs`

**Interfaces:**
- Consumes: Task 3 (`SpineWidth::Thin` default on single-file open).
- Produces:
  - `pub struct PendingSpineStep { pub kind: PendingStepKind, pub summary: String, pub parent_table: String }` (`PendingStepKind::{Filter, Sort, FilterAndSort}`) derived from unrecorded `grid_view().condition` / `order_by` on `MeridianApp` and passed into `ProtocolDoc` / `spine_thin_ui` and `List`/`Graph` spine rendering.
  - `pub struct QuarantineBadgeInfo { pub table_name: String, pub failed_rows: u64 }` rendered in `grid_pane.rs` header beside `[Grid | Chart]` and as a warning diamond mark in `spine_thin_ui`.

- [ ] **Step 1: Write failing tests for pending draft marks and quarantine badge**

Add to `crates/brightfield-shell/tests/calm_screen1.rs`:
1. `keep_as_filter_appends_pending_mark_on_thin_spine_and_turns_solid_on_save`: brush or filter, invoke `keep-selection-as-filter` (`⇧W`), assert `thin_marks_drawn` contains a `Pending` mark with tooltip naming the filter and `⌘S`; clear filter -> pending mark vanishes; re-apply + save (`⌘S`) -> mark becomes solid recorded step.
2. `thin_spine_click_opens_table_grid_and_quarantine_badge_switches_to_failed_table`: open a table with a `<table>__failed` quarantine table (> 0 rows); assert thin spine draws warning mark, Grid header draws clickable `<N> failed rows` badge, clicking the badge switches Grid directly to `<table>__failed`, and a table with 0 failed rows draws no badge.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell calm_screen1::keep_as_filter calm_screen1::thin_spine_click` (~20s)
Expected: FAIL.

- [ ] **Step 3: Implement pending draft marks and quarantine badge**

- Derive `Option<PendingSpineStep>` from unrecorded footer `where`/`order_by` in `MeridianApp` before drawing the navigator rail.
- In `outline_pane.rs` (`spine_thin_ui`) and `protocol/spine.rs`: draw dashed/hollow accent node + dashed connector for `PendingSpineStep` (with hover tooltip `"Pending: <summary> · Press ⌘S to save step"`), warning-ink diamond mark for `<table>__failed`, and route a click on any table mark in `Thin` or `List` directly to that table's Grid.
- In `grid_pane.rs`: draw the clickable warning-token pill `<N> failed rows` beside `[Grid | Chart]` when a companion quarantine table has `row_count > 0` (and a `← Back to <table>` link when viewing the quarantine table).

- [ ] **Step 4: Run tests**

Run: `cargo nextest run -p brightfield-shell --test shell calm_screen1:: spine_pick:: navigator_spine::` (~35s)
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/spine.rs crates/brightfield-shell/src/protocol/ crates/brightfield-shell/src/window/ crates/brightfield-shell/tests/calm_screen1.rs
git commit -m "Add pending draft marks on thin spine and clickable failed-rows quarantine badge"
```

---

### Task 5: Layered Grid Column Shading (Option S3 + S2 Washes) and Compact Categorical Headers

**Files:**
- Modify: `crates/brightfield-shell/src/data_grid.rs`
- Modify: `crates/brightfield-shell/src/column_header.rs` (or header band module in `brightfield-shell`)
- Modify: `crates/brightfield-shell/src/window/grid_pane.rs`
- Test: `crates/brightfield-shell/tests/grid_column_shading.rs` (new, registered per `docs/shell-tests.md`)

**Interfaces:**
- Consumes: Task 1 (`Semantic::column_shading`), Task 2 (`ColumnProfile::top_values`), Task 3 (`GridDensity::Compact` on `NodeView::Grid`).
- Produces:
  - `pub enum ColumnTypeFamily { Numeric, Text, Temporal, Other }`
  - `pub enum ColumnRoleWash { None, Source, Filtered, Preview }`
  - Extended `CellInk::{Primary, Secondary, Muted, Numeric, Text, Temporal, Sentinel}` and `is_known_sentinel(s: &str) -> bool` helper (detecting `\N`, `NA`, `N/A`, `NULL`, `null`, `None`, `NaN`).

- [ ] **Step 1: Write failing tests for column shading and compact categorical headers**

Add in `crates/brightfield-shell/tests/grid_column_shading.rs`:
1. `cells_take_storage_type_ink_and_resting_wash_in_light_and_dark`: assert numeric, text, and temporal columns resolve to distinct `column_shading` inks and resting washes in both Light and Dark, `NULL` uses `CellInk::Muted` italic, and `\N` uses `CellInk::Sentinel` + `sentinel_fill`.
2. `active_source_and_preview_role_washes_override_resting_type_wash`: assert a column tagged `ColumnRoleWash::Source` / `Filtered` uses `source_wash` + header `source_bar`, and `ColumnRoleWash::Preview` uses `preview_wash` + `preview_bar`, overriding resting type wash.
3. `compact_categorical_grid_header_draws_top_value_bar_instead_of_blank_box`: assert populated string and constant 1-value columns paint proportion bars in `GridDensity::Compact` headers (never empty boxes).

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell grid_column_shading::` (~20s)
Expected: FAIL.

- [ ] **Step 3: Implement layered column shading in `data_grid.rs` and categorical proportion bars in compact headers**

- Paint resting vertical column wash (`numeric_wash` / `text_wash` / `temporal_wash`) + 2 pt header top accent rule per column, overridden by `source_wash` + `Source`/`Filtered` role strip or `preview_wash` + `Preview` role strip when an operation form or Column Explorer filter targets that column.
- Paint invalid-value cells with `invalid_wash` where FineType marks a cell invalid.
- Resolve cell foreground colour from `Semantic::column_shading` by `ColumnTypeFamily`, with `CellInk::Sentinel` pill styling on literal sentinel tokens and `CellInk::Muted` italic on SQL `NULL`.
- In compact headers (`GridDensity::Compact`), render top-value / cardinality bars for text/categorical and constant columns from `ColumnProfile::top_values` (matching the Column Explorer visual language).

- [ ] **Step 4: Run tests**

Run: `cargo nextest run -p brightfield-shell --test shell grid_column_shading:: text_ink_frame::` (~30s)
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/data_grid.rs crates/brightfield-shell/src/column_header.rs crates/brightfield-shell/src/window/grid_pane.rs crates/brightfield-shell/tests/grid_column_shading.rs
git commit -m "Add layered storage-type and role column shading and categorical compact headers"
```

---

### Task 6: Unified `[Columns | Inspector]` Right Rail and Pure-egui Column Explorer

**Files:**
- Create: `crates/brightfield-shell/src/column_explorer.rs`
- Modify: `crates/brightfield-shell/src/inspector.rs`
- Modify: `crates/brightfield-shell/src/window/rails.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Modify: `crates/brightfield-shell/src/window/grid_pane.rs`
- Modify: `crates/brightfield-shell/src/protocol/outline_pane.rs`
- Test: `crates/brightfield-shell/tests/column_explorer.rs` (new, registered per `docs/shell-tests.md`)

**Interfaces:**
- Consumes: Task 1 (`ColumnShading` bar fills), Task 2 (`ColumnProfile::top_values`, `TemporalDistribution`, `rebin_numeric_column`, clamped `distinct`), Task 3 (open right rail at `348.0 pt`).
- Produces:
  - `pub enum RightRailTab { Columns, Inspector }` on `MeridianApp` (auto-switches to `Inspector` on operation form / step pick and restores via `RailBeforeAsk`).
  - `pub struct ColumnExplorerState` (expanded column set, filter query, sort field/dir, per-column numeric scale map, on-demand re-bin cache, session `showing_examples`).
  - `pub enum ExplorerAction { ToggleValueFilter { col: String, value: Option<String> }, BrushRange { col: String, predicate: String }, ClearFilters, KeepAsFilter, ExpandMiniMap, ToggleMiniMapCollapsed }` returned from `draw_column_explorer(...)`.

- [ ] **Step 1: Write failing tests for Column Explorer rail and retired duplicate surfaces**

Add in `crates/brightfield-shell/tests/column_explorer.rs`:
1. `columns_rail_renders_all_column_types_with_zero_empty_boxes`: open a table with numeric, temporal, sentinel-heavy string (`\N` 21%), constant 1-value, and 0-row/all-null edge cases; assert zero blank placeholder boxes, `1 const` indicator on constant columns, `\N 21%` readout, exact `distinct <= row_count`, and unclipped `99.4%` / `4.6%` invalid share readouts.
2. `clicking_column_row_expands_inline_card_with_top10_and_percentiles`: click a string row -> asserts top-10 rows + counts + `%` + hatched `Other` row; click a numeric row -> asserts step-histogram, rug, quartiles, `min..sd`, and `auto · linear · log · symlog` switch triggering `rebin_numeric_column` on `log`/`symlog`.
3. `sort_resets_scroll_and_legacy_grid_layouts_retire_cleanly`: changing sort field resets vertical scroll to `0.0`; Grid pane header omits `rows · list · charts`; `SIDE_LIST_FROM` duplicate side list is absent; Inspector omits `FIELDS` and `ENCODING`; `OUTLINE` column list is absent from the left rail; opening an operation form switches right rail to `Inspector` and `Esc` restores `Columns`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell column_explorer::` (~20s)
Expected: FAIL.

- [ ] **Step 3: Build `column_explorer.rs` and consolidate the right rail and grid header**

- Implement pure-egui compact rows (~25 pt, hairline-separated, right-aligned tabular figures, FineType glyph, lavender numeric / mint temporal / sky-blue categorical + amber sentinel proportion bar, key summary, unclipped null/invalid `%`) and 1-click inline expanded cards (numeric histogram + dashed zero line + rug + quartile ladder + scale switch + stats; temporal 24-bin histogram + span + quantiles; categorical top-10 + counts + `%` + hatched `Other` + `NULL`).
- Add `Filter columns…` search, `Source / Name / Valid / Distinct` sort (resetting `ScrollArea` offset on change), and `Examples` toggle.
- Add `[Columns (N) | Inspector]` tab strip to `INSPECTOR_RAIL`; remove `Section::Fields` and `Section::Encoding` from `inspector::sections_for`; retire `rows · list · charts` header switch and `SIDE_LIST_FROM` side list from `grid_pane.rs` (mapping legacy `SavedLayout` values cleanly onto `rows`); remove bottom-left `OUTLINE` column list from `outline_pane.rs`.

- [ ] **Step 4: Run tests**

Run: `cargo nextest run -p brightfield-shell --test shell column_explorer:: inspector:: protocol_contract::` (~40s)
Expected: PASS (updating retired `OUTLINE` / `FIELDS` assertions in legacy tests).

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/column_explorer.rs crates/brightfield-shell/src/inspector.rs crates/brightfield-shell/src/window/ crates/brightfield-shell/src/protocol/outline_pane.rs crates/brightfield-shell/tests/
git commit -m "Add unified pure-egui Column Explorer rail and retire duplicate column views"
```

---

### Task 7: Collapsible Auto-Chart Mini-Map Card at Top of `Columns` Tab (Option A)

**Files:**
- Create: `crates/brightfield-shell/src/mini_map_card.rs`
- Modify: `crates/brightfield-shell/src/column_explorer.rs`
- Modify: `crates/brightfield-shell/src/app/` (stripped-axes mini composition flag on `HERO_PLOT`)
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Test: `crates/brightfield-shell/tests/column_explorer.rs`

**Interfaces:**
- Consumes: Task 6 (`draw_column_explorer`, `ExplorerAction::{ExpandMiniMap, ToggleMiniMapCollapsed}`), existing `LiveDashboard` / `HERO_PLOT`.
- Produces:
  - `pub struct MiniMapCardState { pub collapsed: bool }` (session state on `MeridianApp`).
  - `ChartDoc::compose_hero_mini(&mut self, width: f32, height: f32)` composing `HERO_PLOT` without axes/region clutter when canvas is Grid-only, automatically bypassed when canvas shows Split (`⌘\`) or Chart (`⌥⌘C`).

- [ ] **Step 1: Write failing tests for mini-map lifecycle**

Add to `crates/brightfield-shell/tests/column_explorer.rs`:
1. `mini_map_renders_pinned_at_top_of_columns_and_collapses_to_one_line`: on a coordinate CSV (`airports.csv`), assert mini-map card renders above column rows (~125 pt preview), chevron collapses it to ~26 pt exposing all 14 rows without scroll, and tables with no auto-chart omit the card.
2. `clicking_mini_map_expands_split_and_auto_hides_card`: clicking the preview or `Expand ↗` opens Split view (`⌘\`) with the full hero chart on the canvas and auto-hides the mini-map card; returning to Grid-only restores the mini-map card in its previous collapse state.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell column_explorer::mini_map` (~20s)
Expected: FAIL.

- [ ] **Step 3: Implement `mini_map_card.rs` and auto-hide logic in `frame.rs`**

- When `canvas_shows_hero == false` and an auto-chart exists, render `MiniMapCard` pinned above the Column Explorer's search/sort strip using `ChartDoc::compose_hero_mini`, with hover tooltip, collapse chevron `▾`/`▸`, and `Expand ↗`.
- Because `INSPECTOR_RAIL` draws before `CentralPanel`, determine `canvas_shows_hero` from `self.projection` / split state before drawing the right rail so `HERO_PLOT` is composed strictly once per frame at either mini-card size or canvas size.
- Ensure active `Coordinator` selections propagate into the mini-map texture so filtered points highlight live.

- [ ] **Step 4: Run tests**

Run: `cargo nextest run -p brightfield-shell --test shell column_explorer::` (~30s)
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/mini_map_card.rs crates/brightfield-shell/src/column_explorer.rs crates/brightfield-shell/src/app/ crates/brightfield-shell/src/window/frame.rs crates/brightfield-shell/tests/column_explorer.rs
git commit -m "Add collapsible auto-chart mini-map card to Column Explorer with Split auto-hide"
```

---

### Task 8: Cross-Filter Bar Clicks, Histogram Brushing, and `WarmPreview` Live Recomputation

**Files:**
- Create: `crates/brightfield-shell/src/explorer_filter.rs`
- Modify: `crates/brightfield-shell/src/window/column_profiles.rs`
- Modify: `crates/brightfield-shell/src/column_explorer.rs`
- Modify: `crates/brightfield-shell/src/window/frame.rs`
- Test: `crates/brightfield-shell/tests/explorer_crossfilter.rs` (new, registered per `docs/shell-tests.md`)

**Interfaces:**
- Consumes: Task 2 (`Profiler` / `ColumnProfile`), Task 4 (`PendingSpineStep` via `Keep as filter`), Task 6 (`ExplorerAction`), Task 7 (`Coordinator` filter sync).
- Produces:
  - `pub struct ExplorerFilterState` holding per-column categorical value sets (`BTreeMap<String, BTreeSet<Option<String>>>`) and per-column range predicates (`BTreeMap<String, String>`), with:
    - `pub fn combined_sql(&self, grid_where: Option<&str>, chart_brush: Option<&str>) -> Option<String>`
    - `pub fn sql_excluding_column(&self, col: &str, grid_where: Option<&str>, chart_brush: Option<&str>) -> Option<String>`
    - `pub fn format_equality_clause(col: &str, values: &BTreeSet<Option<String>>) -> String` (proper SQL quoting for `\N`, `O'Hare`, `""`, and `IS NULL`).

- [ ] **Step 1: Write failing tests covering cross-filter SQL, self-exclusion, races, previews, and limit notice**

Add in `crates/brightfield-shell/tests/explorer_crossfilter.rs`:
1. `sql_quoting_handles_backslashes_single_quotes_empty_and_null`: assert `format_equality_clause` produces valid DuckDB predicates for `\N`, `O'Hare`, `""`, string `"NULL"`, and SQL `NULL` (verified against a real DuckDB query!).
2. `bar_click_multi_select_self_excludes_and_recomputes_sibling_columns`: click `\N` in `iata` -> grid narrows to 21% rows, `country`/`altitude` profiles recompute live, `iata` retains sibling values (self-excluded) with `\N` highlighted; click a second value -> OR-accumulates `IN (...)`; click `\N` again -> removes `\N`; press `Clear` -> snaps immediately back to cached whole-table profile.
3. `keep_as_filter_promotes_bar_click_and_appends_pending_spine_mark`: click `\N`, press `⇧W`, assert grid `where` holds `"iata" = '\N'`, ephemeral bar selection retires without double-filtering, and thin spine shows the pending draft mark.
4. `stale_worker_response_after_swap_is_discarded_and_unrun_step_disables_clicks`: verify revision gating drops stale filtered profiles on document swap/clear, and an unrun step's 128-row preview disables clicks with `"Run the step to brush its columns"`.
5. `preview_limit_shows_explicit_whole_table_notice`: simulate a file over `PREVIEW_FILE_LIMIT_BYTES` or non-file join under an active filter; assert Column Explorer shows `"Showing whole-table profiles (filter preview limit)"` rather than silently showing unfiltered counts as filtered.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell explorer_crossfilter::` (~20s)
Expected: FAIL.

- [ ] **Step 3: Implement `explorer_filter.rs` and upgrade `column_profiles.rs` to `WarmPreview` + self-excluded queries**

- Publish `ExplorerFilterState` predicates into `Coordinator` (so the Grid, mini-map, and hero chart cross-filter synchronously) and wire `Keep as filter` (`⇧W`) to promote them alongside map brushes.
- Upgrade `follow_grid_condition` in `window/column_profiles.rs` to keep a reusable `WarmPreview` connection per active source (invalidated on file mtime/len/document swap), debounce drag updates (~100 ms, immediate on click/mouse-up), supersede stale requests via monotonic revision counter, run one base filtered profile + lightweight single-column self-excluded queries for currently filtered columns, and expose `FilterProfileStatus::{Current, Loading, LimitFallback}` to `column_explorer.rs`.
- Tag columns with active `ExplorerFilterState` entries as `ColumnRoleWash::Filtered` in `data_grid.rs` (Task 5 integration).

- [ ] **Step 4: Run tests**

Run: `cargo nextest run -p brightfield-shell --test shell explorer_crossfilter:: grid_column_shading:: calm_screen1::` (~45s)
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/brightfield-shell/src/explorer_filter.rs crates/brightfield-shell/src/window/column_profiles.rs crates/brightfield-shell/src/column_explorer.rs crates/brightfield-shell/src/window/frame.rs crates/brightfield-shell/tests/explorer_crossfilter.rs
git commit -m "Add self-excluding Column Explorer cross-filters and WarmPreview live recomputation"
```

---

### Task 9: Inline Chart Shelf Encoding Popovers, Docs Fold, Baselines, and Full Gate

**Files:**
- Modify: `crates/brightfield-shell/src/shelf/card.rs`
- Modify: `crates/brightfield-shell/src/shelf/list_ui.rs`
- Modify: `crates/brightfield-shell/src/window/shelf_host.rs`
- Modify: `docs/chrome.md`, `docs/inspector.md`, `docs/grid-columns.md`, `docs/ribbon.md`
- Modify: `crates/brightfield-shell/tests/shelf_column_route.rs`, `crates/brightfield-shell/tests/snapshot.rs` (and light/dark Screen 1 baseline images)

**Interfaces:**
- Consumes: Tasks 3 to 8.
- Produces: Inline `meridian_egui` popover anchored beneath each chart shelf pill (`mark`, `x`, `y`, `colour`) with `>= 180.0 pt` scroll height budget, viewport edge clamping, keyboard search (`m`, `x`, `y`, `c`), and single-click apply (zero redirect to left rail).

- [ ] **Step 1: Write failing test for inline chart shelf encoding popover**

Update/add in `crates/brightfield-shell/tests/shelf_column_route.rs`:
1. `clicking_colour_pill_on_five_step_protocol_opens_anchored_popover_and_applies_column`: at 1440x900 on a 5-step Protocol with a point map, click `colour · add a column` (and test pressing `c`); assert an inline popover opens anchored beneath the pill with height `>= 180.0 pt`, clamped within the window above `STATUS_BAND`, never focuses the left rail, and clicking `altitude` applies `colour = altitude` in one click.

- [ ] **Step 2: Run test to verify failure**

Run: `cargo nextest run -p brightfield-shell --test shell shelf_column_route::clicking_colour_pill` (~20s)
Expected: FAIL.

- [ ] **Step 3: Replace `OUTLINE` shelf redirection with anchored inline popover**

In `shelf/list_ui.rs` and `window/shelf_host.rs`, draw the shelf's column/mark picker inside `meridian_egui::popover` anchored to the active pill's drawn rect, clamped to viewport bounds, with instant search input focus and `Esc` dismissal. Remove residual `OUTLINE` focus routing.

- [ ] **Step 4: Fold design rulings into architecture docs and delete spec/plan on merge prep**

Update `docs/chrome.md`, `docs/inspector.md`, `docs/grid-columns.md`, and `docs/ribbon.md` to document the calm two-surface Screen 1 defaults, `SpineWidth::Thin` pending draft marks, `[Columns | Inspector]` rail, auto-chart mini-map card, layered column shading, and inline shelf popovers (keeping all copy public-repo clean).

- [ ] **Step 5: Refresh local Apple Silicon visual baselines and run full verification gate**

Run:
1. `cargo xtask ci --step fmt && cargo xtask ci --step clippy` (~30s)
2. `cargo nextest run -p brightfield-shell --test shell` (~90s)
3. `cargo nextest run -p brightfield-shell --test gpu --test-threads 1` (~60s, local Apple Silicon)
4. `cargo xtask ci` (~3 to 5 min)
5. `cargo xtask ci --step comment-citations` (~5s, after final commit)
Expected: All suites PASS with 0 failures and clean baselines in both Light and Dark modes.

- [ ] **Step 6: Commit**

```bash
git add crates/brightfield-shell/ docs/
git commit -m "Anchor chart encoding pickers inline on shelf pills and update chrome docs"
```
