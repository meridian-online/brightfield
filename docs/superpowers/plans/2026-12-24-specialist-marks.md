# The specialist marks: plan

Spec: `docs/superpowers/specs/2026-12-24-specialist-marks-design.md`. One `cargo` build at a time. Each task writes its failing test first, runs `cargo xtask ci --step fmt` and `--step clippy` before its commit and `--step comment-citations` after, and waits for its reviews.

Order: 1 before all. 2 to 7 stand on 1 and not on each other. 8 is last. No existing pixel baseline moves in any task.

The common marks work changes the shared paint code while this runs. Before task 8, `main` is merged in; if that work has landed, these marks draw through its paint, curves and markers, and its census lists their options.

## Task 1: names, options and the reference

- `hexagon`, `rasterTile` and `spike` are known names. A name becomes Implemented in the task that draws it.
- `ChannelMap` carries one `SpecialistOptions`, each `$param` read through its value.
- The shelf leaves these kinds out of what it offers.
- Tests that use any of these 17 marks (`voronoi`, `denseLine` and `waffleY` among them) as the mark that is not drawn move to `rule`, a name the vocabulary holds and Mosaic's published format does not, so the "cannot draw this" paths stay covered: `vocab.rs`, `parse.rs` and `unconsumed_mark_options.rs`, `mark.rs`, `lower.rs` and `emit.rs`, the engine's `execute.rs` and `reactive.rs`, the conformance crate, and the shell's `load_diagnostics`, `export_cli` and `protocol_panels`.
- The Observable Plot script and its reference files.

Check: `cargo nextest run -p brightfield-spec -p brightfield-render -p brightfield-sql -p brightfield-engine -p brightfield-conformance`, and `cargo nextest run -p brightfield-shell --test shell load_diagnostics:: shelf_mark_list:: export_cli:: protocol_panels::`, again after task 4.

## Task 2: the Delaunay family

- `delaunay.rs` (triangulation, clipped cells, hull) and `mark/delaunay.rs`.

Check: `cargo nextest run -p brightfield-render delaunay`, against the reference paths, with collinear, coincident, single and empty inputs.

## Task 3: vectors, spikes and hexagons

Check: `cargo nextest run -p brightfield-render vector hexagon`.

## Task 4: waffles

- `BarLowerer`, stacking, band axes and the zero baseline cover `waffleX` and `waffleY`; `mark/waffle.rs`.

Check: `cargo nextest run -p brightfield-render waffle` and `-p brightfield-sql waffle`.

## Task 5: `denseLine` and `rasterTile`

Check: `cargo nextest run -p brightfield-sql -p brightfield-engine line_density raster_tile`; the rows equal those of Mosaic's own SQL.

## Task 6: `sphere` and `graticule`

- A plot that holds a `graticule` mark strokes the 10 degree lines alone, and each label at the frame's edges sits on one of them; one that does not keeps its automatic grid.

Check: `cargo nextest run -p brightfield-render sphere graticule`, under each projection drawn.

## Task 7: images

- `mark/image.rs`; the shell's worker, limits, trust rule and note.

Check: `cargo nextest run -p brightfield-render image` and an end-to-end test in `brightfield-shell` against a local server, including a slow picture that arrives, an oversized one, a missing one, and a server that accepts and then sends nothing: the export finishes and counts that picture as left out.

## Task 8: examples, docs and the gate

- The published examples that use these marks; pixel baselines (`--test gpu --test-threads 1`).
- An example under `examples/`, a `docs/` page with its line in `CLAUDE.md`, `docs/source-layout.md`, a changelog entry, `DEVIATIONS.md` regenerated, this plan and the spec removed.
- `cargo xtask gate <pr>`: the whole gate, tens of minutes.
