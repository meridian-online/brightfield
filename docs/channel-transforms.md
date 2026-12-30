# Expressions, transforms and selections

Any mark channel Brightfield draws takes a SQL expression or a transform from Mosaic's published spec, and drawing, filtering, brushing, hover, pre-aggregation and the chart shelf work over it as they do over a column. This page says how a computed channel is read, what SQL it becomes, what each part of the window does with one, and the rulings behind them.

The reference is `uwdata/mosaic` at `17bdd86` (vgplot spec 0.36.0).

## What a channel takes

- **Expressions.** `{ sql: ..., label: ... }`. `$param` inside it is a value (a param written `{ date: }` is an instant), and `$$param` is a column the param names. A struct's field is read with `{ sql: '"category"."name"' }`; the plain string `category.name` is one column of that name.
- **Column transforms.** `bin`, `column`, `dateMonth`, `dateMonthDay`, `dateDay`, `centroid`, `centroidX`, `centroidY`, `geojson`, `hllEstimate`, `cpcEstimate` and `kllQuantile`.
- **Aggregates.** The 25 Mosaic publishes, with `distinct`.
- **Windows.** The 11 window functions, and any aggregate with `orderby`, `partitionby`, `rows`, `range`, `groups` or `exclude`. A frame may be a `$param` and may hold intervals (`{ days: 15 }`).
- **Nesting.** An argument, an `orderby` and a `partitionby` each take a column, a param, an expression or another transform.

`crates/brightfield-spec/src/transform.rs` holds the list. A map that names a transform and cannot be read as one is reported by name and not computed. A hexbin, a raster and a map make their own groups, and take a value of each on `fill`, a number or a category. A mark that reads the rows themselves (a density, a heatmap, a contour, a regression, a dense line, a raster tile) takes no value of a group of rows; `takes_aggregate` says which, and the load says so. A calculated `opacity`, `fillOpacity`, `strokeOpacity` or `strokeWidth` needs a row to belong to, so a mark that draws a summary (`draws_a_summary`) takes none, and `MarkStyle::of` reads the rest from the column each is returned in.

## One typed form, one name

- **`SpecValue::Transform`** holds a computed channel and the map as the file wrote it, so saving a chart changes nothing. `Aggregate` and `Bin` stay for the shapes they already served, so the SQL and pictures of charts drawn before did not move.
- **`channel_output(mark, channel)`** says which column a channel is read from and what a person is shown. A computed channel is returned as `__bf_ch_<channel>`, and a bin's high edge as `__bf_bin_<channel>2`. The name is fixed by the channel, so it cannot meet a column of the source or change when a param does. Print the label, never the column.
- **A split histogram.** Any channel that holds a column or a value for each row splits a binned rect's bars, and the segments stack, `fill` first, those below zero downwards from the baseline. `splitting_channels` says which, and the SQL, the renderer and the hover readout each ask it.
- **The label** is the file's `label:`, else the expression's own text, else the transform in words.

## The SQL

- **Row by row.** When no channel aggregates, `QueryPlan::Compute` adds the computed columns beside the source's own, and the mark's lowerer sees plain columns. A lowerer that measures an extent reads the computed relation too.
- **Grouped.** When any channel aggregates, each channel that does not is a group key (`computed::grouped`). Keys are computed beneath the `GROUP BY`, unless a channel holds a window, which has to repeat the key's own text.
- **The `source` alias.** Published specs write `source.Symbol`, so a relation is named `source` when text in it says so, and keeps its usual alias otherwise.
- **Aggregates in text.** `{ sql: }` text is searched for the aggregate functions Mosaic lists. A name inside quotes, a comment or a subquery does not count, and a call followed by `OVER` is a window.
- **Bins and empty values.** A bin with a unit, a step or a measure other than a plain count returns a group for the rows with no value, as Mosaic does, and no bar is drawn for it. A plain histogram (`bin` with a count) leaves those rows out.
- **Windows and filters.** A selection narrows the rows beneath a window, so the window covers the rows it keeps. A pan or zoom stays above one worked out row by row, and does not narrow one over grouped rows, whose values would otherwise change as the reader pans. The axis crops the picture, and the chart says the mark is of all the rows.
- **Params.** Values are written in outside quotes and comments. A frame held by a param is written as its bounds.

### Bins

Bins are cut in the space the axis is drawn in, so a `log` axis's `xBase`, a `symlog` axis's `xConstant` and a `pow` axis's `xExponent` move the edges and the bars stay one width. `interval: number` cuts numbers, over a date column by the time in milliseconds. A named unit such as `month` uses `time_bucket`, with `step` as the count of units. `interval: date`, or no interval over a date column, picks its unit from Mosaic's 17 steps. The engine asks DuckDB once per load which binned values are dates, and which x and y values of a raster, heatmap, contour or density are (`Session::read_source_facts`). A time with a zone is cut in UTC, as its axis is drawn, and so is a date part of one, by way of a time without a zone: DuckDB's functions over a time with one are in an extension (`times_with_a_zone_are_cut_in_utc_with_nothing_fetched`). The engine asks again when a param inside a value moves, or one that names the table a mark reads (`Session::facts_follow`).

Mosaic's own code passes `number` and `date` on as time units, which DuckDB refuses. Those two follow its documentation instead, over a number or a date, and `tests/computed_channels.rs` checks them.

## Selections

- **`empty: true`**: with no clause, the selection holds no rows. A plot left out of the only clause still draws every row, since the selection is not empty.
- **`cross: true`**: any resolution leaves a plot out of the clause it made. A `crossfilter` always does, and `cross: false` on one is ignored, as in Mosaic.
- **`include`**: each clause given to an included selection is given to the one that includes it, through a chain too. One plot may hold a clause in two selections that a third includes; the third holds both, and clearing one leaves the other. Selections that include each other are refused when the file is read.

## In the window

- **Brush and click.** A channel with a value for each row publishes its expression as the clause, with params written in when the query runs. One of a group of rows, or over a window, publishes nothing: another chart's `WHERE` could not work it out.
- **Pan and zoom.** The rows are read again over the range in view, compared in the units the axis is drawn in: a time on an axis of time, and milliseconds on one of dates binned with `interval: number`. A brush compares the same units.
- **Clicks, hovers and regions.** `docs/chart-interactions.md` says which computed channels they read.
- **Readout.** The nearest row is read from the mark's own query when a channel is computed, so the tip names the computed value. A bar over dates is found by time.
- **Highlight.** A mark with a transform that groups its rows is not dimmed: its rows are groups, with no row to dim.
- **Pre-aggregation.** `count`, `sum`, `avg`, `min` and `max` decompose over an expression as over a column. Every other aggregate stays on the direct query: right, and slower.
- **Shelf.** A computed cell reads as an expression. Editing another cell leaves it as written, and choosing a column in its own cell replaces it, which undo reverses. The shelf does not offer the new transforms.

## Extensions

- **`spatial`** is loaded for a centroid or an outline, as for a spatial source. A map writes a spatial source's shapes as outlines itself, so one already written with `geojson:` is taken as it is.
- **`datasketches`** is loaded for a sketch, and installed the first time from its publisher's repository, Query.Farm. For DuckDB 2.0, DuckDB's own repositories hold only a copy that refuses to load. The repository is added under the name `query_farm` with the publisher's signing keys pinned, as `arc` adds it, and stays in the user's DuckDB folder, because DuckDB checks the keys at each load. That needs a DuckDB setting turned on, so the install runs on a connection of its own and the session's setting is left alone.
- **Nothing is installed** in a session that is closed to the network, confined to the folders of a Protocol nobody has trusted, or loading extensions unsigned.
- **The managed edition** may not download code, so it cannot run a sketch.
- **A missing extension** refuses the marks that need it and names it (`EngineError::TransformUnavailable`). The rest of the page draws.

## Tests

`crates/brightfield-engine/tests/mosaic_transform_oracle.rs` runs the SQL Mosaic's own packages write and Brightfield's over one table and compares the rows. `tests/data/make_mosaic_transforms.mjs` says how to write the fixture again, and a transform with no case fails the test. The `centroid*`, `geojson` and sketch cases need an extension from the network, so they are in tests of their own, ignored by default and run by the nightly's network step. `tests/computed_channels.rs` covers selections, brushing, hover, bars over dates and small multiples.

## Rulings

1. **Reserved output names, not Mosaic's.** Mosaic names a computed column after its channel (`x`), which would hide a source column called `x` from filters and hover.
2. **The lifted `Aggregate` and `Bin` stay.** One form for all would be tidier and would move the SQL of each chart already drawn.
3. **The aggregates beyond five are queried directly**, not served from a cube.
4. **Only a subquery is left out of the search for aggregates.** Mosaic ignores all text after one opens, which misses an aggregate written after it.
5. **`{ agg: }` is not read.** Mosaic declares the type and its own parser never reads it.
6. **Sketches install from their publisher.** The alternative was to draw them only where someone had already installed the extension, which would leave them blank for most people.
