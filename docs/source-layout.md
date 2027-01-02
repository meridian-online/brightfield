# Source layout

No source file under `crates/*/src` is meant to pass 5,000 lines, and no function there is meant to carry `#[allow(clippy::too_many_arguments)]`. This doc says how a file that has grown past that is split, how a split is checked, where the split families (`window/`, `protocol/`, `app/`, `pipeline/`, `shelf/`, `legend/`, `mark/`, `scale/`, `brightfield-engine`'s child modules, `layout/`, and `parse/`) put their code, and which parameter structs replace long argument lists. Read it before splitting a source file, adding or moving code in those module families, or giving a function a parameter struct.

## Why

A file of tens of thousands of lines is slow to review, conflicts whenever two branches touch it, and costs a reader, a person or a coding agent, far more than the part they came for. A file that holds one concern a reader can name (a region of the window, a kind of mark, a stage of a pipeline) is found by its name and read whole.

A split preserves behaviour. It changes where code lives and nothing else: not what the window draws, what a key does, what a file holds or what a public item is called. Work that changes code, such as cutting a long function into parts, is done apart from a split, so each can be reviewed for what it is.

## How a file is split

- **A move is a move.** An item's body, its doc comment and its attributes move unchanged. The only edits a move makes are the `use` lines of the new file, the `mod` and `pub use` lines of the old one, a wider visibility where a sibling module now calls the item, and intra-doc links that no longer resolve. A commit that moves code changes nothing else, so `git diff --color-moved` shows it as moved and a reviewer reads the few lines that are not.
- **Visibility widens as little as it can.** A private item that a sibling module needs becomes `pub(super)`. Nothing becomes more public than `pub(crate)` because of a move, and an item that was `pub` stays reachable at its old path through a `pub use` in the file it left, so no caller outside the family changes. The compiler chooses what is widened: an item is widened when a caller loses it, not ahead of need.
- **A new module is a child of the file it came from.** `foo.rs` gains `foo/bar.rs`, declared `mod bar;` in `foo.rs`. A child module sees its parent's private items, so a struct's fields stay private to the family and need no accessor.
- **An `impl` block per module.** A type's methods may be written in several `impl` blocks across the modules of a crate, so each module opens `impl MeridianApp { ... }` over the methods of its concern. No trait and no wrapper type is added to carry them, since either would be code the move did not need.
- **Imports are named.** A module names what it uses (`use super::{A, B};`), with no `use super::*`, at the cost of longer `use` lists: a reader sees what a module depends on, and an unused import is reported.
- **A module is laid out in one order.** Its `//!` comment, its `use` lines in four groups (`std`, other crates, `crate::`, `super::`), then constants, types and free functions, then its `impl` block, then `mod tests`.
- **Each module opens with a `//!` comment** saying what part of the window (or pipeline, or mark) it holds, in the present tense, with no account of where the code came from.
- **Unit tests stay with what they test.** A test that names one module's items lives in that module's `mod tests`; a test that spans modules stays in the parent's.
- **Tests keyed to a file's path follow the code.** The tests that read source text (`crates/brightfield-shell/tests/token_discipline.rs`, `crates/brightfield-shell/tests/rail_entry_ids.rs`) walk every file under `src/`, so they read a new module without being told to. What a move can empty is an entry keyed by path: an allowlist's path suffix, or an assertion made about one file by name. Each such entry is made to hold for the modules the code moved to, so a rule that covered `window.rs` covers every file under `window/`.
- **A path in a comment or a doc follows the code.** A comment or `docs/` page that names a file and line of a split file is corrected to the item's new home, or to the item's name where a line number added nothing. A moved comment otherwise keeps its words.
- **A doc link is written for the module its comment sits in.** `cargo xtask ci --step doc --nightly` refuses a link that does not resolve, private items included. Run it after a split or a move: without `--nightly`, as in a pull request's gate, the step reads public items only, so a dead link in a private item would first show at the nightly. A name the moved code uses is imported, and its links still resolve. A name only a comment mentions is not imported (the import would be unused), so its link carries its path: `crate::app::ChartFault`, or `super::Name` for an item of the parent. Links through `Self::` and `MeridianApp::` need no change.
- **A split stays inside its crate.** Crate boundaries are a separate question from file size.

## Parameter structs

A function that would need `#[allow(clippy::too_many_arguments)]` takes a struct in place of the run of positional arguments, because a call of nine positional arguments does not say which is which and the lint is right about it.

- **The struct is named for what it carries** (`ComposeInputs`, `HeldTableContext`, `PaneContext`), is private to its module family, and borrows where the arguments were borrowed.
- **Arguments that travel together share one struct.** A struct is not made per function when two functions pass the same six things.
- **`ui: &mut egui::Ui` and `&mut self` stay as arguments.** A struct holding `&mut` borrows of several fields of `MeridianApp` is avoided where it would force the caller to restructure its borrows; such a function becomes a method or takes fewer things.
- **Evaluation order at the call site is kept.** Struct fields are written in the order the arguments were, since an argument expression may have an effect.
- **An attribute that allows a second lint keeps it only while the new signature still trips it.** Where one `#[allow]` names `too_many_arguments` beside another lint, `too_many_arguments` always goes, and the second lint goes too when moving arguments into the struct removes what triggered it (for example `fn_params_excessive_bools` when the bools move into the struct).
- **A parameter struct is its own commit,** apart from any move, because it changes code and a move does not.

## Checking a move

Compiling does not show that a move changed nothing, so a moving commit is checked three ways.

1. **Line accounting.** The lines of the split file at the commit the work started from are compared with the lines of the file and its child modules now, leaving out `use` lines, `mod` lines, `impl` openers and visibility prefixes, and joining a signature that a wider visibility made rustfmt wrap. Every other line must appear the same number of times on both sides. What differs is read, and is either a doc-link path or a `//!` header the rules above allow, or a mistake. When `main` changes the file while the split is open, the same count is made of `main`'s change: each line it adds is in the family once more than before, and each line it removes once fewer.
2. **The compiler and the lints.** `cargo check` over all targets, then `cargo xtask ci --step fmt`, `--step clippy` and `--step doc --nightly`, with no new `#[allow]`.
3. **The tests.** The crate's unit tests on each commit; the end-to-end tests of the region a commit moved; and, before the pull request is called ready, the crate's whole suite with its end-to-end and pixel tests (`cargo xtask ci --step <test step> --nightly`), because the pull-request gate leaves `brightfield-shell`'s own test targets to the nightly and a split of the window touches every one of them.

Pixel baselines are not redrawn. A move that changes a pixel is a bug in the move.

## The window's modules

`crates/brightfield-shell/src/window.rs` holds the module's doc comment, the `MeridianApp` struct and the types of its fields that every module reads, its construction (`new`, `with_layout`, `headless`, `assemble`), `documents_changed`, the accessors and verb names every module uses, the `mod` and `pub use` lines, and the tests that span modules. It stays under 5,000 lines, and each module under `crates/brightfield-shell/src/window/` under 3,500, `frame.rs` apart.

| Module | Holds |
| --- | --- |
| `apply.rs` | Performing the requests a frame's panes raised: the dispatch of each verb, the SQL of the step the canvas shows, and removing a recorded step or putting it back. |
| `asset_gate.rs` | A run waiting for the downloaded packs its steps read: the preflight, the Download question and the download ahead of the run. |
| `boot.rs` | What the window boots on: the `Boot` that says which documents a spec, a data file or a Protocol opens as, what the canvas holds over them, and the size the window asks for. |
| `canvas_panes.rs` | The canvas's panes: a region's occupant, the pane group of a hero and the grid beside it, the split, the pane header's crumbs and counts, and the banner at the canvas's top. |
| `change_host.rs` | Opening, closing and answering the Inspector's Change section (`crate::change_pane`) and its keys. |
| `chart_choice.rs` | Chart over any table or view: which chart a node opens, the Which chart sheet and New chart. |
| `chart_rename_sheet.rs` | Rename chart: the name field over the chart on the canvas and what follows the new name. |
| `closing.rs` | Leaving the Protocol the window holds: where the window is going, the close question and its answers, and the close that waits for runs to land. |
| `column_profiles.rs` | Column profiles: a table's columns as the Columns tab, the inspector and the grid's header band read them, and the worker read behind each. |
| `command_host.rs` | The window's side of the command form: opening it, keeping its draft as a step not yet saved, and dropping it. |
| `credentials_state.rs` | The window's state, Keychain vault integration, and action handlers for the Credentials sheet. |
| `step_loss.rs` | What the window reads on workers to say what each step lost: each SQL step's kind, a layout step's count, the rows or values opened from the Step section, and the repair it offers. The words and the count are `src/step_loss.rs`, and the reading of the run's record is `src/protocol/loss.rs`. |
| `cte_measure.rs` | Background read-only DuckDB `DESCRIBE` and `EXPLAIN` measurement cache and worker for expanded SQL CTE nodes, coordinated via `ProtocolDbGate`. |
| `destination.rs` | The window's side of the Destination modal: what it was opened for, the system panel and folder access it asks for, and stepping aside for the Credentials sheet. |
| `downloaded_assets_state.rs` | The window's state and background jobs for the Downloaded assets sheet. |
| `draft_chart.rs` | A new chart as a draft: opening it on the suggestion four-square under a live shelf, and putting back the chart it stood in for. |
| `dashboard_add_sheet.rs` | Add to dashboard: the list of dashboards over the saved chart on the canvas, and adding the chart to the one taken or to a new one. |
| `dashboard_page.rs` | What a dashboard's pane says around its page: the author's claim at its head and the foot that invites a drag. |
| `draft_save.rs` | Save writing a draft chart or dashboard to its own file in the Protocol's folder. |
| `explorer_rail.rs` | The right rail's Columns tab: which of the rail's two tabs is shown, which table the column explorer describes, drawing it, the re-binning reads its cards ask for, and the filter its cards edit (`ShownRows`, `FilterFeed`). |
| `export.rs` | Exporting: a chart's picture copied or saved, and a table's rows saved as a spreadsheet or CSV. |
| `filled.rs` | Which button the window fills: the rule's lines as a pure function (`filled` over `Screen`), and the window's reading of itself for it. |
| `filter_condition.rs` | A saved filter's condition or sort's order as the Step section's words and field edit it, and the few words the pane's header says a step does: read out of the step's SQL buffer, put back into it, and handed to the grid's preview. |
| `frame.rs` | One frame of the window: `MeridianApp::draw`, with the tab strip set before it renders and read back after. |
| `front_door.rs` | The front door: what the window draws while nothing is open. Its way in on the left (the buttons, the usage card, the Protocols with their small spines) and its charts on the right (the map drawn live and the tiles under it). |
| `grants.rs` | The folders the window asks for: the Protocols-folder question and the folder grants an open, a move or the sources browser needs. |
| `grid_pane.rs` | The grid pane: a table's grid on the canvas, the grid of a node the window does not hold, the header's title and notes, and a selection kept as a filter. |
| `join_workbench.rs` | The window's side of the collapsible Join Profile workbench: Model-edge and Grid draft/committed docking, async `JoinProfileWorker` polling, Spine warning marks, diagnostic tabs and read-only sub-grids, and schema-guarded in-place rewrites. |
| `keys.rs` | The window's keys: keystroke tokens read as egui keys, the bindings of the navigation, grid and Versions families, and the handlers that take a command's key. |
| `marks_sheet.rs` | The marks on the grid's rows in the window: their keys and commands, and the list that marks the rows shown or shows the marked ones. |
| `menus.rs` | The menu bar: its rows read against what the window holds, and the commands chosen from a menu. |
| `model_pane.rs` | The model pane of an own-files Protocol: its document and spine, its keys and actions, its rows in the grid, and its drawing. |
| `node_move.rs` | The window moving to the node in focus: that node's rows opened in the chart document's session and the held table changed in place. |
| `notices.rs` | The window's standing notices: the banners over a chart's load, over a Protocol folder that could not be read, and over paths the system refused. |
| `open.rs` | Opening files and Protocols: a data file, a folder, a workbook or a database, a saved Protocol's open on the window's thread or a worker, a reload, and the banners a failed open leaves. |
| `operation_host.rs` | The window's side of an operation: starting it, reading it as it is made, keeping it, dropping it, and saying what it needs. |
| `overlay.rs` | The overlay slot: the one overlay over the workspace, its sheets and their words, the command palettes and quick open. |
| `panel_tiles.rs` | A dashboard's panel tiles: opening a tile over the grid and going back, saving the open panel, and reading the panels again after a reload or a run. |
| `paste_sheet.rs` | Paste a table: the clipboard's text read as a table, the sheet that shows it, and adding it as a file and a source. |
| `places.rs` | The places above the spine and the title band's place fields: their keys, verbs and tabs, and the Protocol's name and Location fields. |
| `preferences.rs` | Preferences and what the sheet reaches: choosing the Protocols folder, the default-app question, and usage telemetry. |
| `preview_run.rs` | A node no run has reached running on its own as a preview, one at a time, and the move that completes when it lands. |
| `protocol_folder.rs` | The folder of the Protocol the window holds: renaming the Protocol or moving its folder, and what the window says when the folder is gone. |
| `protocol_versions.rs` | Listing the Protocol's own versions in the Versions panel, and stepping the Protocol back to one. |
| `rails.rs` | The navigator rail, the right rail and the console: their widths and collapse, the inspector's sections, what an ask borrows of the right rail and gives back (`RailBeforeAsk`), and the extents a rail declares. |
| `recents.rs` | Recents bookkeeping: the id a document is remembered under, and putting an own-files Protocol at the head of the list. |
| `secret_gate.rs` | A run waiting for the secrets its steps read: the open-time check behind the canvas banner, the `arc secrets check --runnable` worker, and Secrets for this run ahead of the pack gate. |
| `sink_edit.rs` | A saved step that writes a file, edited in place: which steps **Edit step** opens in an operation's form, the draft begun from the step's record, and its save through `arc operation update` with the credentials its destination takes. |
| `ribbon.rs` | The ribbon in the window: its keys and verbs, the commands its selected tab lists, its command row, and the sentence a greyed command or refused key says. |
| `run.rs` | Running a Protocol: what Run writes and starts, the runs the window waits on, the run state, and landing a finished run. |
| `save.rs` | Saving: what Cmd+S saves, the unsaved work recorded through arc as steps, and taking on the Protocol the folder holds once written. |
| `share.rs` | Share: its menu, the Save a copy to share dialog, and the Protocol archive it saves. |
| `shelf_host.rs` | The chart's shelf in the window: its band under the hero's header, its keys, and the card its open cell's list is drawn as. |
| `situation.rs` | What the window tells the command registry, and the commands the inspector's Column section lists for a selected column, retyping it and choosing its format among them. |
| `sources.rs` | The open Protocol's sources: the sources browser, New Protocol, adding files and folders as sources, and selecting a source on the spine. |
| `start.rs` | The window's starts: the way back to the front door, the shipped starting points, a start fetched on a worker, and a Protocol archive from a link or from this Mac. |
| `status.rs` | The status band: the count it leads with, its leading line, its entries, the command it teaches after a pointer use, and at its right end the run status that opens the console and the line saying where the keys are listed. |
| `step_pane.rs` | `StepPane` (`CanvasHolds::Step`): vertical split SQL editor and live DuckDB preview worker coordinated via `ProtocolDbGate`, CTE cursor/chip switching, multi-output tabs, `op:` values view, `check:`/`measure:` views, two-writer `⌘S` rewrite/record, disk reload, and dirty-buffer retention across in-place reloads. |
| `step_settings_host.rs` | What the inspector reads from the manifest beside the steps' work: a saved step's settings form, its opening, save and drop, and the parameters a run is given. |
| `title_band.rs` | The title band: the mark that goes home and opens the menus, the document's name that opens the Name and Location fields, the ribbon's tabs, Share and Run, and the progress readout that stands in Run's place. |
| `trust.rs` | Restricted and untrusted Protocols: opening one restricted, the band over its canvas, trusting it or a folder above it, and taking trust away. |
| `typed.rs` | Statements typed on the chart palette's statement form: what a statement is read against, its rows in the grid, and keeping it as a step. |

Code for a region goes in that region's module. What a verb does once its key or request arrives lives with the region it acts on, and `keys.rs` holds only the handler that takes the key. A concern with no module here gets one of its own, by the rules above, before `window.rs` or a neighbour grows to hold it.

## The one long function

`MeridianApp::draw` lives whole in `frame.rs`. It is the one long function left in the family, and most of `frame.rs`. Cutting it into a function per region changes code, so it is not a move and is not done as part of a split.

## The column explorer's modules

Shared column classification, inks, and inline/chip painting live in `crates/brightfield-shell/src/column_mark.rs` (`ColumnMark`, `ColumnInks`, `ColumnMarkIndex`), used by the grid, the Column Explorer, the chart shelf, SQL surfaces, and the grid filter line (`FootBandInput` in `grid_foot.rs`).

`crates/brightfield-shell/src/column_explorer.rs` holds the explorer's module doc comment, `mod` declarations and `pub use` re-exports, `ExplorerColumn` and `explorer_columns`, `ColumnExplorerState`, `ExplorerInput`, `RebinState`, `ExplorerAction`, `ColumnExplorerDrawn`, the header strip (filter, sort words and the `Examples` switch), `listed` and `draw_column_explorer`. It paints over profiles and reads no database. The window's side is `window/explorer_rail.rs`, and the worker reads of a card's `log` or `symlog` bins are `explorer_rebin.rs` (`ExplorerRebins`, `RebinKey`, `RebinFrom`). What the cards filter by is `explorer_filter.rs` (`ExplorerFilterState`, `RangeFilter`, the quoting of a name and a value, and the condition a filter becomes), which reads no database either; the document's side of it is `app/explorer_filter.rs`, and the worker reads of the rows a filter keeps are `filter_profiles.rs` (`FilterProfiles`, `FilterAsk`, `FilterAnswer`). `docs/column-explorer.md` says what each draws.

| Module | Holds |
| --- | --- |
| `row.rs` | `RowDrawn`, `VisualKind`, a column's shape (`shape_of`), the rows the scroll shows, and each closed row's glyph, name, picture, summary and share of rows not valid. |
| `card.rs` | `CardDrawn`, `CardParts`, `NumericCardDrawn`, `TemporalCardDrawn`, `CategoryRowDrawn`, `Picture`, the type-tinted header strip, and the numeric, temporal, categorical and words bodies with the scale switch. |
| `words.rs` | Compact counts and ranges, `value_label`, `not_valid_share`, span words, and `is_known_sentinel`. |

## The render crate's mark and scale modules

`crates/brightfield-render/src/mark.rs` holds the `MarkRenderer` trait, `Interpolation`, `HighlightStyle` and `HighlightState`, shared column, colour, opacity and dash helpers, the renderer registry (`default_renderers`, `configured_renderer`, `ColourOverrideRenderer`, `find_renderer`), scene counters, `mod` and `pub use` re-exports, and cross-mark tests. Each mark kind lives in its own child module under `crates/brightfield-render/src/mark/`:

| Module | Holds |
| --- | --- |
| `area.rs` | `AreaAxis` and `AreaRenderer` (`area`, `areaY`, and `areaX`). |
| `arrow_mark.rs` | `ArrowRenderer` (`arrow` curved or straight shafts with chevron heads). |
| `axis_mark.rs` | `AxisMarkRenderer`, `ExplicitAxisKind`, `render_axis_mark_on_panel`, `render_axis_mark_title_only`, `render_facet_axis_mark`, `render_facet_grid_mark`, and `resolve_axis_anchor` (`axisX`, `axisY`, `axisFx`, `axisFy`, `gridX`, `gridY`, `gridFx`, and `gridFy`). Its child modules under `axis_mark/` hold where an axis's parts stand (`placed.rs`), its ticks (`ticks.rs`) and the routine that draws a mark's axis and a plot's own (`geometry.rs`). |
| `bar.rs` | `BarAxis`, `BarRenderer` (`barY` and `barX`), and in-bar label placement. |
| `cell.rs` | `CellAxis` and `CellRenderer` (`cell`, `cellX`, and `cellY` categorical grids). |
| `conic.rs` | `Conic` and `ConicKind`: the conic projections cut at two parallels a file writes. |
| `contour.rs` | `ContourRenderer` (`contour` lines and bands, over the shared KDE grid or the pixel-sized one). |
| `delaunay.rs` | `DelaunayRenderer` (`voronoi`, `voronoiMesh`, `delaunayMesh`, `delaunayLink` and `hull`), over the triangulation in `src/delaunay.rs`. |
| `density.rs` | `DensityAxis`, `Density1DRenderer`, `KdeGrid`, `build_kde_grid`, and `Density2DRenderer`. |
| `density_curve.rs` | The curve of a `densityX` or `densityY` smoothed in pixels, as rows for an area, a line or dots. |
| `dot.rs` | `DotRenderer` (`dot`), `DotRadius`, `NumberFill`, and `number_ramp_for`. |
| `drawn.rs` | `elements` and `row_points`: where a drawn mark's rows are on screen, for `crate::pick` to choose among. |
| `errorbar.rs` | `ErrorbarAxis`, `ErrorbarRenderer` (`errorbarX` and `errorbarY`), and `normal_quantile`. |
| `fit.rs` | `shapes_frame`: the box round the shapes of a `projectionDomain`, which a map is fitted to. |
| `frame.rs` | `FrameRenderer` (`frame` plot border or single-edge line, drawn outside the mark clip). |
| `geo.rs` | `GeoExtent`, `GraticuleKind`, `GraticuleLine`, `PlotGraticule`, `GeoRenderer`, `GeoFeatures`, and GeoJSON ring parsing. |
| `globe.rs` | `GlobeRenderer` (`sphere` and `graticule`) and the frame a projection gives a whole globe. |
| `grid_field.rs` | The lines, bands and points a `contour` and a `density` draw of a field of densities. |
| `grid_order.rs` | Which of the points or outlines a density or a `contour` works out are drawn, and in what order: its `filter`, `sort`, `reverse` and `select`. |
| `grid_groups.rs` | Which grid or curve each row of a split density belongs to, and the limits on how many one mark has. |
| `grid_interpolate.rs` | The `nearest`, `barycentric` and `random-walk` filling of a grid's empty cells. |
| `grid_smooth.rs` | The Gaussian a grid of cells is smoothed by. |
| `heatmap.rs` | `HeatmapRenderer` (`heatmap` KDE-smoothed density ramp). |
| `hexbin.rs` | `HexbinRenderer` (`hexbin` pointy-top hexagonal density bins) and hexbin column names. |
| `hexgrid.rs` | `HexgridRenderer` (`hexgrid` decorative dataless hex mesh) and sibling lattice reconstruction. |
| `image.rs` | `ImageRenderer` (`image`), `Picture`, `Pictures`, and `Fit` (`preserveAspectRatio`). |
| `line.rs` | `LineAxis` and `LineRenderer` (`line`, `lineY`, and `lineX`). |
| `link.rs` | `LinkRenderer` (`link`) and shared paired-endpoint scale and position resolution (`link` and `arrow`). |
| `outline.rs` | `Outline`, `RampedStroke`, `augment_stroke_ramp`, and whether a mark that is usually filled wears its fill or an outline. |
| `pixel_grid.rs` | `PixelGridRenderer` (`denseLine`, `rasterTile`, and a `raster` or `heatmap` whose file sizes its cells), and the grids kept between fitting a plot's scales and drawing it. |
| `projection.rs` | `Projection`, `MERCATOR_CLIP_LAT`, and map projection forward transforms shared by `dot.rs` and `geo.rs`. |
| `raster.rs` | `RasterRenderer` (`raster` binned 2D heatmap) and `bin_step` recovery. |
| `rect.rs` | `RectKind` and `RectRenderer` (`rect`, `rectX`, and `rectY`). |
| `regression.rs` | `RegressionRenderer` (`regressionY` and `regressionX`) and confidence-band drawing. |
| `rule.rs` | `RuleAxis` and `RuleRenderer` (`ruleX` and `ruleY`). |
| `series.rs` | `split_into_series`, `series_column`, `curve_of`, `LineShape`, and `LinePainter`: which rows make one line or area, and a line whose look changes along it. |
| `specialist.rs` | `SpecialistOptions`, where a row is placed (`places`) and its ink, shared by the marks above and below. |
| `stack.rs` | Shared stack ordering, stack offsets, `StackBucketKey`, and interval snapping helpers for `area*`, `bar*`, `rect*`, and `rule*`. |
| `text.rs` | `TextRenderer` (`text`), `column_as_labels`, and `number_labels`. |
| `tick.rs` | `TickAxis` and `TickRenderer` (`tickX` and `tickY` band or frame ticks). |
| `tip_rows.rs` | `TipRows`: the rows a mark's readout is read from and where each is drawn, with rows worked out for a curve, a grid and a fitted line. |
| `vector.rs` | `VectorRenderer` (`vector`, `vectorX`, `vectorY` and `spike`), the default length scale, and `HexagonRenderer`. |
| `waffle.rs` | `WaffleRenderer` (`waffleX` and `waffleY`). |

`crates/brightfield-render/src/scale.rs` holds `Scale` and its mapping/inversion methods, `ViewExtent`, `ScaleSet`, `HexLattice`, category and math helpers (`order_categories`, `log_of`, `symlog_of`, `quantile_sorted`, `interpolate`, `ramp_at`), `mod` and `pub use` re-exports, and core scale tests. Its seven child modules under `crates/brightfield-render/src/scale/` hold:

| Module | Holds |
| --- | --- |
| `anchor.rs` | `anchor_scales` and `anchor_scale` for widen-only crossfilter scale reconciliation. |
| `colour.rs` | `SequentialScheme`, built-in colour stop tables, `ColourScale`, diverging scale construction, and `OTHER_CATEGORY` overflow folding. |
| `infer.rs` | Single- and multi-layer scale inference, scale unioning, radial range inference, `AxisClass`, and Arrow `Decimal128` conversion helpers. |
| `mix.rs` | `mixed`: a colour between two others in RGB, HSL, HCL or Lab. |
| `pin.rs` | `PinnedDomain`, `PinnedDomains`, `ColourPin`, `ColourOverride`, and written-end/colour-pin application. |
| `ramp.rs` | `RampCurve`, `Ramp` and `apply_ramp_settings`: a colour, opacity or radius scale bent by the plot's own settings. |
| `tuning.rs` | `Tuning`, `BandSpacing`, `BandWords` and `AxisTuning`: a plot's range, clamp, rounding, percent, base, constant, exponent and band spacing, and how a `Scale` takes them. |

In `crates/brightfield-render/src/scene.rs`, `PlotOptions` groups the plot-level composition inputs shared by `build_multi_mark_scene_pinned`, `draw_plot`, and `draw_plot_with_counting`, and private `FrameOptions` groups the frame-drawing inputs shared by `draw_axes` and `draw_multi_mark_scene`. Its child module `scene/tuned.rs` puts a plot's x and y scale settings on the scales its marks inferred, `scene/axes.rs` says which axes a plot draws itself, draws them and says where their parts are, `scene/aspect.rs` gives a plot the shape `aspectRatio` asks for and carries its scales to the ends its axes are drawn to, `scene/clip.rs` says what each layer is held inside, and `scene/facet.rs` draws a plot split into small multiples, with `scene/facet_names.rs` for the names and lines the plot's `fx` and `fy` settings ask for, over the panel geometry in `crates/brightfield-render/src/facet.rs` (`FacetValues`, `HeldPanels`, `FacetGrid`), whose `facet/spacing.rs` says where the panels stand and `facet/names.rs` which side their names do and the room they take.

`crates/brightfield-render/src/opacity.rs` holds `OpacityScale`, `OpacityForm` and `OPACITY_STEPS`: the one opacity scale a plot's marks and its opacity legend are drawn through. `crates/brightfield-render/src/symbol.rs` holds `symbol_path`, the outline of each shape a symbol legend draws (`docs/legends.md`).

`crates/brightfield-render/src/pick.rs` answers what a point is on, what a rectangle touches and which row is nearest, over shapes alone. `crates/brightfield-shell/src/pick.rs` reads the values off the row it answers with and makes the clause (`docs/chart-interactions.md`).

## The engine crate's modules

`crates/brightfield-engine/src/lib.rs` holds the crate's doc comment, `pub mod` and private `mod` declarations, `pub use` re-exports keeping every public item at the crate root, `BatchAssemblyError`, DuckDB connection and User-Agent helpers, `DispatchResult`, the `Session` struct, `CachedStatement` and `SqlCache`, core session accessors and lifecycle (`reload_spec`, `invalidate_derived_state`, `observe_data_fingerprint`, `set_sample`, `set_geometry_keys`, scan tally bookkeeping, query classification, and `build_mark_index_map`), and cross-module tests. Its ten private child modules under `crates/brightfield-engine/src/` hold:

| Module | Holds |
| --- | --- |
| `execute.rs` | Mark SQL emission, DuckDB execution (`execute_mark`, `execute_all`, `execute_emitted`), `mark_schema`, `unsampled_mark_facts`, and `drawn_primitive_estimate`. |
| `load.rs` | `Engine`, `LoadOptions`, `LoadResult`, `NetworkPolicy`, source DDL execution, extension setup, and offline/network failure classification. |
| `materialise.rs` | `MATERIALISE_BUDGET_FLOOR_BYTES`, `Session::materialise_source`, `reshape_copy`, `hidden_columns`, `set_hidden_columns`, and `in_memory_table_bytes`. |
| `navigation.rs` | `AxisExtent`, `NavigationExtent`, `DeclinedMark`, plot pan/zoom navigation extents, `NavigationFilterPass` construction, `navigate`, `update_extent`, and `declined_navigation`. |
| `profiler.rs` | `Profiler`, `Session::profile_sources`, `profile_sources_counting_scans`, `profile_columns_with`, distribution histograms, and exact distinct-count queries. |
| `reactive.rs` | Reactive parameter and crossfilter selection state, `propagate_param`, `update_param`, `propagate_selection`, `clear_selection`, and contributor predicates. |
| `rows.rs` | `DistinctValues`, `TableInputQuery`, `TableInputColumn`, `TableInputRow`, `TableInputPage`, `Unmatched`, `UNMATCHED_BLANK`, `RegionReader`, `RowsView`, `CellLiteral`, step row queries and windowed grid reads, `cell_literal`, `nearest_row`, `bin_at`, `unmatched`, `distinct_values`, `distinct_values_filtered`, `column_min_max`, and `table_input_page`. |
| `sql_gate.rs` | `condition_statement_count`, `order_statement_count`, `read_only_statement`, `PlainSelect`, `plain_select`, `StatementReading`, `statement_reading`, AST inspection helpers, and windowed SQL builders. |
| `column_sources.rs` | `ColumnSources`: which column of the loaded table each column of a previewed result is taken from, read from DuckDB's bound plan. |
| `step_preview.rs` | `ProtocolDbGate`, `ProtocolRunGuard`, `ProtocolPreviewOpen`, `PrefixStatement`, `StepPreviewResult`, `WarmSchema`, `WarmPreview::open_from_protocol_db`, `WarmPreview::preview_step_script`, `WarmPreview::introspect_schema`, `WarmPreview::snapshot_revision`, `WarmPreview::loaded_tables`, `WarmPreview::attached_databases`, pre-lock local file pre-loading (with `excel` loaded first when the step reads a workbook), the leading statements a preview runs, passes over or refuses, `ARC_PARAM_*` substitution, prefix replay caching with base-table shadowing, and in-place mutation checks. |

In `crates/brightfield-engine/src/preview.rs`, `PreviewBounds` groups the resource and cancellation bounds (`file_limit_bytes`, `deadline`, `stop`) shared by `preview_first_page_stoppable`, `preview_row_count_stoppable`, `preview_profile_stoppable`, and private `with_chain`.

`crates/brightfield-engine/src/plain_step.rs` reads a filter's condition or a sort's order, by DuckDB's own parse, into the column, comparison and value plain words can say, and writes them back as SQL. Among `brightfield-engine`'s public modules, `crates/brightfield-engine/src/sql_ast.rs` holds the SQL lexer, statement splitter, CTE discovery, cursor-aware active `SELECT` clause and expression spans, `analyse_cursor` (which previews the next statement when the cursor's own only prepares the session, as a load step's first does), and scoped completion context for live step preview.

`crates/brightfield-engine/src/file_pattern.rs` writes a file's path so that DuckDB's file readers read that file alone, and reads such a path back. `sources.rs` (load steps), `step_preview.rs`, and the shell's `share_protocol.rs` and `rename.rs`, use it.

Outside the `window/` family, `crates/brightfield-shell/src/rail_section.rs` draws the header and the folding body of each section on the Details tab; `crates/brightfield-shell/src/step_editor.rs` holds the highlighted SQL code editor widget used by `window/step_pane.rs`: syntax token inks, active-clause wash and expression highlight, line-number gutter, read-only rendering, and scoped SQL completion popups. `crates/brightfield-shell/src/typed_sql/names.rs`, a child of `typed_sql.rs`, works out the names offered on the palette's statement form from the same `analyse_cursor` reading: tables and columns only, scoped to the tables the statement reads, with a step's columns read on the form's shared preview connection. `typed_card.rs` lists them at the caret.

## The spec crate's layout and parse modules

`crates/brightfield-spec/src/layout.rs` holds `Rect`, default size constants (`DEFAULT_PLOT_WIDTH` to `DEFAULT_BASE_FONT_SIZE`), `LayoutNode`, `LayoutTree`, `resolve_space_value`, `Avail`, `compute_layout`, `compute_layout_with`, `literal_attribute`, intrinsic sizing and component layout builders, `mod` and `pub use` re-exports keeping every public item at `brightfield_spec::layout`, and core layout and `plotDefaults` baseline tests. Its nineteen child modules under `crates/brightfield-spec/src/layout/` hold:

| Module | Holds |
| --- | --- |
| `axis.rs` | `FixedDomains`, `resolve_fixed_domains`, `DomainReading`, `DomainReadings`, `read_domains_in`, `resolve_domains`, `TickCounts`, `tick_count_target`, `resolve_tick_counts*`, `AxisFormat`, `TickFormats`, `TickFormatReading`, `read_tick_format`, `resolve_tick_formats*`, `GridLines`, `grid_switch`, `resolve_grid_lines*`, `AxisEnd`, `AxisEnds`, `axis_end_switch`, `resolve_axis_ends*`, `AxisReverse`, `axis_reverse_switch`, `resolve_axis_reverse*`, and `param_held_axis_warnings`. |
| `colour.rs` | `DRAWN_COLOUR_SCHEMES`, `ColourSchemeReading`, `read_colour_scheme`, `resolve_colour_scheme_name`, `DRAWN_COLOUR_SCALES`, `ColourScaleReading`, `read_colour_scale`, `resolve_colour_scale_*`, `ColourStepsReading`, `read_colour_steps`, `resolve_colour_steps`, `colour_pivot`, `resolve_colour_pivot`, `colour_reverse_switch`, `resolve_colour_reverse`, `ColourDomain`, `colour_domain`, `resolve_colour_domain`, `colour_range`, `resolve_colour_range`, and `param_held_colour_warnings`. |
| `axis_settings.rs` | `AxisSettings`, `AxesSettings`, `read_axis_settings`, `read_axes_settings`, `read_axis_mark_settings`, `axis_setting_needs`, `plot_setting_needs`, `margins_beside`, `title_bands`, `resolve_aspect_ratio_in`, `PlotClip`, and `resolve_plot_clip_in`: what a file asks of one axis, read by the axis's prefix for a plot and for an axis mark, and the settings of the whole frame. |
| `facet.rs` | `FACET_OPTION_KEYS`, `MarkFacets`, `mark_kind_splits`, `plot_can_split`, `plot_is_split`, and `resolve_mark_facets`: which columns a mark is split into small multiples by. |
| `facet_settings.rs` | `FacetSettings`, `FacetSideSettings`, `FacetValue`, `read_facet_settings`, and `is_facet_setting`: what a plot writes for its small charts. |
| `filter.rs` | `MARK_FILTER_KEY`, `MARK_FILTER_COLUMN`, `MarkFilter`, `mark_kind_filters`, `mark_is_aggregating`, and `resolve_mark_filter`: a mark's own `filter:` column or SQL expression option. |
| `frame.rs` | `SideInsets`, `resolve_plot_insets`, `SideMargins`, `resolve_plot_margins`, `DEFAULT_MARGIN_*`, `TITLE_BAND`, `PLOT_TITLE_BAND`, `plot_frame_fault`, `chart_label`, `chart_label_at`, `chart_prefix`, `AxisTitle`, `AxisTitles`, `resolve_plot_title`, `resolve_axis_titles`, and `resolve_colour_label`. |
| `mark_frame.rs` | `mark_kind_clips` and `resolve_mark_clip`: a mark's own `clip`. |
| `density.rs` | `density_in_pixels`, `grid_defaults`, `curve_bins`, `density_groups`, `GRID_OPTION_KEYS` and `CURVE_OPTION_KEYS`: which density marks size their cells in pixels, and what each starts from. |
| `density_option.rs` | `density_option_takes`, `density_option_is_refused`, `held_option` and `idle_density_options`: the values a density's options take, and those its others leave with nothing to do. |
| `mark_style.rs` | `MarkStyle`, `NumberOrColumn`, `LineCap`, `LineJoin`, `BlendMode`, `Series`, and `paint_option_reads`: the opacity, stroke, dash, offset, curve and marker options every mark shares. |
| `placed.rs` | `PlacedPlot`, `PlacedConcatTitle`, `placed_concat_titles*`, `placed_plots*`, `PlacedInput`, `placed_inputs`, `collect_input_nodes`, `placed_input_nodes`, `collect_plot_nodes`, `PlacedLegend`, `placed_legends*`, `collect_legend_nodes`, `placed_legend_nodes`, `BelowLegend`, `below_legends*`, `PageLegend`, and `page_legends_with`. |
| `projection.rs` | `ResolvedProjection`, `resolve_projection`, `DEFAULT_GEOMETRY_COLUMN`, and `resolve_geometry_column`. |
| `projection_shape.rs` | `GeoShape`, `read_geojson`, `resolve_projection_domain`, `takes_parallels` and `resolve_projection_parallels`: what a map is fitted to and the parallels of a conic one. |
| `ramp_settings.rs` | `RampSettings`, `ColourMix`, `read_ramp_settings`, `ramp_setting` and `ramp_setting_needs`: what a plot writes for its colour, opacity and radius scales beside their ends and range. |
| `scale.rs` | `PlotAxis`, `ScaleType`, `PlotScales`, `StackOffset`, `STACK_OFFSET_KEY`, `resolve_plot_stack_offset`, `plot_scale_key`, `ScaleReading`, `PlotScaleReadings`, `read_plot_scales_in`, and `resolve_plot_scales*`. |
| `scale_settings.rs` | `ScaleSettings`, `read_scale_settings`, `ScaleCurve`, `PlotCurves`, `resolve_plot_curves_in`, `data_domains_in`, `positional_scale_setting`, and `scale_setting_needs`: what a plot writes for one scale, read by the scale's prefix. |
| `shape_words.rs` | `ArrowSweep`, `Curve`, `FrameEdge`, `Marker`, and `Symbol`: the words a file names an arrow's sweep, a curve, a frame edge, a marker or a dot's symbol by. |
| `tip.rs` | `READOUT_OPTION_KEYS`, `TIP_RADIUS`, `MarkReadout`, `MarkTip`, `TipFormat`, `mark_kind_reads_out` and `unread_tip_parts`: what a mark's `title`, `tip` and `channels` ask for. |

`crates/brightfield-spec/src/parse.rs` holds `LIFT_SURFACE_FIELDS`, `Format`, `ParseOutput`, `parse_spec`, `parse_spec_path`, `refuse_unframed_plots`, `REGIONS_KEY`, `REGIONS_OFF`, `is_regions_off`, `written_value_text`, value-lifting and version/JSON conversion helpers, `mod` and `pub use` re-exports keeping every public item at `brightfield_spec::parse`, and entry-point and lifting tests. Its four child modules under `crates/brightfield-spec/src/parse/` hold:

| Module | Holds |
| --- | --- |
| `serialise.rs` | `MERIDIAN_COLOR_RANGE_HEX`, `serialise_spec`, `serialise_value`, and the `Serialize` implementations and wrappers for `Spec`, `Meta`, data sources, params, values, components, and mark data. |
| `transforms.rs` | `AGGREGATE_CHANNEL_FIELDS`, positional bin-and-count histogram lifting (`BinnedHistogram`, `binned_histogram`), banded aggregates (`BandedAggregate`, `banded_aggregate`), ranked bar sorts (`MarkSort`, `mark_sort`), inline source column harvesting (`InlineColumns`, `inline_source_columns`), shadowed-colour detection (`ShadowedColour`, `shadowed_colour`), and mark option shape checks. |
| `walk.rs` | `Walker` and its `Value` to typed-AST traversal methods, plot/mark/interactor/input warning emission, and plot-attribute key tables and deferral checks. |
| `warnings.rs` | `ParseWarning`, `ChartRef`, and `Display` formatting for every parse warning. |

A channel's expression or transform has a module in two crates (`docs/channel-transforms.md`), and a density curve has its query in `brightfield-sql` too (`docs/density-marks.md`):

| Module | Holds |
| --- | --- |
| `crates/brightfield-spec/src/transform.rs` | `ComputedChannel`, `ChannelExpr`, `TransformCall`, `TransformName` and the list of transforms, their SQL, `channel_output`, `read_channel`, `takes_aggregate`, `draws_bin_span`, and the search of SQL text for aggregates and windows. |
| `crates/brightfield-sql/src/computed.rs` | The plans of a mark with a computed channel: row by row, or grouped. |
| `crates/brightfield-sql/src/readout_keys.rs` | `split_by_readout`: the columns a grouped mark's `title` and `channels` name, as group keys. |
| `crates/brightfield-sql/src/density_curve.rs` | `curve_plan`: the query of a `densityX` or `densityY` smoothed in pixels, its rows counted into cells for each group. |
| `crates/brightfield-sql/src/bins.rs` | A bin's low and high edges over numbers and dates, and which values a spec bins. |

## The protocol crate's grouping and filtering modules

In `crates/brightfield-protocol/src/`, three pure, deterministic modules (backed by `BTreeMap` and `BTreeSet` with no UI dependencies) stand beside `collapse.rs`'s three-layer folding pipeline (`docs/protocol-grouping-and-filtering.md`):

| Module | Holds |
| --- | --- |
| `stage.rs` | `ResolvedStage`, `KindBadge`, `PlumbingDrawer`, `GraphClassification`, `ClassificationInput`, and `classify_graph` (four-tier stage resolution via authored `stage:`, `arc::spec::default_stage_for_operator` with mid-pipeline vs terminal `parquet_export` refinement, SQL/structural rules, and synthetic artefact defaults; automatic kind badges; and outcome-first plumbing drawer detection). |
| `filter.rs` | `LineageDirection`, `FilterState`, `FilterSignals`, `FilterMatches`, `evaluate_filter`, and `step_matches_filter` (non-destructive search, stage/kind/warning filtering, and directed lineage BFS over the full uncollapsed graph projected onto `FoldedGraph`). |
| `path.rs` | `GraphPath`: the path through a chosen node or step (what feeds it and what it feeds), which nodes and edges it leaves out, and which edges a skipped step left dormant. |

## The protocol view's modules

`crates/brightfield-shell/src/protocol.rs` holds the module's doc comment, child `mod` declarations and `pub use` re-exports keeping every public item at `crate::protocol::*`, `fixed_steps`, the `ProtocolModel` struct with its core construction, layout and accessors, the `ProtocolDoc` struct with its drawn-record types and rail-graph/thin-spine/canvas presentation methods, pane IDs and `protocol_registry`, `ui_font` and `mono_font`, `host_on_device`, and cross-module canvas-key and offline-pipeline tests. Its eleven private child modules under `crates/brightfield-shell/src/protocol/` hold:

| Module | Holds |
| --- | --- |
| `bare_chart.rs` | `BareChart`, and what the navigator, Run log and Problems say over a chart opened with no Protocol behind it. |
| `canvas_pane.rs` | `CanvasPane`, `frame_selection`, and canvas hit testing (`node_rect`, `CanvasHit`, `inside`, `hit_test`). |
| `console_panes.rs` | The console bottom-dock panes: `StepsPane`, `LogPane`, and `QualityPane`. |
| `filter_bar.rs` | `FilterBarDrawn`, `SpineFilterDrawn`, the Graph canvas quick-chip filter header and contextual one-click lineage strip, and the compact Spine filter toggle and inline filter strip. |
| `inspector_pane.rs` | `InspectorPane`, `checks_and_measures_ui`, `inspector_body`, `field`, `kind_gloss`, `run_state_field`, and inspector drawing tests. |
| `load.rs` | `ProtocolInputs`, offline/arc/contract loading (`load_protocol_offline`, `load_protocol_through_arc`, `load_protocol_through_arc_with_typed`, `load_protocol_str`, `load_manifest`, `load_contract_str`), run adoption, stale-edit marking, and stale-edit loading tests. |
| `nav.rs` | Protocol key dispatch (`protocol_key_table`, verb constants, `PUT_COLUMN_VERBS`, `chord_letter`, `key_token`), keyboard navigation, drilling, folding (stages, groups, families, drawers, SQL CTEs), filtering, strict `Escape` unwind, yanking, `ProtocolModel::perform`, and navigation/fold tests. |
| `outline_pane.rs` | `OutlinePane`, `places_ui` and open-place types (`PlaceTab`, `PlaceDrawn`, `PlaceAsk`), `spine_list_ui`, `spine_thin_ui`, stage/group/drawer rows, `Compact`/`Expand all` fold-controls row, and `caption_font`. |
| `queries.rs` | `readers_in`, graph, table, chart, column, step-removal, inspector-fact, and header/title crumb queries on `ProtocolModel`, outline column chords, and the shelf column list (`show_column_list_card`). |
| `run_state.rs` | `Problem`, `check_message`, `run_header`, `format_step_line`, `EditOverlay`, `run_state_recorded`, status/gloss wording, `human_bytes`, `ProtocolModel` run/log/problem/status methods, and run-state tests. |
| `spine.rs` | `ModelJoins`, `PreviewedColumn`, `NodeView`, `SpineMarker`, `SpineRole`, `Spine`, `SpineRow` (with private `PlainSpineRow`), uniform left stage headers, merged 1:1 `(Step, Asset)` rows, plumbing drawers, lane geometry, `ProtocolModel` spine/outline builders, and file-row label tests. |

In `crates/brightfield-shell/src/protocol/spine.rs`, private `PlainSpineRow` groups the identity and display fields passed to `SpineRow::plain`, removing both `too_many_arguments` and `fn_params_excessive_bools` from its signature. In `crates/brightfield-shell/src/share_protocol.rs`, private `AttachTarget` groups the borrowed fields of a parsed `ATTACH` statement passed to `classify_attach`.

## The shell's app, pipeline and shelf modules

`crates/brightfield-shell/src/app.rs` holds the chart view's module doc comment, `mod` declarations and `pub use` re-exports, `ChartFault`, `Authored`, `ChartStash`, `ChartDoc`, `CanvasKey`, `ChartDoc` construction, lifecycle, layout, column facts, raster presentation, `ModuleHost`, and cross-module tests. Its eight child modules under `crates/brightfield-shell/src/app/` hold:

| Module | Holds |
| --- | --- |
| `controls.rs` | `CHART`, `CONTROLS`, `publish_item_ids`, `CHART_PANE`, `CONTROLS_SHARE`, `chart_registry`, `chart_registry_with`, `ControlsPane`, and `readable_clause`. |
| `editor.rs` | `Making`, `EditorDrawn`, `PendingWork`, step SQL, editor buffer/save bridges, typed SQL steps, step removal toggles, grid view recording, and grid cursor state. |
| `explorer_filter.rs` | The Columns tab's filter on the document: choosing a value or a range, publishing the filter as a contributor to the crossfilter selections, `rows_condition` and each filtered column's condition without its own filter. |
| `interact.rs` | `GRID_CONTRIBUTOR`, `conjunctive_selection_names`, live coordinator access, nearest/bin probing, crossfilter selection clauses, interaction dispatch, and interval drags. |
| `navigation.rs` | Continuous pan/zoom navigation, axis lock, dense-region polling, and parameter value updates. |
| `panes.rs` | `MIN_CHART_EXTENT`, `page_offset`, `plot_window_rect`, `HoverReadout`, `AxisRowValues`, `ShelfListState`, and per-frame drawn switch/chrome records (plus `GridSort` and `SortField` re-exports). |
| `save.rs` | `VERSION_REFUSED`, `NO_STORE`, `ChartSaveError`, `SaveText`, `SteppedBack`, `VersionShown`, `version_spec`, saving, canonical edit paths, and Versions panel cursor/step-back navigation. |
| `shelf_edit.rs` | `NAMED_CHARTS_REFUSAL`, worker-backed shelf page loading (`ShelfWorker`, `ShelfLoad`), shelf previews, shelf undo (`ShelfUndo`), expression/SQL column scanners, and plot/axis shelf editing. |
| `shelf_edit/change.rs` | Previewing, keeping and picturing an outcome of the Inspector's Change section (`preview_change`, `keep_change`, `changed_spec`). |

`crates/brightfield-shell/src/pipeline.rs` holds the pipeline module doc comment, `mod` declarations and `pub use` re-exports, `COMPOSITION_FILE_READS`, `GestureBinding`, `ParamControl`, `IntervalControl`, `Composed`, `RowCount`, `MarkFault`, one-shot composition entry points (`compose_spec`, `compose_spec_str`, `compose`, `compose_with`, and variants), `spec_data_files`, ghost/subset row-count helpers, control extractors, and cross-module tests. Its ten child modules under `crates/brightfield-shell/src/pipeline/` hold:

| Module | Holds |
| --- | --- |
| `compose.rs` | Automatic/resolved sampling, unsampled facts, active-mark filtering, `compose_from_results`, `ComposeInputs`, `PlotAxisSettings`, repeated-colour and crossed-format checks, and `inert_axis_instructions`. |
| `density_notes.rs` | `density_notes`: the notes on a density that only its rows tell, such as values drawn together. |
| `frame_shape.rs` | `FrameShape`: the titles, margins and shape a plot's own axis and frame settings give it. |
| `handles.rs` | `PlotHandle`, `AxisPart`, `AxisHit`, `HoverKind`, `HoverLayer`, `ShapeLayer`, dead shape-toggle diagnostics, and hover/shape layer extraction helpers. |
| `live.rs` | `LiveDashboard`, `UnsampledDashboard`, `PlotPlacement`, `hero_placements`, `ViewExtents`, `PlotPins`, `view_extent_of`, live re-querying, overlay inking, and committed-selection painting. |
| `ramp_notes.rs` | `inert_ramp_settings`: the notes for colour, opacity, radius and symbol scale settings nothing in the plot acts on. |
| `reshape.rs` | Spec geometry helpers that set a plot's declared width. |
| `scale_notes.rs` | `inert_scale_settings`, `inert_frame_settings` and `inert_facet_settings`: the notes for scale, axis, frame and small chart settings nothing in the plot acts on. |
| `highlight.rs` | `plot_highlight_style` and `mark_highlight`: which of a mark's rows a plot's `select: highlight` leaves lit, and the style for the rest. |
| `tips.rs` | `TipLayer`, `found`, `shape_tip` and `idle_readouts`: what a mark's `title`, `tip` and `channels` read out, and the notes for one that cannot. |

In `crates/brightfield-shell/src/pipeline.rs`, private `OneShot` groups what a page composed once is loaded and drawn with for `compose_with`.

In `crates/brightfield-shell/src/pipeline/compose.rs`, private `ComposeInputs` groups the read-only composition inputs shared by one-shot `compose_with` and `LiveDashboard::present` into `compose_from_results` (keeping `&mut PlotPins` and `&mut Option<Vec<RightBand>>` as explicit mutable parameters), and private `PlotAxisSettings` groups the five resolved per-plot axis instruction values checked by `inert_axis_instructions`.

`crates/brightfield-shell/src/shelf.rs` holds the shelf module doc comment, `mod` declarations and `pub use` re-exports, `Binding`, `ShelfChannels`, `BandDrawn`, `ShelfBand`, cell word painting, Shelf key-table helpers (`cell_key`, `enter_key`, `turn_list_key`, `undoes`, `UNDO`), and `paint_words_tests`. Its four child modules under `crates/brightfield-shell/src/shelf/` hold:

| Module | Holds |
| --- | --- |
| `card.rs` | `CARD_WIDTH`, `CARD_MIN_LIST_HEIGHT`, `CardPlacement` and `card_placement`, `floating_card_frame`, `CardDrawn`, and `ColumnList::show_card` / `show_card_with_dismiss` (the card every shelf cell's list is drawn as, hung from its cell). |
| `list.rs` | `ListColumn`, `ColumnListRequest`, `ListReport`, `ListTab`, `RowField`, `End`, `EndFields`, `ColumnList`, and its state, filtering, field-editing, and keyboard-handling methods. |
| `list_ui.rs` | Drawn list/tab/setting/scheme records, colour ramp strip layout and painting, hint constants, warning/past-ends painters, and `ColumnList`'s egui rendering (`show`, `show_marks`, `show_tabs`, `show_settings_or_set`, `show_foot`, `foot_sentence`). |
| `settings.rs` | `Ends`, `Number`, `ColourScaleWrite`, `RangeFacts`, `SettingKind`, `SettingValue`, `RowEdit`, `RowStep`, `SettingRow`, `ColourScaleFacts`, `FormatFacts`, `ChannelSettings`, format presets and parsers, and axis/colour row builders. |

`crates/brightfield-shell/src/legend.rs` holds `LegendSpec`, `LegendEntry`, which legend of a file governs a plot (`declare_legends`), the band at a plot's right and its width (`carve_right`, `right_legend_bands`, `RightBand`), the legend's name (`legend_name`), and the drawing of a legend at a plot's right, under it and in a box of its own (`draw_right_legends`, `draw_below_legends`, `draw_page_legends`). `docs/legends.md` says what they do. Its two child modules under `crates/brightfield-shell/src/legend/` hold:

| Module | Holds |
| --- | --- |
| `act.rs` | `LegendAct`, `LegendHeld`, `UNCHOSEN_OPACITY`, `CLICK_SLOP`, `dimmed`, `entry_click`, `RampScale`, `RampDrawn`, `ramp_fraction`, `ramp_span`, `ramp_brush`, and `ramp_click`: what a legend that names a selection publishes and reads back. |
| `channels.rs` | `SymbolEntry`, `LegendOptions`, `PlotLegend`, `PlotLegends`, `PageLegend`, `LegendPart`, `DrawnLegend`, `legend_ink`, `opacity_legend`, `symbol_legend`, `could_govern`, `declared_colour_legend`, `page_legends`, and `paint_symbol`: the opacity and symbol legends, a legend's own options, the legends of a plot with no marks, and what a drawn legend reports of where it stands. |

## Other parameter structs

- In `crates/brightfield-shell/src/capture.rs`, `WindowCapture` groups the boot payload, saved layout, theme mode, scale, logical size, destination path, and scripted events shared by `capture_png_at_with_layout`, `capture_png_prepared`, `capture_png_staged`, `capture_png_awaiting`, and private `capture_window`; `CaptureHost` groups the borrowed egui/wgpu context, renderer, device, queue, screen size, and scale shared by `run_ui_frames`, `finish_capture` and the clip in `clip.rs`, so it is `pub(crate)`.
- In `crates/brightfield-shell/src/data_grid.rs`, `TableOptions` groups the column-width policy, header style, reader-dragged widths, and cell cursor passed to `show_table_sized`.
- In `crates/brightfield-workbench/src/persist.rs`, `SavedLayout::remember` takes `Recent` directly in place of seven positional fields.
- In `crates/brightfield-sql/src/lower.rs`, private `HexbinInputs` groups the borrowed table, axis columns, bin width, plot dimensions, aggregate, and filter passed to `build_hexbin_plan`.
- In `crates/brightfield-bench/src/frames.rs`, `InteractionDrag` groups the drag gesture, brushed column, domain, selection, and contributor passed to `frames_interaction`.
- In `crates/brightfield-shell/src/filter_profiles.rs`, `FilterRequest` groups the source and its key, the ask, the file limit, the preview gate, whether to read at once, the moment of the ask and the window to wake, passed to `FilterProfiles::read`. In `crates/brightfield-shell/src/column_explorer/`, private `RowState` groups a closed row's open, examples and filtered flags passed to `draw_row`, and private `BodyArea` groups a card body's rect and clip passed to `draw_temporal`.

## What is left to split

To list the source files over 5,000 lines, run `find crates -path '*/src/*' -name '*.rs' -exec wc -l {} + | awk '$1 > 5000 && $2 != "total"' | sort -rn`; to list the attributes, `grep -rn 'allow(clippy::too_many_arguments)' crates/*/src`. Each file or function they name is still to split or to group.

## Not done in a split

- **No layout or form crate is adopted.** Whether one would cut hand-written code in the rails, toolbars and operation forms is a question for work that reshapes those functions; a move gives nothing to measure it against.
- **No tool for moving code or counting lines is kept in the repository.** The checks above are a method, and whoever makes a split writes what the method needs for that file.
