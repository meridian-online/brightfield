# Expressions and transforms on any channel

Any mark channel Brightfield draws takes a SQL expression or any transform in Mosaic's published spec, and drawing, filtering, brushing, hover, pre-aggregation and the chart shelf all work over it.

The reference is `uwdata/mosaic` at `17bdd86` (vgplot spec 0.36.0): `packages/vgplot/spec/src/spec/Transform.ts` for the names, `packages/mosaic/sql/src/functions` for the SQL, `packages/vgplot/plot/src/marks/Mark.js` for grouping, and `packages/mosaic/core/src/Selection.ts` for selections.

## Goals

- **Expressions.** `{ sql: ..., label: ... }` on any drawn channel. `$param` inside it is a value and `$$param` is a column named by the param. A struct's field is read as `{ sql: '"category"."name"' }`; the plain string `category.name` stays one column of that name.
- **Column transforms.** `bin` with `interval`, `step`, `steps`, `minstep`, `nice` and `offset`; `column`; `dateMonth`, `dateMonthDay`, `dateDay`; `centroid`, `centroidX`, `centroidY`, `geojson`; `hllEstimate`, `cpcEstimate`, `kllQuantile`.
- **Aggregates.** `argmax`, `argmin`, `avg`, `count`, `covariance`, `covarPop`, `first`, `geomean`, `last`, `max`, `median`, `min`, `mode`, `product`, `quantile`, `stddev`, `stddevPop`, `sum`, `variance`, `varPop`, `hllSketch`, `hllUnion`, `cpcSketch`, `cpcUnion`, `kllSketch`, with `distinct`.
- **Windows.** `row_number`, `rank`, `dense_rank`, `percent_rank`, `cume_dist`, `ntile`, `lag`, `lead`, `first_value`, `last_value`, `nth_value`, and any aggregate with `orderby`, `partitionby`, `rows`, `range`, `groups` or `exclude`. A frame may be a `$param` and may hold intervals (`{ days: 15 }`).
- **Nesting.** A transform's argument, `orderby` and `partitionby` each take a column, a param, an expression or another transform.
- **Selections.** `empty`, `cross` and `include`.

Done when, for each transform name above, a test runs Mosaic's own SQL and Brightfield's over the same DuckDB table and the rows are equal.

## Non-goals

- Drawing marks or mark options Brightfield does not draw today. A transform on an option no renderer reads keeps that option's existing warning.
- Offering the new transforms on the chart shelf. The shelf shows them, keeps them and never rewrites them by accident; how an analyst makes one is a design of its own.
- `{ agg: ... }`. Mosaic declares the type and its parser never reads it.
- Refreshing the vendored example specs.

## Design

### One typed form

`brightfield-spec` gains `transform.rs`:

- `ChannelExpr` is a column, a literal, a param, a param naming a column, an expression (spans and params), or a call.
- A call is a `TransformName`, its arguments, and `distinct`, `orderby`, `partitionby` and a frame.
- `SpecValue::Transform(Box<ChannelExpr>)` holds it on a channel. It serialises back to the map the file wrote, label included.

The parser lifts a map on a mark channel when it holds `sql` or a published transform name. The existing lifted forms (`Aggregate`, `Bin`, `Sort`) stay for the shapes they serve now, so the SQL and pictures of today's charts do not move; anything they refuse becomes a `Transform` instead of an ignored object. A map that names a transform and is malformed (`argmax` with one argument) is reported by name and not computed.

A call knows three things about itself, by walking its tree: whether it aggregates, whether it holds a window, and which params it reads. Text in `{ sql: }` is searched for calls to the aggregate functions Mosaic lists. A name inside quotes, a comment or a subquery does not count, so `Close / (SELECT max(Close) ...)` is worked out row by row. A call followed by `OVER` is a window and not an aggregate of a group. `sum(v)` aggregates. This is the rule of `isAggregateExpression` in `packages/mosaic/sql/src/visit/visitors.ts`, except that Mosaic ignores all text after a subquery opens and Brightfield ignores the subquery alone.

The count: 12 column transforms, 25 aggregates and 11 windows, 48 names. Mosaic's list holds 56, the other eight being the time units a window frame takes.

### One name for a computed channel

`channel_output(mark, channel)` in `brightfield-spec` is the only place that says what column a channel is read from, and what a person is shown for it. It returns:

- `column`: the source column for a plain channel, and `__bf_ch_<channel>` for a computed one. A reserved name cannot collide with a source column, and does not change when a param does.
- `label`: the `label:` when written, else the expression's own text, else the transform in words the shelf already uses ("wind, average").

The renderer, the engine's facts, hover, navigation, axis titles, legends and the shelf each ask it. Matches on `SpecValue` elsewhere that answer the same question are replaced by it. An expression inside a `bin` takes a reserved name too, which ends a fault where a `$param` inside the expression rewrote the output column's name.

### SQL

- **Row by row.** When no channel aggregates, the plan gains `QueryPlan::Compute`: `SELECT source.*, <expr> AS "__bf_ch_x" FROM <input> AS source`. The alias is `source` because Mosaic's is, and published specs write `source.Symbol`. An expression is also written into a grouped query, a selection's `WHERE` and an extent's subquery; each names its relation `source` when a text in it says `source.`, and keeps the alias it has today otherwise, so the SQL of charts drawn now does not move. The mark's lowerer then sees a plain column. A lowerer that measures an extent with its own subquery reads the computed relation, not the bare table.
- **Grouped.** When any channel aggregates, the query is Mosaic's `markQuery`: every channel that does not aggregate is a group key, written in place, and every one that does is an aggregate. Keys are written in place rather than computed beneath, because a window over an aggregate must match the group key's text (`sum(sum(v)) OVER (ORDER BY make_date(...))`). Bars keep their sort, limit and band order; binned rects take any aggregate as their measure and keep their stacking for `count` and `sum`.
- **Selections.** A selection narrows rows beneath `Compute` and beneath a `GROUP BY`, so a window covers the rows the selection keeps, as in Mosaic. A pan or zoom extent stays above a window, which would otherwise change as the reader pans.
- **Bins.** `binSpec` takes `step`, `minstep`, `nice` and `offset`. There are three cases. `interval: number` cuts numbers, over a date column too, where the number is the time in milliseconds. A named unit, such as `month`, uses `time_bucket` with `step` as the count of units. `interval: date`, or no interval over a date column, picks the unit from Mosaic's table of 17 steps, written as a `CASE` over the span. `interval: number` over a date column and a written `interval: date` follow Mosaic's documentation: its code passes those two words on as time units, which DuckDB refuses, so their expected rows are worked out by hand. Every other bin, a date bin with no interval included, is compared with Mosaic's SQL. The engine describes a binned operand once per load to learn whether it is a date, and passes that to the lowerer as it passes geometry keys now.
- **Params.** Interpolation skips double-quoted identifiers and comments, as the tokeniser does. `{ column: $p }` and `$$p` are written as a quoted identifier. A param inside a transform re-runs the mark.

### Selection options

- **`empty: true`**: a selection with no clause selects nothing. A filtered mark is empty and a highlight dims each row.
- **`cross`**: any resolution leaves out the clause its own plot made. `crossfilter` is `intersect` with `cross: true`, and `cross: false` on a `crossfilter` is ignored, as in Mosaic.
- **`include`**: a clause added to an included selection is relayed to the one that includes it, in chains too. A cycle is a spec error naming both selections.

### Interaction

- **Brush and click.** A channel computed row by row publishes its expression as the clause, with params written in at the time of the query; the views it filters re-run when that param moves. A channel that aggregates or holds a window publishes nothing, since it has no value for one row. That is the rule aggregates follow today.
- **Hover.** Reads the computed columns through the same `Compute`, and prints `label`.
- **Pre-aggregation.** `count`, `sum`, `avg`, `min`, `max` over an expression decompose as they do over a column. The variance family, covariances, `geomean`, `product`, `argmax` and `argmin` stay on the direct query, as do medians, quantiles, sketches, `distinct` and windows: right, and slower.
- **Highlight.** Only `count` and `sum` have a part to draw; other aggregates are not dimmed, as now.
- **Shelf.** A computed cell shows its label. Editing another cell leaves it as written, and choosing a column in its own cell replaces it, which undo reverses.

### Extensions

`centroid*` and `geojson` load `spatial`, as a spatial source does. The sketch transforms load `datasketches` from DuckDB's community repository, only when a spec uses one and only under a network policy that allows an install. The managed edition may not download code: there a chart that uses a sketch says so and does not draw.

## Calls made on Hugh's behalf

1. **Size.** The work was suggested as a small change and is run as a project, because the parent issue asks for a spec and a plan.
2. **Reserved output names, not Mosaic's.** Mosaic names a computed column after its channel (`x`), which would hide a source column called `x` from filters and hover. No reader sees the reserved name.
3. **Existing lifted forms stay.** Folding `Aggregate` and `Bin` into the new form would be tidier and would move the SQL of each chart already drawn.
4. **Slow, correct pre-aggregation** for aggregates beyond the five that decompose now.
5. **Sketches install a community extension** on first use in the full edition.
6. **Sketches do not run in the managed edition.** Proposed as a named exception, for Hugh to confirm.

## Testing

The reference SQL is generated by running Mosaic's packages, checked in as `crates/brightfield-engine/tests/data/mosaic_transforms.json` with the script that made it. One test runs each case's SQL and Brightfield's over the same table and compares the rows. It also fails when a published transform name has no case. The two bin intervals above have no SQL of Mosaic's to run, so their hand-worked rows are in `crates/brightfield-engine/tests/computed_channels.rs`. Interaction, hover, shelf and rendering each have tests of their own on a computed channel.
