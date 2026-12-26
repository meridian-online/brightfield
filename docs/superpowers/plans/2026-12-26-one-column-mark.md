# Implementation Plan: One Column Mark

Spec: `docs/superpowers/specs/2026-12-26-one-column-mark-design.md`.

## Task 1: Shared `column_mark` component and UUID/enum glyph update

**Files:**
- Create `crates/brightfield-shell/src/column_mark.rs`
- Edit `crates/brightfield-shell/src/lib.rs` (export `pub mod column_mark;`)
- Edit `crates/brightfield-shell/src/type_glyph.rs` (add `"UUID" | "ENUM"` to `icons::LETTER_CASE` storage fallback + unit test)

**Changes:**
- Implement `kind_for`, `kind_for_facts`, `kind_for_profile`, `kind_for_column`, `kind_for_storage`, `kind_for_data_type` returning `Option<meridian_design::semantic::ColumnKind>`.
- Implement `ColumnInks::of(Option<ColumnKind>, Mode)` and `category_label_bar_fill(Option<ColumnKind>, Mode)` (plus `top_share_remainder_fill`).
- Implement `ColumnMark`, `ColumnMarkIndex`, `MarkShape` (`Inline`, `Chip`), `ColumnMarkDrawn`, and `ColumnMark::paint`.
- Add comprehensive unit tests in `column_mark.rs` covering every precedence tier, `geohash` exclusion, transportation allowlist, non-place geography codes, unusable labels, coordinate pairs, UUID/enum/boolean/nested/binary storage types, and >= 4.5:1 WCAG contrast for `category_label_bar_fill` in both Light and Dark modes.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib column_mark:: type_glyph::` -> all unit tests pass.

## Task 2: Grid integration (`grid_shading.rs`, `column_header.rs`, `data_grid.rs`)

**Depends on:** Task 1.

**Files:**
- Edit `crates/brightfield-shell/src/grid_shading.rs`
- Edit `crates/brightfield-shell/src/column_header.rs`
- Edit `crates/brightfield-shell/src/data_grid.rs`
- Edit `crates/brightfield-shell/tests/grid_column_shading.rs`

**Changes:**
- Delete `ColumnTypeFamily` from `grid_shading.rs`; switch `resolve_column_wash`, `resolve_column_wash_for_row`, `resolve_header_bar`, and `ColumnShadingDrawn` to `Option<ColumnKind>`.
- Add `CellInk::Place` in `data_grid.rs` and resolve it to `column_shading.place_ink` in `grid_shading::resolve_cell_ink`.
- In `data_grid.rs`, resolve each column's `Option<ColumnKind>` from `ColumnBandFacts` when available (falling back to storage), so place columns (such as `latitude`, `longitude`, `city`) and labelled datetime columns take their kind's cell ink, vertical wash, and top accent rule.
- In `column_header.rs`, set `HEADER_BAR_HEIGHT = 3.0`, draw header glyph + name through `ColumnMark::paint(..., MarkShape::Inline)`, colour header bars, rugs, temporal bars, and category bars from `Option<ColumnKind>`, and record `pub mark: ColumnMarkDrawn` on `ColumnBandDrawn`.
- Update `tests/grid_column_shading.rs` and unit tests in `grid_shading.rs` / `column_header.rs` to assert `ColumnKind` including `Place` columns and coordinate pairs.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib grid_shading:: column_header:: data_grid:: && cargo nextest run -p brightfield-shell --test shell grid_column_shading:: column_header_band:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 column_header_type::` -> all tests pass.

## Task 3: Column Explorer integration (`column_explorer.rs`, `row.rs`, `card.rs`)

**Depends on:** Task 1.

**Files:**
- Edit `crates/brightfield-shell/src/column_explorer.rs`
- Edit `crates/brightfield-shell/src/column_explorer/row.rs`
- Edit `crates/brightfield-shell/src/column_explorer/card.rs`
- Edit `crates/brightfield-shell/tests/column_explorer.rs` (if any assertions check old colours/fields)

**Changes:**
- Delete `Family` from `column_explorer/row.rs`; add `pub mark: ColumnMark` to `ExplorerColumn` (resolving `dashboard::coordinate_pair` when `ColumnBandFacts` has no entry for a column).
- Paint closed row glyph + name via `ColumnMark::paint(..., MarkShape::Inline)` and record `pub mark: ColumnMarkDrawn` on `RowDrawn`.
- Paint open card header title via `ColumnMark::paint(..., MarkShape::Inline)`, tint card header strip with `inks.wash`, and record `pub mark: ColumnMarkDrawn` on `CardHeaderDrawn`.
- Colour closed row histograms/bars and open card histograms, rugs, quartile ladders, and category bars from `column.mark.kind` (using `category_label_bar_fill` where text sits over category bars, and keeping sentinel / Other treatments intact).
- Paint known filtered columns in the Column Explorer filter bar via `ColumnMark::paint(..., MarkShape::Chip)` and record `pub column_marks: Vec<ColumnMarkDrawn>` on `FilterBarDrawn`.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib column_explorer:: && cargo nextest run -p brightfield-shell --test shell column_explorer::` -> all tests pass.

## Task 4: Shelf integration and retiring channel hues

**Depends on:** Task 1.

**Files:**
- Edit `crates/brightfield-workbench/src/channel.rs`
- Edit `crates/brightfield-shell/src/shelf.rs`
- Edit `crates/brightfield-shell/src/shelf/list.rs`
- Edit `crates/brightfield-shell/src/shelf/list_ui.rs`
- Edit `crates/brightfield-shell/src/window/shelf_host.rs`
- Edit `crates/brightfield-shell/src/protocol/queries.rs`
- Edit `crates/brightfield-shell/src/chart_item.rs`
- Edit affected shelf tests (`shelf_band.rs`, `outline_list.rs`, `shelf_settings.rs`, `shelf_settings_set.rs`, `shelf_settings_colour.rs`, `shelf_fallback.rs`, `shelf_settings_axis_click.rs`, `legend_ring_baseline.rs`, and `ListColumn` struct literals where needed)

**Changes:**
- Remove `ShelfChannel::palette_slot`, `channel::hue`, and `channel::tint` from `brightfield-workbench/src/channel.rs`.
- Replace channel hues in `shelf.rs`, `shelf/list_ui.rs`, and `chart_item.rs` with neutral chrome (`surfaces.header`, `rows.hover_background`) and design focus/selection tokens (`tabs.active_bar`, `rows.cursor_bar`, `borders.focus`, `rows.selected_background`).
- Add `set_column_marks(&mut self, marks: ColumnMarkIndex)` on `ShelfBand`, populate it in `carve_shelf_band`, draw bound/previewed column cells via `ColumnMark::paint(..., MarkShape::Chip)` (with summary tail beside the chip), and record `pub column_marks: Vec<Option<ColumnMarkDrawn>>` on `BandDrawn`.
- Add `pub mark: Option<ColumnMark>` to `ListColumn` (populated from profiles + facts + catalogue in `shelf_host.rs` and `protocol/queries.rs`, falling back to `ColumnMark::from_storage` when `None`), paint column picker rows via `ColumnMark::paint(..., MarkShape::Inline)`, paint numeric rugs in `inks.bar`, and record `pub mark: Option<ColumnMarkDrawn>` on `ListRowDrawn`.

**Verification:**
- `cargo nextest run -p brightfield-workbench && cargo nextest run -p brightfield-shell --test shell shelf_ legend_ring_baseline:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 shelf_band:: shelf_band_window:: shelf_edit:: shelf_fallback:: outline_list::` -> all tests pass.

## Task 5: SQL and filter line integration (`step_editor.rs`, `typed_card.rs`, `grid_foot.rs`)

**Depends on:** Tasks 1 and 2.

**Files:**
- Edit `crates/brightfield-shell/src/step_editor.rs`
- Edit `crates/brightfield-shell/src/typed_card.rs`
- Edit `crates/brightfield-shell/src/window/step_pane.rs`
- Edit `crates/brightfield-shell/src/window/overlay.rs`
- Edit `crates/brightfield-shell/src/window/typed.rs`
- Edit `crates/brightfield-shell/src/grid_foot.rs`
- Edit `crates/brightfield-shell/src/data_grid.rs` (pass `FootBandInput` with `ColumnMarkIndex` into `foot_band`)

**Changes:**
- Update `sql_layout_job` to accept `column_marks: &ColumnMarkIndex`: highlight matching column identifier tokens (excluding table-name positions after `FROM`/`JOIN`/`INTO`/`TABLE`/`AS`) in `inks.text` with an underline stroke in `inks.bar`.
- Add `pub column_marks: Option<&'a ColumnMarkIndex>` to `StepEditorInput` (populated in `step_pane.rs` from available table facts/profiles/schema) and `pub column_marks: Vec<ColumnMarkDrawn>` to `StepEditorOutcome`.
- In `step_editor.rs`, draw `CompletionKind::Column` rows via `ColumnMark::paint(..., MarkShape::Inline)` and render distinct referenced columns in a compact chip strip (`ColumnMark::paint(..., MarkShape::Chip)`) above the editor status line (only when referenced known columns exist).
- Wire `ColumnMarkIndex` into `StatementCard` (`typed_card.rs`, `window/overlay.rs`, `window/typed.rs`) for the statement form (`sql_layout_job`, column completions, and referenced-column chip strip).
- Group `grid_foot::foot_band`'s read-only inputs (`counts`, `fixed`, `mode`, `column_marks: &ColumnMarkIndex`) into a `FootBandInput<'a>` parameter struct (keeping `ui`, `rect`, `doc`, and `state` as separate parameters within clippy's 7-argument limit):
  - At rest (`!editing`), when `where` or `order by` references known columns, lex with `lex_sql` and render column tokens via `ColumnMark::paint(..., MarkShape::Chip)` inline with operators and literals (preserving click-to-edit on the full slot).
  - While editing (`editing == true`), highlight column names in the `TextEdit` via `sql_layout_job`.
  - Record `pub where_marks: Vec<ColumnMarkDrawn>` and `pub order_marks: Vec<ColumnMarkDrawn>` on `FootDrawn`.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib step_editor:: typed_card:: grid_foot:: && cargo nextest run -p brightfield-shell --test shell grid_foot:: table_footer_controls:: typed_sql_ step_pane:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 step_pane_baseline::` -> all tests pass.

## Task 6: Five-place consistency test, GPU baselines, documentation fold, and gate

**Depends on:** Tasks 2, 3, 4, and 5.

**Files:**
- Create `crates/brightfield-shell/tests/column_mark_consistency.rs` and declare it in `crates/brightfield-shell/tests/shell.rs`
- Update GPU baselines if affected (`UPDATE_SNAPSHOTS=1` on Apple M5 Max)
- Edit `docs/grid-columns.md`, `docs/column-explorer.md`, `docs/charts-and-dashboards.md`, `docs/shell-tests.md`, `docs/source-layout.md`
- Create `changelog.d/one-column-mark.md`
- Delete `docs/superpowers/specs/2026-12-26-one-column-mark-design.md` and `docs/superpowers/plans/2026-12-26-one-column-mark.md` once folded

**Changes:**
- Write `column_mark_consistency.rs` drawing one table containing:
  1. a place column (`city`, `geography.location.city`),
  2. a date column (`recorded_on`, `datetime.date.iso`),
  3. a number column (`magnitude`, `DOUBLE`),
  4. a words column (`status_note`, `VARCHAR`),
  5. a column whose label is unusable (`bad_city`, `SemanticType::Unusable` with `geography.location.city` over `VARCHAR`), and
  6. an unlabelled latitude and longitude pair (`latitude`, `longitude`, `DOUBLE`, `SemanticType::Unlabelled`),
  across all five places (grid header, Column Explorer row & card, shelf band cell & picker, SQL editor, and filter line) in both Light and Dark modes, asserting identical `kind`, `glyph`, `glyph_colour`, and `text_colour`, plus asserting Protocol stages carry zero hues.
- Run the full `shell` and `gpu` suites (`cargo nextest run -p brightfield-shell --test gpu --test-threads 1` and `--test shell`), regenerate and inspect any changed pixel baselines on M5 Max.
- Fold the design rulings into `docs/grid-columns.md` and sibling docs, delete the temporary spec and plan files, and run `cargo xtask ci` (fmt, clippy, comment-citations, changelog-entries, all checks).

**Verification:**
- `cargo nextest run -p brightfield-shell --test shell column_mark_consistency:: && cargo nextest run -p brightfield-shell --test gpu --test-threads 1 && cargo xtask ci` -> all green.
