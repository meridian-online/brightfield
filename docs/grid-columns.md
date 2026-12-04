# The grid's column views

Every table Brightfield shows in the grid - the opening table on the first screen, the same table in the spine's grid view, and any table a later Protocol step makes - opens through the same view, with the same switches, receipts, sort order, scale rule, FineType glyphs and brush behaviour. Nothing here writes a chart, spec or layout into the Protocol folder: generated column dashboards stay in memory, and layout, sort and scale choices live per document in the workspace's `Recent` record.

## Layouts and header switches

The grid pane's header carries a three-word layout switch: `rows · list · charts`.

- **`rows`** draws the table's rows under the column header band (compact in the split dashboard, full in the spine's grid view). A fresh document opens on `rows`. When the grid pane is at least 900 points wide (`SIDE_LIST_FROM = 900.0`), a 340-point column list (`SIDE_LIST_WIDTH = 340.0`) appears automatically along the pane's trailing edge beside the rows, separated by a 1-point hairline. Below 900 points, the rows take the full pane width.
- **`list`** draws one 30-point line per column (`LINE_HEIGHT = 30.0`): its 1-based source sequence index, FineType glyph, name, a bare brushable sparkline (the column's tile drawn with no axes or labels), valid share, median (most frequent value for text), and range (distinct count for text). Clicking a line outside a sparkline brush drag opens that column's full chart row directly beneath it; a second click closes it, and several lines may stay open at once. Open lines are ephemeral per pane and are not saved. In the 340-point side list, opening a line stacks the receipt above the histogram.

## Example values in the list

The column list's heading strip carries an `example` switch at its trailing end, after the five sort fields, when the strip is at least 260 points wide (`EXAMPLE_SWITCH_FROM`), which includes the 340-point side list. A list narrower than that keeps its sparklines whatever the switch says, so no list shows examples without the switch that turns them off. Switched on, every closed line draws one value from its column in place of its sparkline, as text cut short with an ellipsis, with the whole value on hover. The switch is filled while it is on.

- **Where the value comes from**: the profile pass, which already reads every column once, asks each column for `any_value`, the first non-null value its scan reaches, cast to text (`ColumnProfile::example`). On a table read in one thread that is the first row's value. It holds one value of state per column whatever the table's size, so the list needs no read of its own. Nested and binary columns give none (a BLOB that is not UTF-8 would fail the pass's text cast), and neither does a column with no non-null row; their lines leave the place empty.
- **What gives way**: while examples show, a closed line's sparkline is neither drawn nor composed (`build_list_placements` places no tile in it), so the line cannot be brushed, and a click anywhere on it opens its chart row, whose histogram is drawn and brushable as before. A column the generator gave no tile shows its value too, in place of the box that names the reason.
- **Scope**: one choice for the window, shared by the `list` layout, the side list beside `rows`, every node's grid and an unrun step's preview list, held for the session (egui's memory, `column_list::showing_examples`) and never saved, as a list's open lines are not.
- **`charts`** draws one fixed-height chart row per column: the compact numbers receipt beside the column's histogram (or stacked above it when narrow), with a value strip (`STRIP_HEIGHT = 9.0`, shaded by bucket count from `ColumnMoments::rug`) and a quartile ladder (`LADDER_HEIGHT = 11.0`, showing a p5 to p95 line, a p25 to p75 bar, and a median notch) beneath the histogram, both aligned through the tile's resolved x scale. Chart rows draw no x-axis title, since the receipt names the column.

When the layout is `list` or `charts`, the pane header adds a second switch to the left of the layout switch: `auto · linear · log · symlog`. Per-histogram scale switches are suppressed on grid column tiles so one pane-wide control governs the view; standalone charts and hero histograms keep their own scale switches. Both the split dashboard's grid pane and the spine's grid view (`NodeView::Grid`) draw the same header switches (the retired ledger Rows spot switch is not present).

The switches keep their room at the header's trailing end (`grid_trailing_reserve`), and what leads the header gives way to them: the crumbs, or the plain title when there are none (`Grid · <step>` while the grid previews a typed statement), are cut short with an ellipsis before that room, keeping at least a readable stub. Before the title took the same limit as the crumbs it was drawn at its full width, and in a narrow split grid pane (a 1000-point window or less) the layout switch was drawn over the title's end or, with no room left, not drawn at all. `a_long_plain_title_is_cut_short_of_the_trailing_reserve` (workbench) and `the_typed_grid_title_is_cut_short_of_the_layout_switch_in_a_narrow_window` (shell) hold it.

## The header band's range row

Under each column's picture in the `rows` header band, the range row prints the column's minimum at its leading end and its maximum at its trailing end (`column_header::range_bounds`), at both the compact and the full density.

- **The two bounds stand 8 points apart at the least** (`RANGE_ROW_GAP`, a little over one character of the row's face), wider than the 2 points the band's other two-ended rows keep. At 2 points a longitude's `-124.35` and `-114.31` read as one string, and wider numbers or dates ran together the same way.
- **A column claims the width to print both bounds whole at that gap** (`band_content_width`), up to 192 points of content (`RANGE_CLAIM_MAX`, two fifteen-character bounds). Past that, as with a nineteen-digit identifier, the upper bound stays whole and the lower one is cut short with an ellipsis, still 8 points from it, rather than the column growing wider than the rest of its header needs.
- **Numbers** print by `format_bound`: a fractional column's bounds at two places, thousands-separated from a thousand, and an exponent past a billion; an integer column's as the engine's text.
- **Dates and timestamps** print at the resolution their span fits, the rule the receipt's `min` and `max` follow (`receipt::fitted_temporal_bounds`): dates for a span over 48 hours, date and minutes for one over 2 hours, and the whole value otherwise. A year of earthquake times reads `2024-01-01` and `2024-12-30`, where two full 26-character stamps overprinted. The inspector's rail keeps each bound's whole text.

Legacy layout files storing `grid_layout: columns` open on `charts`, which matches what the older layout drew. Unknown future words in saved `grid_layout`, `grid_sort.field`, or `grid_scale` fields fall back to their defaults (`rows`, `index`, `auto`) so layout files written by newer builds load without error.

## Scale resolution

`grid_scale::resolve` turns the pane's chosen `GridScale` and a column's whole-table `ColumnMoments` into a resolved `ScaleType` and optional row note:

- **`auto`**: selects `log` with the row note `"log x"` when `skew > 3.0` and `min > 0.0`; otherwise selects `linear` with no note.
- **`log`**: selects `log` when `min > 0.0`; otherwise falls back to `linear` with the row note `"linear: has zeros or negatives"`.
- **`symlog`** and **`linear`**: apply as chosen with no note.
- **No moments**: selects `linear` with no note.

Resolved x scales and suppressed x-axis titles are applied ephemerally to the in-memory `LiveDashboard` (`apply_grid_scales`) and stripped before any save, edit or undo (`spec_without_grid_scales`). They never dirty the document or touch files on disk.

## Compact receipt

`receipt::draw_receipt` (and `draw_receipt_titled` for columns carrying a representation unit suffix such as `price · $`) sets each column's whole-table statistics in two columns with labels left of right-aligned values, in Inter with tabular figures (`tnum`, `zero`):

- **Numeric columns**: type once, then `min`, `max`, `p5`, `p95`, `p25`, `p75`, `median`, `mean`, `sd`, `distinct`, and one `valid` share (see [The valid share](#the-valid-share)).
- **Temporal columns**: type once, then `min`, `max`, `p5`, `p95`, `p25`, `p75`, `median`, `distinct`, and `valid`. Temporal ranges format at a resolution that fits the span: spans over 48 hours print dates, spans over 2 hours print date and minutes, and shorter spans print full timestamps, fitted so the two ends never run together.
- **Text and categorical columns**: type once, then `distinct`, `top` (approximate most frequent value from `approx_top_k(col, 10)[1]`, where DuckDB tracks about 30 candidates, with no count), and `valid`.

Columns the chart generator omits (all-null, one-value, identifier, an integer column that numbers the rows, or free text too wide to rank) still get a line in `list` and a row in `charts`, with an empty chart place and the generator's omission reason on hover.

## The valid share

Every place the grid states how complete a column is - the column header band's count at the trailing end of its validity band, the receipt's `valid` line, the `list` line's share and the `valid` sort - states one figure: the share of the column's rows that hold a value valid for its FineType type, as a percentage (`receipt::valid_share_text`, `receipt::share_text`). It replaces the band's old `N missing` count and the full band's `nulls N` statistic, which stated the same rows twice.

- **A null counts against it.** The share is over every row, so a null is a row without a valid value, as a value that fails its type is.
- **A failed value counts against it.** FineType checks up to 500 of a labelled column's non-null values against its type's constraint (`FinetypeBundle::CHECK_ROWS`). `receipt::invalid_values` carries that sample's failure rate over to all the column's non-null values, and counts at least one when any checked value failed, so a column with a failure never reads `100%`. A column whose values contradict its type (`SemanticType::Unusable`) is held to the same rate.
- **A column nothing checked shows the share of rows that carry a value.** No FineType type, a type whose catalogue entry constrains nothing, a label the profile was given, and a label the catalogue does not know all leave the values unchecked, and nothing says one of them is wrong.
- **The band draws the failed values.** The validity band's invalid segment, in the status critical ink, takes the failed values' width between the valid and missing segments.
- **Format.** A whole percentage when it is whole, else one decimal place, never `0%` or `100%` unless exact, and a dash for a table with no rows.

The inspector's distribution bar still names its missing rows: it draws each value's own rows, and its last bar is the nulls.

## Sorting

Both `list` and `charts` (and the wide side list) sit under a shared sortable heading strip (`column_rows::draw_heading_strip`) with five fields: `index`, `name`, `valid`, `median`, and `range`. Clicking a field sorts ascending; clicking the active field again flips direction; clicking `index` ascending restores source order. One `GridSort` is shared across `list`, `charts`, and the side list and saved per document.

`column_order::ordered` sorts by the valid share (see [The valid share](#the-valid-share)) for `valid`, case-insensitively for `name`, and by kind then value for `median` and `range`: numbers first, then dates and timestamps (compared as ISO text), then times of day as their own kind, then text (sorted by `top` value). Columns with no value for the chosen field stay last in both ascending and descending directions, and ties always preserve source order.

## FineType glyphs

Every place the grid names a column - the compact and full column header bands over `rows`, the compact receipt, chart rows, list lines, and the side list - draws a Tabler icon from `meridian-egui` through `type_glyph::glyph_for`, in this precedence order:

1. **Paired or marked coordinate** (`ColumnFacts::coordinate`): always `current-location`, whatever the label.
2. **Catalogue icon override** (`SemanticType::Labelled`): when `SchemaCatalogue::icon(label)` names an icon present in `meridian_egui::icons::Icon::by_name`, that icon wins.
3. **FineType family table** (`SemanticType::Labelled`): the label's first two dot-separated segments (`domain.family`, covering all 45 families in the vendored taxonomy).
4. **Storage fallback** (`Unlabelled`, `NotAsked`, `Unanswered`, or `Unusable`, since the generator distrusts unusable labels): numeric -> `hash`, temporal -> `clock`, text -> `letter-case`, boolean -> `toggle-left`, array/list (checked on the raw storage string's trailing `]` before stripping type parameters) and all other types -> `question-mark`.

## Any table and wide tables

- **Ran step tables (`table_session.rs`)**: `TableSessions` keeps an LRU cache of up to 8 in-memory `LiveDashboard` entries keyed by `ProfileKey`. When opening a ran step's grid, `node_rows::rows_from_run` snapshots the step's table from the Protocol's last run database into a process-scoped temporary directory outside the Protocol folder, profiles it with the opening file's FineType `type_source`, and loads an in-memory `Dashboard::of` session. If the step's run predates an upstream edit, the pane header displays the spine's stale state words beside the table name while still allowing brushing over that run's table.
- **Unrun steps**: a step whose table is `NodeRows::NotReached` keeps its 128-row `GridPreview` in `rows`, and draws `list`, `charts`, and the wide side list from `preview_profile_stoppable` via `ColumnProfiles` with static preview bars, `brush_enabled: false`, and the notice `"Run the step to brush its columns"`. Dragging across a preview sparkline never creates a selection or mutates the background table.
- **One tile per column, viewport-scoped for wide tables**: each column has one tile in `LiveDashboard`, drawn bare in `list` (`PlotAppearance::Sparkline`) and full in `charts` or an opened list line (`PlotAppearance::Full`), so a column's bins, scale and crossfilter selection can never diverge between them. On wide tables (over 24 columns), `PlotPlacement::{Hero, Tile, Skip}`, `Coordinator::apply_state_for`, and `LiveDashboard::mark_cache` compose and query only the plots on screen per brush, and `Profiler::profile_described` profiles wide tables in 64-column chunks.

## The column band over typed SQL

While a statement is on the statement form, the grid's column band (the statistics row: each column's valid and missing counts, range, histogram and summaries) describes the statement's own rows, never the loaded table's.

- **What is profiled**: every row the statement returns, not only the 128-row first page the grid shows. A filter arc reads as a filter of the loaded table is a statement too, so its band counts the rows the condition keeps; any other statement (an aggregate, a join, a projection) gets the same band over its own result's columns, where the grid drew only the plain header before.
- **When**: the typed read's worker reads and sends the page first, then profiles the statement's table with `preview_profile_stoppable` on a connection of its own, under the preview's file limit, memory limit and deadline, and sends the profile after it (`TypedReads` in `typed_sql.rs`). The page never waits for the profile, and the worker lets go of the preview gate between the two, so another preview read waiting for it (a step's grid, the inspector's columns) may go in between; the gate is a plain lock, so that is not promised. Until the profile lands the grid draws the plain header with `Reading the typed statement's column statistics…`; once it lands it draws the band under `Column statistics · every row of the typed statement, not the loaded table` (`PreviewStatistics` in `data_grid.rs`). A profile that fails or runs out of time says so in place of the band. The rows, the cursor and a field being edited are not handed over again when the profile lands.
- **Stopping**: an edit stops a profile under way as it stops a read, without counting it as a superseded read, and the band over the rows still shown says `Column statistics · not read, since the statement was edited` rather than that anything failed. Coming back to the shown text profiles its rows again without reading the page again.
- **Column types**: a column with the name and storage type of a loaded column keeps that column's FineType label, title and way of being shown, as the preview's cells already do, and takes its counts, range and shape from the profile. A column the statement made, or whose type it changed, is named by its storage type, since the profile pass asks no type source.
- **Esc** closes the form and the band describes the loaded table again. A filter kept as the grid's `where` is the applied view's, not the form's.

`a_typed_filter_draws_the_band_of_the_rows_it_keeps` and `a_typed_statement_draws_the_band_of_its_own_rows` (`tests/typed_sql_where.rs`) hold it.

## Scrolling the rows

The rows layout holds a window of rows around the screen, 256 rows of margin each side (`PAGE_PAD` in `data_grid.rs`), and reads nothing else. Once the screen comes within 192 rows of an edge of that window, the next window is read on a worker thread through a second DuckDB connection and held when it lands, so a scroll is drawn from rows already held. A frame reads for itself only when the screen has gone past the held window, as after a jump, and then draws those rows with their values on that frame.

The read is kept off the frame because it grows with depth: windows are taken under an order over every column, so that adjacent windows neither repeat nor lose a row, and reaching row 10,000 sorts everything before it. Over the 16,640 rows of the California Housing Parquet, reading on the frame added 10 to 20 ms to each frame that crossed into a new window past row 8,000, against 2 to 4 ms for a frame drawn from held rows. `tests/grid_fast_scroll.rs` holds this over that file twice. One test scrolls twenty rows a step for nearly 5,000 rows, letting each read ahead land before the next step, and holds that every window the scroll reaches was read ahead of it, in any build. The other turns the wheel twenty rows a frame at 60 Hz and holds that no frame draws a row on screen without its values, and, in a release build, that no frame waited on a read.

The red outlines a debug build draws around rows during a fast scroll are egui's debug check that a widget's rect kept its id (`warn_if_rect_changes_id`, on under `debug_assertions` only): a scrolled row lands on the rect another row had a frame before. A release build does not draw them.

## The foot in a narrow pane

The band under the grid holds the `where` and `order by` fields and, at its trailing end, the count of rows and columns. The fields come first: each keeps its word and at least 40 points after it (`FIELD_FLOOR` in `grid_foot.rs`), and the count takes what is left, cut short with an ellipsis, or is left out when nothing is left. Before this rule the count was laid out first at its full width and the words drawn wherever the room put them, so in a pane about 380 points wide `order by` was drawn into `14,132 rows · 24 columns`. The fields take typing and the count only reports, so the count gives way. `tests/text_ink_frame.rs` holds it in a 760-point window.

## The header band under a `where`

While the grid's `where` holds a condition (typed in the field, kept from the palette's SQL, or kept from a brush), the rows header band describes the rows the condition keeps, not the whole table: each column's row and null counts, its range, its moments and its histogram. The status band's count already follows the condition, through the grid's own row count on a grid view and through the condition the grid publishes into the dashboard's conjunctive selections on a dashboard.

- **How the rows are measured (`MeridianApp::follow_grid_condition`)**: as a preview measures a step's table. The data file is loaded on a connection of its own, the condition is kept as one more step, and that table is profiled on a worker by the engine's profile pass, under the preview's size, memory and time limits. The answer is kept in a `ColumnProfiles` of the grid's own, apart from the inspector's, so the two never stop each other's reads.
- **Which table is measured**: the rows the grid reads. On the table the data file opened as, that file under the window's casts. After a move to another node, the copy of that node's rows the grid reads (`MeridianApp::moved_source`): a ran table's copy as it was written, and a sampled copy under the casts FineType's cast plan made as it opened, so the condition reads each column as the grid's own `where` does and the band counts the same rows. On a model's join, which no file holds, the band keeps the join's own figures.
- **What changes in a column's facts (`ColumnBandFacts::narrowed`)**: only the figures measured over rows. The label, tile, glyph and representation stay those of the opened table, since a filter cannot change what a column is, and the preview connection carries no type source to say it again. The invalid count is the one measured figure the preview cannot measure again, for the same reason, so it is carried to the kept rows at the table's rate (at least one while the column had failures and any value remains). Measured against the filter's few rows, the whole table's count would read as no value valid.
- **While a read is under way**: the band keeps the last answer, as the grid's row count does, and the whole table's figures until the first answer under a condition lands. With the condition cleared, the band describes the whole table at once.
- **A read that cannot be made** (a file over the preview's size limit, a condition DuckDB refuses on the preview connection, a read that runs out of time) leaves the band on the whole table's figures rather than showing none, and is not read again until the condition or the file changes, so a slow profile does not hold the preview gate frame after frame.
- **Only the applied condition is measured**: text still being typed in `where`, or a palette statement not yet kept, moves the rows and their count but not the band, so a profile is not read per keystroke.

## Keeping a brush as a filter

An active brush or selection on any chart over the grid (a column list sparkline, a chart row histogram, the wide side list, or a dashboard tile) can be promoted into the grid's footer `where` filter with **Keep as filter** (`keep-selection-as-filter`, bound to `Shift+W` in both Workspace and Grid contexts).

- **Where it appears**: as an accent-toned clickable `Keep as filter` entry (`grid-keep-brush`) in the status band immediately after the brushed SQL readout and selected-row count, as a `Keep as filter` button beside `Clear selection` in the chart toolbar (hidden at rest while nothing is brushed), in the command palette, and in the Edit menu beside `Clear selection`.
- **What it does (`ChartDoc::keep_selection_as_filter`)**: reads the executable DuckDB SQL from active chart gestures on conjunctive selections (`select: crossfilter` or `select: intersect`, excluding the grid's own `GRID_CONTRIBUTOR` clause and unwrapping single-element conjunctions), validates the resulting `RowsView` against DuckDB, retires those ephemeral brush gestures, and applies the condition to the grid's `where` (`apply_foot_view`). Because `apply_grid_view` publishes the grid condition under `GRID_CONTRIBUTOR` into every `crossfilter` and `intersect` selection, the charts and grid rows remain narrowed to the kept condition, the unrecorded dot appears on `where` and the window title, and the existing Save path records it through `arc` as a `filter-rows` step named by its effect (`<table>_filtered_by_<column>` for a single column, `<table>_filtered` for multiple). Non-conjunctive selections (such as `highlight` / `single` or `union`) are not offered for promotion and refuse cleanly without clearing the selection.
- **Combining with an existing view**: if the grid already holds an unrecorded `where`, the brushed condition is conjoined onto it with `AND` (parenthesising operands only when needed for precedence), and any pending `order by` is preserved. Over an unrun step's preview, or while a recorded `where` is held read-only alongside a pending `order by`, the action refuses cleanly and leaves the brush intact.
- **Needs**: requires `Selected::Rows` and `Condition::SelectionHeld` (rather than `Selected::Chart`) so brushing inside the spine's `NodeView::Grid` can also be kept.

## Design rulings and reasons

- **Both modes behind one switch (`rows · list · charts`)**: rows give a sense of individual records that aggregates cannot, so a fresh document still opens on `rows`; the columns view offers both the dense one-line `list` (for wide scanning while keeping the brush) and full `charts` rows without hiding a second switch.
- **Side list appears automatically at >= 900 pt (340 pt wide) with no toggle**: when a pane is wide enough to keep roughly five data columns legible beside the list, showing the brushable column list beside the rows pairs record-level reading with column-level filtering with zero extra chrome.
- **Sequence index and click-sortable fields instead of a named order picker**: an explicit 1-based source index and sortable headings work for any table whether loaded from a file or produced by a step, and clicking `index` always restores source order.
- **Every table behaves identically**: opening a ran step's table through the same in-memory `Dashboard::of` + `LiveDashboard` pipeline as the opening file keeps brushing, sorting, scaling, receipts and glyphs consistent across the whole workspace.
- **A typed statement's band is its own rows', after the page**: drawing the loaded table's histograms above filtered rows told a reader the statement had changed nothing it summarised, and drawing no band for any other statement hid the figures a reader types SQL to see. Profiling the whole result rather than the first page keeps the band a whole-answer summary, as the loaded table's is. The page comes first because the rows are what the reader is checking as they type; a second message on the same worker keeps one read per keystroke pause and one stop for both. The profile reloads the data file on its own connection rather than reusing the page's, a cost a later change that loads the file once per form removes.
- **Unrun steps disable brushing and say why**: brushing a 128-row preview would look like a whole-table answer when it is not; showing the preview's columns with brushing off and `"Run the step to brush its columns"` keeps the scope honest.
- **FineType family glyphs rather than a coarse numeric/text split**: per-family Tabler icons reflect the semantic richness FineType detects while staying small enough to learn at a glance, with catalogue icons winning when specified.
- **Whole-table statistics and bounded top-value aggregate**: all receipt statistics ride the aggregate profile pass (`approx_top_k` with no count, guarded `skewness`, single `quantile_cont` list, running as one aggregate query up to 64 columns and one aggregate query per 64-column chunk for tables wider than 64 columns) so profiling stays bounded in memory and brushing never re-runs profile scans.
- **Ephemeral grid views until kept**: nothing writes generated charts, layouts, sorts or scales into the Protocol folder; promoting a brush into the grid's `where` via `Keep as filter` (`Shift+W`) bridges ephemeral exploration into the existing `filter-rows` Save path without adding a second save mechanism.
- **Rulings taken for Keep as filter**: `Shift+W` pairs with `w` (`where`) and takes precedence over bare `w`; keeping retires the ephemeral brush gesture so the condition is not held twice while `GRID_CONTRIBUTOR` keeps all charts narrowed; keeping a second brush conjoins onto an existing unrecorded `where` with `AND` rather than replacing it; the layout (`list`, `charts`, or `rows`) is preserved on keep so an explorer can brush another column without losing their place.
- **Example values beside the sparklines, not a second layout**: a sparkline says how a column is spread, and a value says what one of its entries looks like (a code's shape, a date's format, a name's casing), which is what reading the rows gives. The switch sits in the list's own heading strip rather than the pane header, so the side list beside `rows` has it too without a third header switch, and it is not saved because, like an open line, it is a glance rather than a setting. The value is the first one the profile's scan reaches, not a random draw, so it costs nothing beyond the pass the receipt already rides, and on a small file it is the value a reader sees first in `rows`.
- **Spine grid view carries the same switches as the dashboard grid**: because the ledger's Rows spot was retired, the spine's `NodeView::Grid` header carries the layout (`rows · list · charts`) and scale (`auto · linear · log · symlog` in `list`/`charts`) switches matching the split dashboard's grid pane.
