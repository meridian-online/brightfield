# One Column Mark: Same Glyph, Name, Colour and Shape Everywhere

## Goal

Every place Brightfield names a column - the grid, the Column Explorer, the chart shelf, SQL surfaces, and the filter line - draws that column through one shared component (`column_mark`) with one kind classification, one colour pair, one FineType glyph, and one shape vocabulary.

Two separate kind lists (`ColumnTypeFamily` in `grid_shading.rs` and `Family` in `column_explorer/row.rs`) retire in favour of `meridian_design::semantic::ColumnKind` (`Option<ColumnKind>`, where `None` is neutral). Shelf channel names lose their hues (retiring `channel::hue` and `channel::tint`), and Protocol stages stay on neutral `stages.custom` with no stage hues.

## Non-goals

- Redesigning the whole layout of the File Just Opened, Chart, or Step screens (those are separate screen-level pieces of work).
- Changing FineType inference, schema validation thresholds, or `dashboard::coordinate_pair` detection rules.
- Altering status colours (good, warning, serious, critical), chart mark palettes (Harbour, Viridis), or the grid's active state washes (`source_wash`, `source_bar`, `preview_wash`, `preview_bar`, `sentinel_fill`, `sentinel_ink`, `invalid_wash`).

## Kind resolution rules

One function, `column_mark::kind_for(label: Option<&str>, storage: Option<&str>, coordinate: bool) -> Option<ColumnKind>`, resolves a column's colour kind in strict precedence order:

1. **Usable FineType label** (`Some(label)` - `SemanticType::Unusable`, `Unlabelled`, `NotAsked`, and `Unanswered` pass `None`):
   - `datetime.*` -> `Some(ColumnKind::DateTime)`
   - `geography.coordinate.geohash` -> ignored (falls through to steps 2 and 3)
   - `geography.address.*`, `geography.coordinate.*`, `geography.format.*`, `geography.index.*`, `geography.location.*`, and `geography.transportation.{iata_code,icao_code,unlocode}` -> `Some(ColumnKind::Place)`
   - Any other label (including `geography.contact.calling_code`, `geography.transportation.hs_code`, `geography.transportation.iso6346`, `finance.*`, `identity.*`, `representation.*`, `technology.*`, `container.*`) -> falls through to steps 2 and 3.
2. **Coordinate pair**: `coordinate == true` (from `ColumnFacts::coordinate` or `dashboard::coordinate_pair` over the table's profiles) -> `Some(ColumnKind::Place)`, whether or not the column has a usable label.
3. **Storage type**:
   - Numeric DuckDB types (`TINYINT`, `SMALLINT`, `INTEGER`, `INT`, `INT1`..`INT128`, `BIGINT`, `HUGEINT`, `UTINYINT`..`UINT128`, `SIGNED`, `SHORT`, `LONG`, `FLOAT`, `FLOAT4`, `FLOAT8`, `REAL`, `DOUBLE`, `DOUBLE PRECISION`, `DECIMAL`, `NUMERIC`, `DEC`) -> `Some(ColumnKind::Number)`
   - Temporal DuckDB types (`DATE`, `TIME`, `TIME WITH TIME ZONE`, `TIMETZ`, `TIMESTAMP`, `TIMESTAMP WITH TIME ZONE`, `TIMESTAMPTZ`, `TIMESTAMP_S`, `TIMESTAMP_MS`, `TIMESTAMP_NS`, `INTERVAL`) -> `Some(ColumnKind::DateTime)`
   - Words DuckDB types (`VARCHAR`, `TEXT`, `STRING`, `CHAR`, `BPCHAR`, `NVARCHAR`, `NCHAR`, `UUID`, `ENUM`, `BOOLEAN`, `BOOL`) -> `Some(ColumnKind::Words)`
   - Nested, array (trailing `]`), binary (`BLOB`, `BYTEA`, `BIT`, `BITSTRING`), `STRUCT`, `MAP`, `LIST`, `UNION`, `ARRAY`, unknown, or `None` -> `None` (neutral).

## Glyph rule

`type_glyph::glyph_for` and `type_glyph::glyph_for_resolved` remain the single glyph resolver (paired coordinate -> `current-location`, then catalogue icon override, then FineType family icon, then storage fallback). One storage-fallback change from the approved look design: unlabelled `UUID` and `ENUM` columns resolve to `icons::LETTER_CASE` (`letter-case`) instead of `question-mark`, matching their colour as `ColumnKind::Words`.

## The shared component (`crates/brightfield-shell/src/column_mark.rs`)

- **`ColumnInks`**: resolves `Option<ColumnKind>` in `Mode` from `semantic(mode.is_dark()).column_shading`:
  - `Some(kind)`: `ColumnShading::kind(kind)` supplies `text` (name and cell ink), `bar` (glyph, distribution bars, and header top rule), and `wash: Some(wash)`.
  - `None`: `text = sem.text.primary`, `bar = sem.text.secondary`, `wash = None`.
  - Label-safe category bar fill (`category_label_bar_fill(kind, mode)`): for `ColumnKind::Words`, uses `column_shading.categorical_bar_fill`; for `Place`, `Number`, or `DateTime` categorical cards that draw text over bars, flattens `inks.bar` over `surfaces.raised` at a quiet alpha (14% light, 18% dark) verified >= 4.5:1 against both `text.primary` and `text.secondary` in a unit test.
- **`ColumnMark`**: `{ column: String, label: String, kind: Option<ColumnKind>, glyph: Glyph }` with constructors from `ColumnFacts`, `(&ColumnProfile, Option<&ColumnFacts>, Option<&SchemaCatalogue>, bool)`, and `(name, storage)` fallback.
- **`ColumnMarkIndex`**: `BTreeMap<String, ColumnMark>` keyed by lowercase column name for deterministic lookup across shelf cells, SQL statements, and filter lines.
- **`MarkShape`**:
  - `MarkShape::Inline`: glyph (`inks.bar`) + gap + name (`inks.text`), elided via `text_ink::fit` to fit the available slot, no surrounding fill.
  - `MarkShape::Chip`: `radius::CHIP` pill filled with `inks.wash` (or `sem.surfaces.sunken` when neutral `None`), compact horizontal padding (`SPACE_2`), carrying the same glyph (`inks.bar`) + gap + name (`inks.text`).
- **`ColumnMark::paint(...) -> ColumnMarkDrawn`**: single painter used by all five surfaces, returning `{ column, kind, glyph, glyph_colour, text_colour, fill_colour, rect, glyph_rect, name_rect }`.

## Five integration sites

1. **Grid** (`grid_shading.rs`, `column_header.rs`, `data_grid.rs`):
   - Retires `ColumnTypeFamily`; all shading helpers take `Option<ColumnKind>`.
   - Adds `CellInk::Place` -> `column_shading.place_ink`.
   - Column header band paints the leading glyph + name through `ColumnMark::paint(..., MarkShape::Inline)`, draws a 3 pt top accent rule in `inks.bar` (unless overridden by an active `ColumnRoleWash`), washes the header and data column in `inks.wash`, colours data cell text by `Option<ColumnKind>` (preserving muted italic `NULL`, amber `Sentinel` pills, and red `invalid_wash`), and colours header distribution bars and rugs in `inks.bar`.
   - Records `mark: ColumnMarkDrawn` on `ColumnBandDrawn` and `kind: Option<ColumnKind>` on `ColumnShadingDrawn`.
2. **Column Explorer** (`column_explorer.rs`, `row.rs`, `card.rs`):
   - Retires `Family`; `ExplorerColumn` carries `mark: ColumnMark` (computing `dashboard::coordinate_pair` when `ColumnBandFacts` is empty).
   - Closed rows paint glyph + name through `ColumnMark::paint(..., MarkShape::Inline)` and record `mark: ColumnMarkDrawn` on `RowDrawn`.
   - Open card headers tint with `inks.wash`, paint their title row through `ColumnMark::paint(..., MarkShape::Inline)`, and record `mark: ColumnMarkDrawn` on `CardHeaderDrawn`.
   - Row and card histograms, rugs, quartile ladders, and category bars colour from `column.mark.kind`.
   - The explorer's filter bar (`Filtered by ...`) paints known filtered columns via `ColumnMark::paint(..., MarkShape::Chip)` and records `column_marks: Vec<ColumnMarkDrawn>` on `FilterBarDrawn`.
3. **Shelf** (`brightfield-workbench/src/channel.rs`, `shelf.rs`, `shelf/list.rs`, `shelf/list_ui.rs`, `window/shelf_host.rs`, `chart_item.rs`):
   - Retires `ShelfChannel::palette_slot`, `channel::hue`, and `channel::tint`.
   - Channel cells sit on neutral chrome (`surfaces.header` / `rows.hover_background`), open cell bottom bars and list tab underlines use `tabs.active_bar`, list cursor bars use `rows.cursor_bar`, scheme selection and legend rings use `borders.focus`, and chart axis hover tint / open bars use `rows.selected_background` / `borders.focus`.
   - Shelf cells holding a column (plain binding, summary binding, or previewed column) paint the column through `ColumnMark::paint(..., MarkShape::Chip)` (with any `, <summary>` tail beside it) and record `column_marks: Vec<Option<ColumnMarkDrawn>>` on `BandDrawn`.
   - Shelf column picker rows paint each column through `ColumnMark::paint(..., MarkShape::Inline)`, paint numeric rugs in `inks.bar`, and record `mark: Option<ColumnMarkDrawn>` on `ListRowDrawn`.
4. **SQL** (`step_editor.rs`, `typed_card.rs`, `window/step_pane.rs`, `window/overlay.rs`, `window/typed.rs`):
   - `sql_layout_job` accepts `&ColumnMarkIndex`: SQL identifiers matching a known column (and not immediately following table-position keywords `FROM`, `JOIN`, `INTO`, `TABLE`, `AS`) render in `inks.text` with a bottom underline stroke in `inks.bar`.
   - `paint_completion_row` draws `CompletionKind::Column` items via `ColumnMark::paint(..., MarkShape::Inline)` when found in `column_marks`.
   - `draw_step_sql_editor` and `StatementCard` draw a compact single-line strip of distinct referenced columns via `ColumnMark::paint(..., MarkShape::Chip)` when the SQL references known columns, recording `column_marks: Vec<ColumnMarkDrawn>` on `StepEditorOutcome` and `StatementCard`.
5. **Filter line** (`grid_foot.rs`, `data_grid.rs`):
   - `foot_band` groups its read-only inputs (`counts`, `fixed`, `mode`, and `column_marks: &ColumnMarkIndex`) into a small `FootBandInput<'a>` parameter struct (keeping `ui`, `rect`, `doc`, and `state` as separate parameters so `foot_band` stays within clippy's 7-argument limit without suppressing `clippy::too_many_arguments`).
   - At rest (`!editing`), non-empty `where` and `order by` clauses that reference known columns are lexed with `lex_sql` and painted inline with `ColumnMark::paint(..., MarkShape::Chip)` for column identifiers and `cell_font()` text for operators and literals; clicking anywhere in the slot opens the `TextEdit` as before.
   - While editing (`editing == true`), the `TextEdit` highlights column identifiers through `sql_layout_job` with `column_marks`.
   - `FootDrawn` records `where_marks: Vec<ColumnMarkDrawn>` and `order_marks: Vec<ColumnMarkDrawn>`.

## Protocol stages

Audit and confirm zero remaining calls to chromatic `StagePalette` slots (`acquire`, `shape`, `join`, `model`, `publish`, `for_stage`) across all Brightfield crates; every Protocol stage continues to draw in neutral `stages.custom`.

## Calls made on Hugh's behalf

Each of these is reversible and leaves the approved look unchanged:

- **Module location**: placing the shared component in `crates/brightfield-shell/src/column_mark.rs` because it combines `meridian_design::semantic::ColumnKind`, `brightfield_engine::ColumnProfile`, `ColumnFacts`, `dashboard::coordinate_pair`, and `type_glyph::Glyph`.
- **Two shapes (`Inline` and `Chip`)**: grid headers, Column Explorer rows/card headers, shelf picker rows, and SQL completion rows use `MarkShape::Inline` (glyph + name, no background box); shelf band cells, the SQL referenced-columns strip, the resting filter line, and the Column Explorer filter bar use `MarkShape::Chip` (`radius::CHIP` pill in the kind's wash) so column marks read cleanly inside prose, expressions, and cells.
- **SQL glyph placement**: because `egui::TextEdit` lays out font glyphs only and FineType icons are vector Tabler paths painted on `egui::Painter`, SQL surfaces colour and underline column identifiers inside the `TextEdit` using `ColumnMark`'s exact inks while painting the full `ColumnMark` component (with its Tabler glyph) in column completion rows and a compact referenced-columns chip strip in the editor/card footer.
- **Resting filter line painting**: when a `where` or `order by` field is not actively being edited and references known columns, `grid_foot::foot_band` paints inline `ColumnMark` chips beside SQL tokens rather than an unstyled `TextEdit`, switching to a syntax-highlighted `TextEdit` on click or key focus (`w` / `o`).
- **3 pt grid header accent bar**: raising `HEADER_BAR_HEIGHT` from `spacing::SPACE_1` (2 pt) to `3.0` pt inside the existing 4 pt `INSET_Y` matches the design guideline (`guidelines/colour.md`) without changing header band height.
- **Label-safe categorical card bars for non-Words kinds**: categorical cards for `Place` columns (such as `city` or `country`) flatten `place_bar_fill` at 14% (light) / 18% (dark) over `surfaces.raised` so overlaid primary and secondary value labels clear 4.5:1 WCAG AA contrast while keeping the rose hue family.
- **Neutral active chrome replacing shelf channel hues**: open shelf cell underlines, list tab underlines, list cursor bars, chart axis open/hover bars, and the colour legend ring adopt the design system's focus/selection tokens (`tabs.active_bar`, `rows.cursor_bar`, `borders.focus`, `rows.selected_background`).

## Verification

- One integration test (`crates/brightfield-shell/tests/column_mark_consistency.rs`) draws the same columns across all five places - grid, Column Explorer, shelf, SQL, and filter line - and asserts identical `kind`, `glyph`, `glyph_colour`, and `text_colour` for:
  1. a place column (`geography.location.city`),
  2. a date column (`datetime.date.iso`),
  3. a number column (`BIGINT`),
  4. a words column (`VARCHAR`),
  5. a column whose label is unusable (`SemanticType::Unusable` with a `geography.location.city` label over `VARCHAR` storage -> falls back to `Words` and `letter-case`), and
  6. an unlabelled latitude and longitude pair (`DOUBLE` columns named `latitude` and `longitude` with `SemanticType::Unlabelled` -> `Place` and `current-location`),
  in both Light and Dark modes.
- Full `brightfield-workbench` and `brightfield-shell` (`shell` and `gpu` suites) pass, updated GPU baselines are verified on Apple M5 Max, `docs/grid-columns.md` and sibling docs are updated, and `cargo xtask ci` passes cleanly.
