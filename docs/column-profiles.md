# Column profiles of any table

The window's session holds one table: the one the data file opened as. Its columns are profiled when the file opens, and the dashboard's tiles and the grid's column header band read that profile. A table that a later step makes, such as a filter or a limit recorded through arc, has no profile until something asks for one. This note says how such a table is profiled, and what the inspector says about it.

## What is measured

A numeric column's moments are its mean, median, p5, both quartiles, p95, sample deviation, skew, exact distinct count, bounds and counted shape. The five quantiles come from one `quantile_cont(col, [0.05, 0.25, 0.5, 0.75, 0.95])` term, which keeps one buffer of the column's values rather than five, and interpolates as DuckDB's median does, so 1 to 100 gives 5.95, 25.75, 50.5, 75.25 and 95.05. The chrome spec asks for the "upper quantile", which is not a defined term; this reads it as the upper quartile.

Skew is DuckDB's `skewness` over the column's finite values below 1e100 in size. Unguarded, `skewness` throws on a NaN, an infinity or a value whose cube overflows, and since every column shares one query, one such column would fail the profile of the whole table. A constant column, or one with two or fewer finite values, has no skew.

A date, time or timestamp column carries five quantiles instead (`quantile_disc`), rendered by DuckDB, so a reader sees a date that is in the column rather than an interpolated one. The quantile terms, numeric and temporal, hold their column's values in memory for the query, unlike the other terms, whose state is fixed in size.

A text column carries its most frequent value, from `approx_top_k(col, 10)[1]`, without a count. An exact most frequent value needs a count per distinct value: on ten million unique strings that held 5.2 GB, and `mode` 924 MB, against 30 MB for this form. Asking for ten candidates and keeping the first holds a value over about a thirtieth of the rows; asking for one would hold only a value over a third of them. Where no value leads, it names one of the leaders, so a reader weighs it against the distinct count.

Everything here rides the one aggregate query the profile already issues, so a column costs no second scan.

Distinct counts are exact wherever chart eligibility or value-bar thresholds depend on them: numeric columns carry `count(DISTINCT)` from that first aggregate pass, columns with at most one non-null row have exact distinct count equal to their non-null count, and non-numeric columns whose `approx_count_distinct` estimate is at or below `EXACT_DISTINCT_CEILING` (128, covering the `> 1` floor, the 60-value category ceiling and the 64-value bar limit) are re-checked with exact `count(DISTINCT)` in the follow-up pass alongside numeric distributions, reading the source once via a materialised CTE when both run so total scans stay within `SCANS_PER_SOURCE` (3). Wider non-numeric columns keep their approximate estimate so high-cardinality text columns do not build large hash tables.

The profile pass (`Profiler` in `brightfield-engine`) runs on any DuckDB connection. A session profiles its own views through it, labelled by its type source and counted by its scan tally. A preview profiles a step's table on its own connection through the same pass (`preview_profile_stoppable`), so the two cannot drift apart in what they measure.

## How columns are ordered

The grid's columns can be ordered by a field: index, name, valid share, median or range (`column_order` in `brightfield-shell`). What is kept is the field and its direction (`GridSort` in the workbench's layout file), not the rule, so a change to the rule reorders a saved layout without migrating it.

- Index ascending is the source order; a second click on a heading reverses it, and a click on a new heading starts ascending.
- Median and range group columns by kind: numbers, then dates and timestamps, then times of day, then text. Within a kind a number sorts by its median or its minimum, a date or time by its rendered quantile or minimum, and a text column by its most frequent value. Times of day are their own kind because "12:30:00" and "2020-01-01" compared as text interleave.
- A descending sort reverses both the kinds and the order within each. A column with no value for the field (an all-null column, a NaN median, a table of no rows for the valid share) stays last in both directions, and ties keep the source order in both, since the sort is stable over a reversed comparison rather than a reversed list.

## How a step's table is read

The read is a preview's. The data file is loaded on a fresh in-memory connection, the steps that make the table are run on it, and the table is profiled there. It is held to the preview's size, memory and time limits, and nothing reaches the window's session. A refusal comes back in the same words a preview page's would: the deadline, the stop, or running out of memory.

No type source rides the preview, so a step table's column has no semantic label. Its "finetype" line shows its storage type until the type source can be asked on a preview connection.

The window keeps up to eight profiles (`ColumnProfiles`), each against the table's name, the content hash the run record gives it, the steps it is made through, and the path, modified time and length of each file it reads, as a preview page is kept. A run that changes the table changes its hash, an edit to one of its steps changes the steps, and another data file opened in the window or the same one rewritten changes the files, so each reads the table again. A read that ran out of time is said to have, and is read again on the next fresh ask: the canvas coming to the table again, or a caller asking for it by name. The inspector's own asks on each frame it draws the table are not fresh, so a table whose profile keeps running out of time is not read again behind the reader's back. A refusal that asking again cannot change, such as DuckDB rejecting a statement, is kept.

## What the inspector says

When the canvas holds a table a later step makes, the inspector describes that table. It shows the table's name; the step that makes it, with its kind and its state in the steps sheet's words (`not run` until a run records it); and its columns.

- The step and state come from the table's own node in the Protocol's model, not from the spine's selection, and not from the load.
- The inspector asks for the columns as it draws the table, and the window starts the read only then. A table on the canvas with the inspector shut, or its Column section closed, is not read.
- A read the inspector started is stopped when the canvas moves off the table, so the grid's own reads of the next table do not wait behind it. The preview gate runs one read at a time.
- While the columns are being read, the inspector says "Reading the columns of *table*…" rather than drawing an empty list.

The column's full sections (what it is, its values and what can be done with it) are drawn on top of this profile by a later change.
