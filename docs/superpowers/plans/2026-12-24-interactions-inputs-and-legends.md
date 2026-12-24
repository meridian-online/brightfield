# Interactions, inputs and legends: plan

Spec: `docs/superpowers/specs/2026-12-24-interactions-inputs-and-legends-design.md`. One `cargo` build runs at a time. Each task writes its failing test first, runs `cargo xtask ci --step fmt` and `--step clippy` before its commit and `--step comment-citations` after, and waits for its reviews. A name becomes Implemented only in the task that makes it work in the window.

Dependencies: 1 before all; 2 before 3, 4, 5 and 8; 6 before 7; 9 last. 5, 6 and 8 do not depend on each other.

## Task 1: contributors and clauses (`brightfield-spec`, `brightfield-sql`, `brightfield-engine`)

- A contributor's name says which interactor it is and what it spares, and one function reads it, for `compile_selection` and `preagg.rs`.
- `PointSet`, `Match`, `ListContains`.
- `toggleZ` and `toggleColor` are known names in `vocab.rs`.

Check: `cargo nextest run -p brightfield-spec -p brightfield-sql -p brightfield-engine`. The golden SQL does not change. About a minute after the first build.

## Task 2: several interactors in a plot, and picking

- `gestures: Vec<_>`; an interactor's mark is the nearest one before it.
- `brightfield-render/src/pick.rs`; columns only an interactor names are projected.

Check: `cargo nextest run -p brightfield-render`, and a window test where two `toggleY` in one plot both hold.

## Task 3: `toggle`, `toggleColor`, `toggleZ`

- Element hit in place of the band slot; `peers`; Shift and Command; clearing. `toggleX` and `toggleY` move to the same path.

Check: `cargo nextest run -p brightfield-shell --test shell declared_toggle::`.

## Task 4: `nearest`, `nearestX`, `nearestY`, `region`

- Selections and plain params; cleared on leaving, except a param; `region`'s `brush` style.
- An `as` naming an undeclared selection creates it: `InteractorBindingMissing` is no longer raised, and its test in `analysis.rs` changes with it. `InteractorBindingNonSelection` is not raised for a nearest pick bound to a param.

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

- `as` on each legend; `opacity` and `symbol`; every option. Names pinned under `colorDomain: Fixed`, on fill and on stroke, with a window test on a filled plot and on a line plot that their own legends filter: the other entries stay, dimmed, and a second can be added with Shift. The symbol shapes and scale settings come from the marks work when it has merged. If it has not, this task reads the two domains and draws the shapes itself, and the later branch keeps one copy.

Check: `--test shell declared_legend::`, and `--test gpu --test-threads 1` for new baselines. No existing baseline moves.

## Task 9: examples, docs and the gate

- The walk over every published file; an example under `examples/`.
- A `docs/` page with its line in `CLAUDE.md`; `docs/source-layout.md`; `deviations.yaml` and `DEVIATIONS.md`; a changelog entry; this plan and the spec removed.
- `cargo xtask gate <pr>`: the whole gate, tens of minutes.
