# Expressions and transforms on any channel: plan

Spec: `docs/superpowers/specs/2026-12-24-channel-expressions-and-transforms-design.md`. Tasks run in order; one `cargo` build runs at a time. Each task writes its failing test first, runs `cargo xtask ci --step fmt` and `--step clippy` before its commit and `--step comment-citations` after, and waits for its reviews.

Dependencies: 1 before all; 2 before 3, 4, 6 and 7; 4 before 6 and 7; 5 after 1; 8 last.

## Task 1: the typed form (`brightfield-spec`)

- New `src/transform.rs`: `ChannelExpr`, `TransformName` (48 names: the 56 Mosaic lists less the eight time units, which only a frame takes), `WindowFrame`, arity checks, `aggregates()`, `has_window()`, `params()`, `to_sql()`.
- `SpecValue::Transform`, lifted in `parse/walk.rs` after the existing lifts refuse; round-trips in `parse/serialise.rs`.
- `channel_output(mark, channel)`.
- Param subscriptions in `analysis.rs` read `Transform`, and `Bin` and `Aggregate`, which are skipped today.
- `{ avg: { sql: ... } }` on `fill` or `r` stops lowering as a row count.
- Warnings: a computed channel keeps its warning until Task 4 draws it, so no commit goes quiet over a blank chart; a malformed transform gains one, in the words `docs/copy-standard.md` asks for.

Check: `cargo nextest run -p brightfield-spec` passes. Seconds after the first build.

## Task 2: rows and groups in SQL (`brightfield-sql`), and the oracle

- `QueryPlan::Compute` in `ir.rs`, `render.rs`, `emit.rs`, `cube.rs` and `navigation_filter_pass.rs`.
- Computed channels ahead of each lowerer, the grouped query, and any aggregate on bars and binned rects.
- `interpolate_params` skips quoted identifiers and comments; column params are identifiers.
- `tests/data/mosaic_transforms.json`, its generator, and `tests/mosaic_transform_oracle.rs` in `brightfield-engine`. It holds the `normalize.yaml` expression and `sum(v) OVER (ORDER BY d)`, each giving a row for each source row, and a grouped mark and a filter over text that says `source.`.
- The oracle lists the cases that need a DuckDB extension (`centroid*`, `geojson` and the sketches) and leaves them out of the offline run. Task 6 runs them in tests of their own, with the extension installed, and they must pass there.

Check: `cargo nextest run -p brightfield-sql` and `cargo nextest run -p brightfield-engine --test mosaic_transform_oracle` pass; the golden SQL corpus is unchanged for charts that drew before. About a minute.

## Task 3: bins

- `step`, `minstep`, `nice`, `offset` and `interval`, with `interval: number` over a date column and `interval: date` as cases of their own; bins off a rect; date bins, with the engine telling the lowerer which operands are dates.

Check: the oracle's bin cases and `--test bin_count_oracle` pass.

## Task 4: drawing (`brightfield-render`)

- A computed channel stops warning.
- `ChannelMap::from_mark` reads `channel_output`; bands for computed categories; column types a transform can return (`Float32`, `HUGEINT`, unsigned, the other timestamp units); titles, legends and tile notes print the label.

Check: `cargo nextest run -p brightfield-render` passes, and no pixel baseline moves.

## Task 5: selection options

- `empty`, `cross` and `include` in `compile_selection`, the coordinator and the reactive graph; the cycle error.

Check: a test per option that runs the emitted SQL, including `include` through two selections.

## Task 6: engine reads

- Facts, nearest row, rows and navigation over computed columns; `spatial` and `datasketches` loaded when a transform needs them, and the managed edition's refusal.

Check: `cargo nextest run -p brightfield-engine` passes; `centroid`, `geojson` and sketch cases run where the network tests run.

## Task 7: the window (`brightfield-shell`)

- Brush, click, committed band, highlight, hover, axis titles, legend and shelf over a computed channel. `plain_field` and `axis_column` in `regions.rs`.

Check: new end-to-end tests over a `{ sql: }` x, a `dateMonth` x, a `median` y and a windowed y, plus the suites the change touches: `cargo nextest run -p brightfield-shell --test shell <file>::`, and `--test gpu` with `--test-threads 1`. Several minutes.

## Task 8: docs and the gate

- A `docs/` page on channel expressions with its line in `CLAUDE.md`, a changelog entry, `deviations.yaml` reviewed, and this plan and the spec removed.
- `cargo xtask gate <pr>`: the whole gate, tens of minutes.
