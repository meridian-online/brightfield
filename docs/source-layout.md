# Source layout

No source file under `crates/*/src` is meant to pass 5,000 lines, and no function there is meant to carry `#[allow(clippy::too_many_arguments)]`. This doc says how a file that has grown past that is split, how a split is checked, where the window's code lives now that `window.rs` is a family of modules, and which files and attributes are still over the line. Read it before splitting a source file, adding a module under `crates/brightfield-shell/src/window/`, moving code between the window's modules, or giving a function a parameter struct.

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
- **A doc link is written for the module its comment sits in.** The `doc` step refuses a link that does not resolve, private items included. A name the moved code uses is imported, and its links still resolve. A name only a comment mentions is not imported (the import would be unused), so its link carries its path: `crate::app::ChartFault`, or `super::Name` for an item of the parent. Links through `Self::` and `MeridianApp::` need no change.
- **A split stays inside its crate.** Crate boundaries are a separate question from file size.

## Parameter structs

A function that would need `#[allow(clippy::too_many_arguments)]` takes a struct in place of the run of positional arguments, because a call of nine positional arguments does not say which is which and the lint is right about it.

- **The struct is named for what it carries** (`SideListConfig`, `ChartRowSpec`, `PaneContext`), is private to its module family, and borrows where the arguments were borrowed.
- **Arguments that travel together share one struct.** A struct is not made per function when two functions pass the same six things.
- **`ui: &mut egui::Ui` and `&mut self` stay as arguments.** A struct holding `&mut` borrows of several fields of `MeridianApp` is avoided where it would force the caller to restructure its borrows; such a function becomes a method or takes fewer things.
- **Evaluation order at the call site is kept.** Struct fields are written in the order the arguments were, since an argument expression may have an effect.
- **An attribute that allows a second lint keeps it.** Where one `#[allow]` names `too_many_arguments` beside another lint, only `too_many_arguments` goes.
- **A parameter struct is its own commit,** apart from any move, because it changes code and a move does not.

## Checking a move

Compiling does not show that a move changed nothing, so a moving commit is checked three ways.

1. **Line accounting.** The lines of the split file at the commit the work started from are compared with the lines of the file and its child modules now, leaving out `use` lines, `mod` lines, `impl` openers and visibility prefixes, and joining a signature that a wider visibility made rustfmt wrap. Every other line must appear the same number of times on both sides. What differs is read, and is either a doc-link path or a `//!` header the rules above allow, or a mistake. When `main` changes the file while the split is open, the same count is made of `main`'s change: each line it adds is in the family once more than before, and each line it removes once fewer.
2. **The compiler and the lints.** `cargo check` over all targets, then `cargo xtask ci --step fmt`, `--step clippy` and `--step doc`, with no new `#[allow]`.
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
| `chart_choice.rs` | Chart over any table or view: which chart a node opens, the Which chart sheet and New chart. |
| `chart_rename_sheet.rs` | Rename chart: the name field over the chart on the canvas and what follows the new name. |
| `closing.rs` | Leaving the Protocol the window holds: where the window is going, the close question and its answers, and the close that waits for runs to land. |
| `column_profiles.rs` | Column profiles: a table's columns as the inspector and the grid's header band read them, and the worker read behind each. |
| `columns_pane.rs` | The grid's column views: the list and charts layouts, the list beside the rows on a wide pane, and the same views over a step's preview. |
| `downloaded_assets_state.rs` | The window's state and background jobs for the Downloaded assets sheet. |
| `draft_chart.rs` | A new chart as a draft: opening it on the suggestion four-square under a live shelf, and putting back the chart it stood in for. |
| `draft_save.rs` | Save writing a draft chart or dashboard to its own file in the Protocol's folder. |
| `export.rs` | Exporting: a chart's picture copied or saved, and a table's rows saved as a spreadsheet or CSV. |
| `frame.rs` | One frame of the window: `MeridianApp::draw`, with the tab strip set before it renders and read back after. |
| `front_door.rs` | The front door: what the window draws while nothing is open, its Datasets cards, its Protocols section and its navigator body. |
| `grants.rs` | The folders the window asks for: the Protocols-folder question and the folder grants an open, a move or the sources browser needs. |
| `grid_pane.rs` | The grid pane: a table's grid on the canvas, the grid of a node the window does not hold, the header's switches of layout and scale, and a selection kept as a filter. |
| `keys.rs` | The window's keys: keystroke tokens read as egui keys, the bindings of the navigation, grid and Versions families, and the handlers that take a command's key. |
| `menus.rs` | The menu bar: its rows read against what the window holds, and the commands chosen from a menu. |
| `model_pane.rs` | The model pane of an own-files Protocol: its document and spine, its keys and actions, its rows in the grid, and its drawing. |
| `node_move.rs` | The window moving to the node in focus: that node's rows opened in the chart document's session and the held table changed in place. |
| `notices.rs` | The window's standing notices: the banners over a chart's load, over a Protocol folder that could not be read, and over paths the system refused. |
| `open.rs` | Opening files and Protocols: a data file, a folder, a workbook or a database, a saved Protocol's open on the window's thread or a worker, a reload, and the banners a failed open leaves. |
| `operation_host.rs` | The window's side of an operation: starting it, reading it as it is made, keeping it, dropping it, and saying what it needs. |
| `overlay.rs` | The overlay slot: the one overlay over the workspace, its sheets and their words, the command palettes, the node jump and quick open. |
| `panel_tiles.rs` | A dashboard's panel tiles: opening a tile over the grid and going back, saving the open panel, and reading the panels again after a reload or a run. |
| `places.rs` | The places above the spine and the title band's place fields: their keys, verbs and tabs, and the Protocol's name and Location fields. |
| `preferences.rs` | Preferences and what the sheet reaches: choosing the Protocols folder, the default-app question, and usage telemetry. |
| `preview_run.rs` | A node no run has reached running on its own as a preview, one at a time, and the move that completes when it lands. |
| `protocol_folder.rs` | The folder of the Protocol the window holds: renaming the Protocol or moving its folder, and what the window says when the folder is gone. |
| `rails.rs` | The navigator rail, the inspector rail and the console: their widths and collapse, the inspector's sections, and the extents a rail declares. |
| `recents.rs` | Recents bookkeeping: the id a document is remembered under, and putting an own-files Protocol at the head of the list. |
| `ribbon.rs` | The ribbon in the window: its keys and verbs, the commands its selected tab lists, its command row, and the sentence a greyed command or refused key says. |
| `run.rs` | Running a Protocol: what Run writes and starts, the runs the window waits on, the run state, and landing a finished run. |
| `save.rs` | Saving: what Cmd+S saves, the unsaved work recorded through arc as steps, and taking on the Protocol the folder holds once written. |
| `share.rs` | Share: its menu, the Save a copy to share dialog, and the Protocol archive it saves. |
| `shelf_host.rs` | The chart's shelf in the window: its band under the hero's header, its keys, its list and the Outline's chips. |
| `situation.rs` | What the window tells the command registry, and the commands the inspector's Column section lists for a selected column, retyping it and choosing its format among them. |
| `sources.rs` | The open Protocol's sources: the sources browser, New Protocol, adding files and folders as sources, and selecting a source on the spine. |
| `start.rs` | The window's starts: the way back to the front door, the shipped starting points, a start fetched on a worker, and a Protocol archive from a link or from this Mac. |
| `status.rs` | The status band: its leading line, its entries, the command it teaches after a pointer use, and its trailing count. |
| `title_band.rs` | The title band: the mark that goes home and opens the menus, the ribbon's tabs, the activity area, Run and Share. |
| `trust.rs` | Restricted and untrusted Protocols: opening one restricted, the band over its canvas, trusting it or a folder above it, and taking trust away. |
| `typed.rs` | Statements typed on the chart palette's statement form: what a statement is read against, its rows in the grid, and keeping it as a step. |

Code for a region goes in that region's module. What a verb does once its key or request arrives lives with the region it acts on, and `keys.rs` holds only the handler that takes the key. A concern with no module here gets one of its own, by the rules above, before `window.rs` or a neighbour grows to hold it.

## The one long function

`MeridianApp::draw` lives whole in `frame.rs`. At about 2,900 lines it is the one long function left in the family, and the reason `frame.rs` is allowed past the 3,500-line limit of the other modules. Cutting it into a function per region changes code, so it is not a move and is not done as part of a split.

## What is left to split

Nine source files are over 5,000 lines:

| File | Lines |
| --- | --- |
| `crates/brightfield-render/src/mark.rs` | 12,667 |
| `crates/brightfield-shell/src/protocol.rs` | 11,160 |
| `crates/brightfield-engine/src/lib.rs` | 11,140 |
| `crates/brightfield-shell/src/app.rs` | 7,641 |
| `crates/brightfield-render/src/scale.rs` | 6,834 |
| `crates/brightfield-shell/src/shelf.rs` | 6,348 |
| `crates/brightfield-spec/src/layout.rs` | 6,004 |
| `crates/brightfield-shell/src/pipeline.rs` | 6,001 |
| `crates/brightfield-spec/src/parse.rs` | 5,859 |

Each splits along the concern its items already group by: `mark.rs` by kind of mark, `scale.rs` by kind of scale, the rest by stage or region.

34 `#[allow(clippy::too_many_arguments)]` attributes remain under `crates/*/src`, none of them in the window's family:

| File | Attributes |
| --- | --- |
| `crates/brightfield-render/src/scene.rs` | 7 |
| `crates/brightfield-shell/src/capture.rs` | 7 |
| `crates/brightfield-shell/src/pipeline.rs` | 5 |
| `crates/brightfield-engine/src/preview.rs` | 3 |
| `crates/brightfield-render/src/mark.rs` | 3 |
| `crates/brightfield-shell/src/column_list.rs` | 3 |
| `crates/brightfield-bench/src/frames.rs` | 1 |
| `crates/brightfield-shell/src/data_grid.rs` | 1 |
| `crates/brightfield-shell/src/protocol.rs` | 1 |
| `crates/brightfield-shell/src/share_protocol.rs` | 1 |
| `crates/brightfield-sql/src/lower.rs` | 1 |
| `crates/brightfield-workbench/src/persist.rs` | 1 |

The one in `protocol.rs` also allows `fn_params_excessive_bools`, which stays when `too_many_arguments` goes.

## Not done in a split

- **No layout or form crate is adopted.** Whether one would cut hand-written code in the rails, toolbars and operation forms is a question for work that reshapes those functions; a move gives nothing to measure it against.
- **No tool for moving code or counting lines is kept in the repository.** The checks above are a method, and whoever makes a split writes what the method needs for that file.
