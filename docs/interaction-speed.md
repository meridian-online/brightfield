# What makes an interaction fast

Brightfield pushes interaction down into the database: dragging a brush, moving a
slider or zooming a plot becomes a predicate and a re-query, not a filter over
data held in the client. What crosses into memory is the query's answer rather
than the table — and how large that answer is depends on the mark. An
aggregating mark returns its bins; a row-level mark returns a row per drawn
point, which at ten million rows is the whole column set. The `Arrow held`
column of
[`benchmarks/results/2026-12-28-apple-m5-max.md`](../benchmarks/results/2026-12-28-apple-m5-max.md)
has both figures; that file is the prose summary of the same run the table below
is read from.

On top of that sits **pre-aggregation**. The first time you interact with a plot
that summarises its data, brightfield builds a small summary table — a *cube* —
keyed on the thing you are changing. Every later gesture reads the cube instead
of the source. The cube is usually thousands of rows where the source is
millions, which is where the speed comes from.

**The honest version of the claim is that interaction cost stops tracking row
count *when a cube can be built*.** It is worth knowing when that is, because the
difference is large and it is a property of your chart rather than of your
machine.

## When you get a cube

**The mark has to summarise.** A density plot, a binned density, a histogram, a
heatmap or a bar chart all reduce many rows to few marks — so there is something
to pre-compute. A raw scatter does not: every row is its own dot, and a summary
of "every row, individually" is the data again.

A raster, heatmap, contour or density mark whose file sizes its cells in pixels
(`pixelSize`, `bandwidth` and the like, `docs/density-marks.md`) is queried afresh
on each change. Its rows are shared among cells by where they fall inside one,
which a summary does not keep.

**The thing you are changing has to have bounded distinct values.** The cube is
keyed on the column your gesture moves. If that column has forty distinct values,
the cube has forty slots per bin. If it has one distinct value per row, the cube
has as many rows as the source and buys nothing.

## Measured

Ten million rows, on an Apple M5 Max, median with the 95th percentile beside it.
Every cell below is read from
[`benchmarks/results/2026-12-28-apple-m5-max.json`](../benchmarks/results/2026-12-28-apple-m5-max.json),
which carries the methodology beside the numbers.
`scripts/check-measured-figures.py` reads that record on every pull request and
fails if this table disagrees with it: a wrong digit, a row it cannot resolve to
a benchmark scenario, a cube column claiming what the run's own counters do not,
or a row count or machine in the sentence above that the record does not carry.
It holds the table's row set too, so deleting the `raw scatter, two views` row —
the row-level half of the comparison — fails there rather than leaving this page
claiming only the fast half. And it reads every `benchmarks/results/*.md` and
`*.json` path written on this page, in prose or as a link target, and fails if
one is missing or names a different run from that record. When the cited record
carries `sampled_brush_ratios`, it also pins the one-sentence ten-million-row
sampled-brush ratio and query/compose split claim here and in
`benchmarks/README.md`. The rest of the prose here it does not check.

| chart | gesture | with a cube | without |
|---|---|---|---|
| binned density | zoom | **0.6 ms** (0.6) | 23.8 ms (25.4) |
| density | zoom | **1.4 ms** (1.6) | 25.9 ms (27.3) |
| density | brush | **1.8 ms** (2.0) | 26.2 ms (27.8) |
| binned density | brush | **0.7 ms** (0.9) | 25.6 ms (29.4) |
| raw scatter, two views | zoom | *no cube possible* | 178.2 ms (190.9) |

On the sampled raw-scatter path (`crossfilter-dots`), a ten-million-row brush is 12.6x the 100,000-row median and 6.3x the 1,000,000-row median (against the 10x bound), split into 139.4 ms DuckDB query and 4.2 ms compose (settled zoom: 160.6 ms DuckDB query and 5.0 ms compose).

Both columns are measured in the same run, so the comparison is not confounded
by how busy the machine was on a given day.

The first gesture on a plot pays a one-time cost to build the cube — it shows up
as an outlier, not in the median. Every gesture after it reads the cube.

## When you do not get one, and what to do

**A raw scatter at scale.** Nothing can be pre-computed, so the cost is the
query plus drawing the points. If you are working with millions of rows, a binned
density says the same thing about shape and stays fast — and above roughly a
hundred thousand drawn points brightfield will draw a sample and
say so in the plot, because a picture that silently omits most of its data
is worse than a slow one.

**A near-unique filter column.** Filtering on something like a raw timestamp or
an ID gives a cube the size of the data. Rounding or binning that column first —
to a day, to a bucket — restores the speed, because it is the distinct count that
matters rather than the row count.

**A brush or slider moved while a zoom is held.** Today that combination falls
back to querying the source directly. It returns exactly the right answer; it is
just not accelerated. This is a known gap rather than a design decision.

**A region selected by clicking it.** A region's clause is a set of grid cells over the plot's two columns, and no cube is built for it, so the plots that follow it query the source directly. That one is a design decision: a click is one query, not a stream of them, and its answer is exact.

**A choropleth over a table of rows.** Grouping a row-level join by its geometry text copies and hashes every polygon per row: measured in DuckDB over a million rows and 177 country shapes of roughly 4.5 KB under a brush-like filter, grouping by the geometry text took 47 ms while grouping by country code first and attaching the shapes afterwards took 3 ms. When a Protocol's model declares the relationship between a joined table and its table of shapes, Brightfield lowers an aggregating `geo` layer to the aggregate-then-attach query over a table holding each row's matched code (kept within three times a plain `GROUP BY` by [`crates/brightfield-engine/tests/geo_key_timing.rs`](../crates/brightfield-engine/tests/geo_key_timing.rs), measured at 1.1 to 1.4 times in release against roughly 8 times when the join was a view that re-matched rows on every brush). Because the recorded country join stores each row's code without `geom`, only a reader that reads the model relationship can draw the data layer; a standalone table that carries `geom` directly still lowers to the portable `GROUP BY geom` path and pays the slower cost. See [`docs/maps.md`](maps.md).

## What is never traded

None of this changes what a query returns. A cube is a substitution the engine
makes only when it can prove the result is identical — it is matched against the
exact query that would otherwise run, and anything that does not match falls
through to the direct path. The failure mode of pre-aggregation here is a slow
answer rather than a wrong one, and
[`crates/brightfield-engine/tests/preagg_oracle.rs`](../crates/brightfield-engine/tests/preagg_oracle.rs)
is what holds that: it runs each substitution and the query it replaces against
DuckDB and compares the two answers.
