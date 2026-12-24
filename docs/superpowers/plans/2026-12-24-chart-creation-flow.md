# Making any chart by pointing and clicking: plan

Spec: `docs/superpowers/specs/2026-12-24-chart-creation-flow-design.md`. Seven tasks, each a pull request that works on its own.

Order: 1, 3, 4, 5, 2, 6, 7, one at a time. Task 1 comes before all. Task 5's pictures that add a step need 3. Task 2 needs the record of which settings are read, the first task of the common marks work. Task 6 needs SQL on any channel, anchored text marks, and the comparison with Mosaic's own output. Task 7 needs the same text marks and comparison, and `rectX`.

The spec and this plan stay on the branch `make-every-mosaic-chart-by-pointing-and-clicking`, which is not merged. Each task is built on a branch of its own from `main`, and folds the part of the spec it builds into `docs/`.

Every task: the failing test first; `cargo xtask ci --step fmt` and `--step clippy` before each commit, `--step comment-citations` after; the end-to-end files the change touches before a push; then `cargo xtask gate <pr>` and a closed branch review. Each updates the doc it changes and adds a `changelog.d/` entry. A new test file is declared in `tests/shell.rs`, or in `tests/gpu.rs` when it opens a GPU device.

## Task 1: click a part, see what it could become

- `crates/brightfield-shell/src/outcomes.rs`, with no window code: `Part` (marks, x, y, legend, title, space), `Outcome` (id, parts, label, search words, Mosaic's words, what it asks for), `outcomes(plot, profiles, part)`, and `edits(outcome, value)` returning `Vec<ChartEdit>`. Only outcomes the window can draw today: sort, summary, orientation, number format, start at zero, fit to the data, grid, colour by, fold the rest into Other in the scale, legend place, tick count, tick format, titles, size, opacity, mark, and a target line. The target line asks for a value and writes a `ruleY` or `ruleX` over one literal row with `ChartEdit::InsertMark`; it is offered where the axis it crosses holds numbers or dates. Where the shelf already writes an edit, the outcome calls the shelf's own function in `shelf_edit.rs`, so there is one way to write each.
- `chart_item.rs`: a press on a part asks for it. A press that a mark's own selection takes is still the selection's, and it opens the section as well. Each part takes focus, and Enter opens it.
- `inspector.rs`: `Section::Change`, after Operation and before Column. `sections_for` gives it for a chart that takes edits. `shelf_open_axis` in `window/shelf_host.rs` opens this section where it opened the shelf's list.
- `change_pane.rs`: the search box, the outcomes with their pictures, and a field where one asks for a value.
- Pictures: a worker on the four-square's pattern, one request at a time with the newest winning, over the rows the page already holds.
- Preview and keep go through one new pair on `ChartDoc`, `preview_edits` and `keep_edits`, beside the shelf's own. A keep is one entry on the shelf's undo stack, so Step back and Save need nothing new.

Checks: unit tests apply every outcome to every kind of chart it says it fits, and each must draw, save, reopen equal and undo to the same text. `tests/change_part.rs` drives four prototype tasks (show which is biggest, match a picture, fix crowded labels, show a target) by pointer and by keyboard. A bench over a million rows records the time to open the section and to draw its pictures; the frame that opens it does no query. `cargo nextest run -p brightfield-shell outcomes` takes seconds after a build; the end-to-end files take a few minutes.

## Task 2: every other setting

- `brightfield-spec/build.rs` writes, for each mark option, plot setting and legend option: its name, the first sentence of its description, and its allowed values.
- `settings_parts.rs`: `part_of(name)`, total over the schema.
- `ChartEdit::SetLegendOption` and `RemoveLegendOption`, with their writers in `brightfield-protocol`'s `chart_text`.
- A row's control comes from its allowed values: a switch, a list or a field. A setting not read is greyed with its reason, from the common marks work's record.
- `SetPlotAttribute` refuses keys that would change an axis title. The Change section loads a new page for those, as the shelf's title row does.
- One search over outcomes and settings.

Check: `every_schema_name_is_reachable_from_a_part_and_from_search` fails when any one name is taken out.

## Task 3: outcomes that add a step

- An outcome may name an operation and its arguments. `operation_ui`'s preview gives its rows; nothing is written before Save.
- `ChartDoc` holds the waiting step with its chart edits as one exploratory move, beside the shelf's undo, so a draft and a saved chart hold it the same way. `ChartDraft::wrote` stays for the country map alone.
- The spine's dashed row comes from `pending_spine_steps` in `window/frame.rs`, which reads the exploratory moves. `ChartDoc::pending_steps` in `app/save.rs` is a separate list, which keeps the step in Versions when the window closes without a Save; the step joins both.
- Step back takes the move. A waiting step that no chart reads is not listed. Save writes the step, then the chart.
- Outcomes: one line for each column (unpivot), the top five and the rest as Other, clear zeros, leave zeros out.
- The country map's steps are drawn dashed until Save. How it writes them stays.

Checks: on a new chart and on a saved chart opened again, a picked outcome's step has a dashed row before Save, one Step back removes the row and the chart's change together, and Save writes the step and then the chart. A hash of every file in the Protocol's folder is the same before a pick and after a pick that is not saved. The two prototype tasks for comparing columns and closed days pass. `tests/choropleth_pick.rs` and `tests/non_blocking_exploration.rs` still pass.

## Task 4: what a step lost

- `step_loss.rs`: one value for a step, being rows left out, values not converted, not counted yet, could not be counted, held with a reason, or nothing to say. The spine's row, the drawer's row and the Step section all read it.
- Filters: counts from the run, and the rows by a query when asked. A missing condition counts as left out.
- Typed sources: the total from `<table>__failed`, in the same words as the badge and the pill.
- Layout steps set to clear values: a count over the step's input, on a worker, kept against the run.
- No query while the Protocol is restricted, or while its trust has been withdrawn and a draft holds it on the canvas.
- The Reads line links to the step. A repair is offered as an edit of the step.

Checks: a fixture for each row of the spec's table, one source row that fails in two columns, a layout column with a default, a Protocol run outside the window, and a restricted one. The missing month task passes.

## Task 5: starting a chart

- The four-square becomes the first four of one list. "More charts" scrolls the rest, drawn as they come into view.
- The words box searches labels and plain words. The list ends with every mark and its reason, from `offer_marks`.
- A picture that needs a step says which.

Check: the count-by-group and compare-columns tasks pass from an empty chart, by pointer and by keyboard.

## Task 6: two measures

- `ChartEdit` gains putting a plot under another and taking it away. A saved chart may hold two stacked plots over one table.
- `second_axis.rs` writes the form in the spec and reads it back. A file that departs from the form is ordinary marks.
- Data past the fixed ends is said, with "Fit both axes again".

Checks: the show-both task passes three ways. The comparison with Mosaic draws each file, and fails when Mosaic cannot run.

## Task 7: notes and shading

- Outcomes that write literal rows for `text`, `rectX` and `ruleX` marks, at the value clicked. A note is a part of its own.
- Shading is offered where a line has a run of zero or missing values.
- What is left of the spec, its rulings and their reasons, goes into `docs/`.

Checks: a note keeps its place when the chart is resized, sorted and filtered. The closed-days task passes with a gap and shading together. The comparison with Mosaic draws each file.
