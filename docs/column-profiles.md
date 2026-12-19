# Column profiles of any table

The window's session holds one table: the one the data file opened as. Its columns are profiled when the file opens, and the dashboard's tiles and the grid's column header band read that profile. A table that a later step makes, such as a filter or a limit recorded through arc, has no profile until something asks for one. This note says how such a table is profiled, and what the inspector says about it.

## What is measured

A numeric column's moments are its mean, median, p5, both quartiles, p95, sample deviation, skew, exact distinct count, bounds and counted shape. The five quantiles come from one `quantile_cont(col, [0.05, 0.25, 0.5, 0.75, 0.95])` term, which keeps one buffer of the column's values rather than five, and interpolates as DuckDB's median does, so 1 to 100 gives 5.95, 25.75, 50.5, 75.25 and 95.05. The chrome spec asks for the "upper quantile", which is not a defined term; this reads it as the upper quartile.

Skew is DuckDB's `skewness` over the column's finite values below 1e100 in size. Unguarded, `skewness` throws on a NaN, an infinity or a value whose cube overflows, and since every column shares one query, one such column would fail the profile of the whole table. A constant column, or one with two or fewer finite values, has no skew.

A date, time or timestamp column carries five quantiles instead (`quantile_disc`), rendered by DuckDB, so a reader sees a date that is in the column rather than an interpolated one, together with finite epoch-microsecond bounds (`min_us` and `max_us`; microseconds since midnight for `TIME` and `TIMETZ`, excluding `infinity` and out-of-range dates). In the follow-up pass each non-constant temporal column also receives a 24-bin equal-width histogram (`TemporalDistribution`) over `min_us..=max_us`; a constant finite temporal column fills bin 0 directly from the aggregate pass with exact distinct count 1, and an all-infinite or all-null temporal column leaves `distribution` as `None`. The quantile terms, numeric and temporal, hold their column's values in memory for the query, unlike the other terms, whose state is fixed in size.

A text, boolean or categorical column selects up to 10 candidate values from `approx_top_k(col, 10)` in the aggregate pass (read directly as an Arrow `VARCHAR[]` list so special characters survive losslessly with no JSON extension), and counts those candidates exactly in the streaming follow-up pass (`ColumnProfile::top_values`). An exact count over every distinct string does not scale: on ten million unique strings a full count held 5.2 GB and `mode` 924 MB, against bounded state for tracking 10 candidates per column. Asking for 10 candidates lets DuckDB track roughly 30 candidates in Pass 2 so any value over about a thirtieth of the rows is retained; Pass 3 then counts those up-to-10 candidates exactly, orders `top_values` descending by count and ascending by value on ties, and derives `ColumnProfile::top` from the leading entry.

Everything fits within three passes per 64-column chunk (`SCANS_PER_SOURCE = 3`): `DESCRIBE`, one aggregate `SELECT`, and one streaming `unnest`/`GROUP BY` follow-up pass emitting at most one entry per column (combining numeric distributions, temporal 24-bin histograms, exact counts for Pass-2 top-10 categorical candidates, and low-cardinality exact distinct re-checks without CTE materialisation).

When a semantic type source rides the aggregate pass (`FinetypeBundle`), Pass 2 projects a deterministic per-row `UBIGINT` sample key onto its `FROM` subquery without introducing a window operator, and collects up to 100 non-empty values per column alongside the count of distinct row keys in that sample (`FinetypeBundle::sample_sql`). Base tables and unreshaped materialised tables without a user column named `rowid` hash DuckDB's built-in `rowid` (`sample_rowid_key_sql`), giving every row a unique position-based key that stays parallel and frequency-faithful even when rows repeat; views without `rowid` (and tables with a user `rowid` column) hash the whole row (`sample_row_hash_key_sql`), keeping Pass 2 parallel across DuckDB worker threads while `FinetypeBundle::read_and_check_with_context` falls back to DuckDB's bounded seeded `USING SAMPLE reservoir(100 ROWS) REPEATABLE (...)` (capped at `RESERVOIR_FALLBACK_LIMIT` non-empty rows) only when the sampled row-key count itself indicates duplicate-row collapse rather than skewed values on distinct rows. `FinetypeBundle` then classifies each column's ordered sample through `finetype_profile(v, header ORDER BY ord)` over an inline `VALUES` relation (adding no table scans) before running the bounded `finetype_validate_text` check.

Distinct counts are clamped to `non_null.min(row_count)` and paired with `ColumnProfile::distinct_approximate`. They are exact (`distinct_approximate == false`) wherever chart eligibility or value-bar thresholds depend on them: numeric columns carry `count(DISTINCT)` from the aggregate pass, columns with at most one non-null row and constant finite temporal columns need no re-check, and non-numeric columns whose clamped `approx_count_distinct` estimate is at or below `EXACT_DISTINCT_CEILING` (128, covering the `> 1` floor, the 60-value category ceiling and the 64-value bar limit) are re-checked exactly in the follow-up pass. Wider non-numeric columns keep their clamped approximate estimate (`distinct_approximate == true`) so high-cardinality text columns do not build large hash tables.

For numeric columns inspected on a transformed axis (`RebinScale::Log` or `RebinScale::Symlog`), `Session::rebin_numeric_column` runs an on-demand single-column DuckDB query returning 24 equal-width transformed-space bin counts and 25 data-space bin edges (`NumericRebin`), validating any optional `where_sql` through `gate_condition` and reporting `excluded_non_positive` rows omitted under `Log`.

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
