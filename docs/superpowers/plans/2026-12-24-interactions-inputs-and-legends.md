# Interactions, inputs and legends: plan

Spec: `docs/superpowers/specs/2026-12-24-interactions-inputs-and-legends-design.md`. One `cargo` build runs at a time. Each task writes its failing test first, runs `cargo xtask ci --step fmt` and `--step clippy` before its commit and `--step comment-citations` after, and waits for its reviews. A name becomes Implemented only in the task that makes it work in the window.

## Four pull requests

| Pull request | Tasks | Starts |
|---|---|---|
| Clicks, hovers and regions | 1, 2, 3, 4 | now |
| Pan and zoom | 5 | when the first has merged |
| Inputs | 6, 7 | when the first has merged |
| Legends | 8 | when the first has merged |

The last three do not depend on each other. Each pull request does its own share of Task 9. A name still waiting for a later one stays Unimplemented and is still reported. Two are marked as working today and are not: `input: menu`, which is never drawn, and `as` on a colour legend, which cannot be clicked. They stay as they are until the Inputs and Legends pull requests, so no pull request leaves a file worse off than `main` does, and each can merge alone.

Within the first: 1 before 2, and 2 before 3 and 4. Within the third: 6 before 7.

## Task 1: contributors, clauses and undeclared selections (`brightfield-spec`, `brightfield-sql`, `brightfield-engine`, `brightfield-conformance`, `brightfield-shell`)

- A contributor's name says which interactor it is and what it spares, and one function reads it, for `compile_selection` and `preagg.rs`.
- `PointSet`, `Match`, `ListContains`.
- `toggleZ` and `toggleColor` are known names in `vocab.rs`.
- One lookup for a selection by name, giving `intersect` for an undeclared one. It replaces `as_bound_selection_default` and the reads of `spec.params` at both `filterBy` gates in `emit.rs` and in `preagg.rs`. `InteractorBindingMissing` stays, for an interaction whose `as:` names a selection that nothing declares or reads. The blocks in `chart_kinds.rs` and `dashboard.rs` still declare `sel`, because it must be `crossfilter`, and a test holds that.
- `check_filter_by_ref` accepts an undeclared name and still refuses a plain value; `filterby_mark_missing_param` and `filterby_input_missing_param` change with it.
- `conjunctive_selection_names` in the shell also returns the undeclared names a `filterBy` reads. A test holds that a grid `where` narrows such a chart.
- The readout's clause for two brushes on one undeclared selection is the clause in the SQL.
- A test brushes `overview-detail.yaml`, which has no `params:`: the detail's rows narrow, and come back on clear.

Check: `cargo nextest run -p brightfield-spec -p brightfield-sql -p brightfield-engine -p brightfield-conformance`, then `-p brightfield-shell --lib` for `chart_kinds` and `live`, `--test shell` for `predicate_readout::` and `keep_brush_as_filter::`, and `--test gpu --test-threads 1` for `data_grid::`. The golden SQL does not change. A few minutes after the first build.

## Task 2: several interactors in a plot, and picking

- `gestures: Vec<_>`; an interactor's mark is the nearest one before it.
- `brightfield-render/src/pick.rs`; an interaction reads the columns a mark's rows already hold, and passes over a grouped mark that does not hold its column.

Check: `cargo nextest run -p brightfield-render`, and a window test where two `toggleY` in one plot both hold.

## Task 3: `toggle`, `toggleColor`, `toggleZ`

- Element hit in place of the band slot; `peers`; Shift and Command; clearing. `toggleX` and `toggleY` move to the same path.

Check: `cargo nextest run -p brightfield-shell --test shell declared_toggle::`.

## Task 4: `nearest`, `nearestX`, `nearestY`, `region`

- Selections and plain params; cleared on leaving, except a param; `region`'s `brush` style.
- `InteractorBindingNonSelection` is not raised for a nearest pick bound to a param.

Check: `--test shell declared_nearest::` and `declared_region::`.

## Task 5: pan and zoom

- Six names, `x`, `y`, `xfield`, `yfield`; linked plots; **Reset view**.

Check: `--test shell declared_pan_zoom::`, with the existing navigation tests.

## Task 6: `menu` and `slider`

- `input` read before `select` in `parse/walk.rs`, here and not earlier, because it gives a slider its place on the page.
- Models in `brightfield-model`, drawn on the page from `brightfield-shell/src/inputs/`; every option.

Check: `cargo nextest run -p brightfield-model`; `--test shell page_inputs::` and `interval_slider::`.

## Task 7: `search` and `table`

Check: `--test shell page_search::` and `page_table::`.

## Task 8: legends

- `as` on each legend, creating an undeclared selection as an interaction's does, with `collect_as_names` reading it so a `filterBy` on that name is accepted; `opacity` and `symbol`; every option. Names pinned under `colorDomain: Fixed`, on fill and on stroke, with a window test on a filled plot and on a line plot that their own legends filter: the other entries stay, dimmed, and a second can be added with Shift. The symbol shapes and scale settings come from the marks work when it has merged. If it has not, this task reads the two domains and draws the shapes itself, and the later branch keeps one copy.

Check: `--test shell declared_legend::`, and `--test gpu --test-threads 1` for new baselines. No existing baseline moves.

## Task 9: examples, docs and the gate, in each pull request

- The walk over every published file, which starts in the first pull request with a list of temporary allowances. Each is a warning kind with the names or the file it covers, and the pull request that removes it: `Unimplemented` for the pan and zoom names (Pan and zoom); `Unimplemented` for `search` and `table`, and for `interval` in `athlete-height`, whose slider is read as an interaction until Task 6 (Inputs); `Unimplemented` for `opacity` and `symbol`, and `LegendBindingNonCrossfilter` in `legends` and `wind-map` (Legends). The list is checked against what `parse_spec` and `analyse_spec` report for each file. A legend inside a plot, as in `weather`, raises no binding warning today, so the walk cannot see it and Task 8's window test must. An allowance nothing uses fails the walk, so none outlives its cause. The last to merge leaves only the limits the spec keeps. An example under `examples/`.
- A `docs/` page with its line in `CLAUDE.md`; `docs/source-layout.md`; `deviations.yaml` and `DEVIATIONS.md`; a changelog entry. What a pull request builds moves from the spec into the docs page; the last to merge removes the spec and this plan.
- `cargo xtask gate <pr>`: the whole gate, tens of minutes.
