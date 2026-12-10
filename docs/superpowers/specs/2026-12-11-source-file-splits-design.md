# Splitting Brightfield's largest source files

## The problem

Ten source files are over 5,000 lines, measured at `54d1992d`:

| File | Lines |
| --- | --- |
| `crates/brightfield-shell/src/window.rs` | 34,338 |
| `crates/brightfield-render/src/mark.rs` | 12,667 |
| `crates/brightfield-shell/src/protocol.rs` | 11,160 |
| `crates/brightfield-engine/src/lib.rs` | 11,140 |
| `crates/brightfield-shell/src/app.rs` | 7,641 |
| `crates/brightfield-render/src/scale.rs` | 6,834 |
| `crates/brightfield-shell/src/shelf.rs` | 6,348 |
| `crates/brightfield-spec/src/layout.rs` | 6,004 |
| `crates/brightfield-shell/src/pipeline.rs` | 6,001 |
| `crates/brightfield-spec/src/parse.rs` | 5,859 |

There are also 58 `#[allow(clippy::too_many_arguments)]` attributes under `crates/*/src`, 24 of them in `window.rs`.

A file this size is slow to review, conflicts whenever two branches touch it, and costs a reader (a person or a coding agent) far more than the part they came for. `window.rs` is the worst case: one `impl MeridianApp` block runs for 22,000 lines and holds 723 methods, with a further 11,000 lines of types, constants and free functions around it. Nine modules already sit in `crates/brightfield-shell/src/window/`, so the way to split it is set and unfinished.

## Goals

1. No source file over 5,000 lines in `crates/*/src`, with `window.rs` reduced to the window's state, its construction and the items that every module shares.
2. Each file holds one concern a reader can name: a region of the window, a kind of mark, a stage of a pipeline.
3. No `#[allow(clippy::too_many_arguments)]` under `crates/*/src`. A function that took a long run of positional arguments takes a named parameter struct in their place.
4. Every pull request in the series preserves behaviour: no change to what the window draws, what a key does, what a file holds or what a public item is called.

## Non-goals

- Changing any behaviour, wording, layout, key or file format.
- Renaming public items or changing their paths. A moved public item is re-exported from the path it had.
- Breaking up long functions. `MeridianApp::draw` is 2,800 lines and moves whole; cutting it into per-region functions is separate work, because it changes code and not only where code lives.
- Adopting new layout or form crates. Whether a layout crate or a form crate would cut hand-written code in the rails, toolbars and operation forms is a question for the work that reshapes those functions, and adding a dependency needs its own ruling.
- Changing crate boundaries. Every split stays inside its crate.

## Stages

The work is a series of pull requests, one stage each, so each is reviewable as a move and merges before `main` drifts far under it. Stages touch different files and can be built in any order after the first.

| Stage | Files | Suppressions removed |
| --- | --- | --- |
| 1 (this branch) | `brightfield-shell/src/window.rs` | 24 |
| 2 | `brightfield-render/src/mark.rs` by mark kind, `scale.rs` by scale kind | 3 in `mark.rs`, 7 in `scene.rs` |
| 3 | `brightfield-engine/src/lib.rs` | 3 in `preview.rs` |
| 4 | `brightfield-shell/src/protocol.rs` | 1 there, 1 in `share_protocol.rs` |
| 5 | `brightfield-shell/src/app.rs`, `pipeline.rs`, `shelf.rs` | 5 in `pipeline.rs` |
| 6 | `brightfield-spec/src/layout.rs`, `parse.rs` | none |
| 7 | none split | the remaining 14, listed below |

An attribute that allows a second lint beside `too_many_arguments` (the one in `protocol.rs` also allows `fn_params_excessive_bools`) keeps the other lint when this one goes.

The remaining suppressions for stage 7 are `capture.rs` (7), `column_list.rs` (3), `data_grid.rs` (1), `brightfield-workbench/src/persist.rs` (1), `brightfield-sql/src/lower.rs` (1) and `brightfield-bench/src/frames.rs` (1), 14 in all.

## How a file is split

These rules hold for every stage.

**A move is a move.** An item's body, its doc comment and its attributes move unchanged. The only edits a move makes are: the `use` lines of the new file, the `mod` and `pub use` lines of the old one, a wider visibility where a sibling module now calls the item, and intra-doc links that no longer resolve. A commit that moves code changes nothing else, so `git diff --color-moved` shows it as moved.

**Visibility widens as little as it can.** A private item that a sibling module needs becomes `pub(super)`. Nothing becomes more public than `pub(crate)` because of a move, and an item that was `pub` stays reachable at its old path through a `pub use` in the file it left.

**Child modules of the file it came from.** `foo.rs` gains `foo/bar.rs`, declared `mod bar;` in `foo.rs`. A child module sees its parent's private items, so a struct's fields stay private to the family of modules and need no accessor.

**An `impl` block per module.** Rust lets a type's methods be written in several `impl` blocks across the modules of a crate. Each module opens `impl MeridianApp { ... }` over the methods of its concern. No trait and no wrapper type is added to carry them.

**Imports are named.** A new module names what it uses (`use super::{A, B};`), as the nine existing `window/` modules do. No `use super::*`.

**Each module opens with a `//!` comment** saying what part of the window (or pipeline, or mark) it holds, in the present tense, with no account of the move.

**Unit tests stay with what they test** when a test names one module's items, and stay in the parent's `mod tests` otherwise.

**Tests keyed to a file's path follow the code.** The tests that read source text (`token_discipline.rs`, `rail_entry_ids.rs`) walk every file under `src/`, so they read a new module without being told to. What a move can empty is an entry keyed by path: an allowlist's path suffix, or an assertion made about `"src/window.rs"` by name. Each such entry is made to hold for the modules the code moved to, so a rule that covered `window.rs` covers `window/*.rs`.

**A path in a comment or a doc follows the code.** A comment or `docs/` page that names a file and line of a split file is corrected to the item's new home, or to the item's name where a line number added nothing.

## Checking a move

Compiling is not enough to show a move changed nothing, so each moving commit is checked three ways:

1. **Line accounting.** A script compares the lines of the split file at the base commit with the lines of the file and its child modules now, ignoring `use`, `mod`, `impl` openers and visibility prefixes. Every other line must appear the same number of times on both sides. What it reports is read, and is either a doc-link or visibility edit the rules above allow, or a mistake.
2. **The compiler and the lints.** `cargo xtask ci --step fmt` and `--step clippy`, with no new `#[allow]`.
3. **The tests.** The crate's unit tests on each commit; the end-to-end tests of the region a task moved before its commit; and the whole `brightfield-shell` suite, end-to-end and pixel tests included (`cargo xtask ci --step <test step> --nightly`), before the pull request is called ready, because the pull-request gate leaves those to the nightly and this change touches every one of them.

Pixel baselines are not redrawn. A move that changes a pixel is a bug in the move.

## Parameter structs

A function carrying `#[allow(clippy::too_many_arguments)]` loses the attribute by taking a struct. The rules:

- The struct is named for what it carries (`SideListConfig`, `ChartRowSpec` are the existing examples in `window.rs`), is private to its module family, and borrows where the arguments were borrowed.
- Arguments that travel together through several functions share one struct. A struct is not made per function when two functions pass the same six things.
- `ui: &mut egui::Ui` and `&mut self` stay as arguments. A struct holding `&mut` borrows of several fields of `MeridianApp` is avoided where it would force the caller to restructure its borrows; in that case the function becomes a method or takes fewer things.
- Evaluation order at the call site is kept: struct fields are written in the order the arguments were, since an argument expression may have an effect.
- These changes are separate commits from the moves.

## Stage 1: `window.rs`

`window.rs` keeps the module's doc comment, the `MeridianApp` struct, `new`, `with_layout`, `headless`, `assemble`, `documents_changed`, the accessors every module uses, the `mod` and `pub use` lines, and the tests that span modules. The target is under 5,000 lines for `window.rs` and under 3,500 for any module, with `frame.rs` (the one `draw` function) the known exception to neither.

Planned modules under `crates/brightfield-shell/src/window/`, beside the nine there now:

| Module | Holds |
| --- | --- |
| `boot.rs` | `Boot`, `Surface`, `CanvasHolds`, `DisplayFit` and the window-size functions |
| `notices.rs` | the refusal and diagnostic notices (`say_*`, `raise_refused`, `Refused`) |
| `grants.rs` | the Protocols-folder question and the folder grants |
| `rails.rs` | the navigator and inspector rails: widths, collapse, sections, their rects |
| `frame.rs` | `MeridianApp::draw` |
| `keys.rs` | key tokens and bindings, and the window's key handlers |
| `ribbon.rs` | the ribbon's verbs, reasons and row |
| `places.rs` | the places above the spine and the title band's place field |
| `shelf_host.rs` | the shelf's keys, binding and band in the window |
| `situation.rs` | what the window tells the command registry, and the column verbs |
| `overlay.rs` | `Overlay`, its sheets, the palettes and quick open |
| `typed.rs` | typed steps and statements, keeping a draft |
| `closing.rs` | leaving, the close question and waiting for runs |
| `title_band.rs` | the title band, its run, tabs and activity |
| `status.rs` | the status band |
| `apply.rs` | `apply`, the verb dispatch, and removing a step |
| `start.rs` | the starts: gallery Protocols, links, archives and downloads |
| `open.rs` | opening files and Protocols, the open queue and the worker open |
| `sources.rs` | the sources browser, New Protocol and adding sources |
| `preferences.rs` | preferences, telemetry, the default-app question, moving and renaming Protocols |
| `model_pane.rs` | the model document and its pane |
| `save.rs` | saving a Protocol, a chart, a picture and rows, and Share |
| `panel_tiles.rs` | a dashboard's tiles and their files |
| `run.rs` | starting, following and landing a run |
| `trust.rs` | restricted and untrusted Protocols |
| `front_door.rs` | the front door: its sections, rows, cards and words |
| `canvas_panes.rs` | the canvas's panes, headers and split |
| `columns_pane.rs` | the list and charts column views |
| `grid_pane.rs` | the grid pane, the unheld grid and the header switches |

The builder may merge two of these or cut one in two where the code says so, and records each such call.

## Calls made on the owner's behalf

1. **One pull request per stage, this branch being stage 1 only.** The whole programme in one pull request would move over 100,000 lines, could not be reviewed as a diff, and would conflict with nearly every branch open while it was built. `window.rs` is three times the size of the next file and is where parallel work collides most.
2. **`draw` moves whole and is not decomposed here.** Cutting a 2,800-line function into parts changes code, so it is not a move, and is left as its own piece of work.
3. **The layout and form crates are not evaluated on this branch.** A move gives nothing to measure them against; the evaluation belongs with the work that reshapes the rails and forms, and adopting either needs a ruling.
4. **Named imports, not `use super::*`,** following the existing `window/` modules, at the cost of longer `use` lists.
5. **The move tooling is not committed.** The line-accounting script is a throwaway for this series and stays out of the repository.
6. **The moved comments are not rewritten.** A comment that moves keeps its words; only a path or link that the move broke is corrected.
