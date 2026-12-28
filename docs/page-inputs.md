# Page inputs: menu, slider, search and table

How the `menu`, `slider`, `search` and `table` inputs a chart file declares are parsed, laid out, queried from DuckDB, drawn on the page and kept in sync with selections and parameters. Read this before changing `crates/brightfield-model/src/inputs/`, `crates/brightfield-shell/src/inputs/`, `crates/brightfield-spec/src/parse/walk.rs` discriminator order, `build_interval_sliders`, or how `ChartItem::ui` and the controls rail host input widgets.

## Parsing and placement

- **`input` precedes `select`.** `walk_component` checks `input:` before `select:`, so a slider carrying `select: interval` or `select: point` parses as a `Component::Input` and receives a layout rect on the page. `select: point` is accepted alongside `select: interval` (and `intervalX`, `intervalY`, `intervalXY`).
- **Layout sizing.** `brightfield-spec/src/layout.rs` reserves each composition-level input's box: sliders honour an explicit numeric `width:`; tables honour numeric `width:`, per-column `width: { col: px }` sums, `maxWidth:`, and `height:` (defaulting to 560 x 240); menus honour `style: radio` row height for literal option lists; menus and search boxes otherwise use `DEFAULT_INPUT_WIDTH x DEFAULT_INPUT_HEIGHT`.
- **Page bounds and input-only specs.** `compose_from_results` expands the dashboard's logical width and height to cover `placed_inputs` as well as placed plots and concat titles. A spec that declares inputs with no marks (such as a standalone `input: table`) composes as an input-only page rather than failing for want of marks.
- **On-page drawing and hit isolation.** `ChartItem::ui` draws page inputs over the raster rect via `brightfield_shell::inputs::draw_page_inputs`, clipped to the pane so off-screen inputs register no hit rects. `drive_gestures` checks `doc.page_inputs.contains_pointer(at)` as `on_chrome` so clicks and drags on inputs never start a plot brush underneath.
- **PNG export.** Headless PNG exports render the Vello scene only; input rects stay empty in exported PNGs.
- **Why on the page.** What a reader of a chart needs comes from its file, so an input the file declares is drawn where the file puts it. The controls rail keeps its sliders.

## Framework-free models and DuckDB refresh

Each input kind has a framework-free model under `crates/brightfield-model/src/inputs/`:

| Input | Model | What it publishes |
|---|---|---|
| `menu` | `PageMenuModel` | `SetParam` for a declared scalar param; `Point`, `PointSet` (for `null`), `ListContains` (with `listMatch: any` or `all`), or `ClearSelect` (for **All** or an empty list) for a selection |
| `slider` | `PageSliderModel` | `SetParam` for a declared scalar param; `Interval` (`[min, value]`) for `select: interval`, or `Point` (`= value`) for `select: point` |
| `search` | `PageSearchModel` | `Match` (`contains`, `prefix`, `suffix` or `regexp`, case-insensitive) when non-empty; `ClearSelect` when cleared |
| `table` | `PageTableModel` | `PointSet` across the displayed columns for the hovered row once the pointer rests; `ClearSelect` when the pointer leaves the table body |

- **Contributor identity.** Each input publishes under `{path}/input[{kind}]`. That path matches no plot's `plot_node_path`, so under a `crossfilter` selection an input filters every plot and every sibling input while sparing only itself (so a `filterBy: $sel` menu writing to `$sel` does not collapse its own dropdown to the one value it picked).
- **Target resolution.** `resolve_target` treats a declared `ParamNode::Value` as a parameter target and any declared `ParamNode::Selection` or undeclared name as a selection target (resolving undeclared selections as `intersect`, matching `selection_node`).
- **Dynamic refresh on `filterBy`.** `sync_page_inputs` tracks the live coordinator's generation. Whenever a selection changes, inputs with `filterBy:` re-query DuckDB through `Session::distinct_values_filtered` (unnesting list columns when `listMatch` is set), `Session::column_min_max`, and `Session::table_input_page`.

## Input-specific behaviour

- **Menu.** Data-derived menus (`from:` + `column:` without literal `options:`) prepend an **All** entry that clears the menu's clause. Literal `options:` accept bare scalars, arrays, `null`, and `{ value, label }` objects. A selection-bound menu with an explicit initial `value:` seeds its clause on dashboard load so views open already filtered. Brightfield's `style: radio` and `style: checkbox` presentations remain supported.
- **Slider.** When `min:` or `max:` is omitted and `from:` + `column:` are declared, `PageSliderModel` reads the bounds from DuckDB and defaults `step:` to `(max - min) / 500` when no `step:` is declared. Sliders on the page and sliders in the controls rail share `ChartDoc::interval_drags` (coalescing to the newest value, one dispatch at a time) and `Composed::params` / `Composed::intervals`.
- **Search.** Supports `type: contains` (default), `prefix`, `suffix`, and `regexp`, `field:` column overrides, `from:` + `column:` autocomplete queries, and coalesced typing with a clear button (`x`).
- **Table.** Supports `from:`, `as:`, `filterBy:`, `columns:`, numeric or per-column `width:`, `maxWidth:`, `height:`, per-column `align:` (defaulting to right for numeric Arrow types and left otherwise), per-column `header:` labels, and `rowBatch:` (default 100). Scrolling within two rows of the loaded end loads the next batch from DuckDB (`LIMIT` / `OFFSET`). Clicking a column header toggles ascending and descending sort and reloads from offset 0; Cmd-click or Ctrl-click resets to natural order. Row hover uses the same two-frame pointer-stillness gate as `nearest` (DEV-0022), publishing only when the pointer rests and the hovered row changed, and clearing immediately on leave.
