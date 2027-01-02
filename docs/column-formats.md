# Numbers and dates formatted from a column's type

An explorer who opens a file sees each value written the way its type is read: money as money, rates as percentages, years as `2024`, before they touch a setting. A chart that prints a year as `2,024`, or a rate as `0.045`, is a default the explorer would have to fix before they could look at their data.

Brightfield already knows what each column is: FineType labels it on open, and the dashboard generator reads that label to choose a tile. The same knowledge, with what the profile measured, chooses how each value is shown on a tile's axes, in the grid and in the hover tooltip. The choice is written into the chart file in Mosaic's own terms, so a saved chart draws the same in any Mosaic tool.

The principle behind it: make the most of the frameworks Brightfield has chosen, and where Brightfield knows more about the data than a framework's defaults do, improve the representation. Brightfield is not bound to a framework's default decisions, but whatever it decides is written in a form the framework reads.

## What it does

- A file opens with its numbers and dates formatted from each column's type, on tile axes, in the grid, and in the hover tooltip of dot charts and histograms. On a generated tile the axis and the grid come from one decision per column and agree, and the tooltip follows the format the axis actually drew, so it never contradicts the axis beside it.
- A numeric column's range in a closed row of the right rail's Columns tab is printed through the same rule's compact format where the column has a representation, so a money column keeps its symbol there, and compactly (`-1.3k..14k`) otherwise.
- The formats are written into the chart file as `xTickFormat` / `yTickFormat`, axis titles, domains and grid settings, so another Mosaic tool draws a generated chart the way Brightfield does, except where a whole-number axis steps by a fraction (DEV-0020).
- A lone CSV, TSV or Parquet file is cast on open, as a workbook sheet already was, so a currency or percentage column written as text becomes a number with a number axis.
- A column's type is remembered. Its label is kept in the source's `datapackage.json` and read back, so a cast column keeps the label that says what it was.
- A year column draws as counts per year in time order, not as the ten busiest years ranked by count.
- Every unformatted continuous number axis groups thousands (`12,000`), as Plot's default does. A band of whole numbers with no format prints its categories as written (`2024`), where Plot would group them (DEV-0019).
- A committed baseline over a fixture with currency, dollar, percentage, rate, year, count and date columns reddens when a label's format changes: its generated dashboard YAML is a snapshot, beside light and dark PNGs of the dashboard and its grid.

## What it does not do

- **No currency symbol other than `$` on axis ticks.** A Mosaic spec carries a d3-format string and no locale, and Observable Plot handles locale only through a format function, which a declarative spec cannot hold. Until Plot and Mosaic carry a locale, a sterling axis names its currency in its title.
- **No `B` for billions on ticks.** d3's `s` prints SI prefixes, so a billion is `G`. Brightfield scales in the query and names the unit in the title instead.
- **No general control to accept a label.** The record holds an accepted label and every open honours it. One thing in the window writes one: in a Protocol of one table, **Keep this change** on a repair in the Step section records the type it read the column as (`docs/inspector.md`), and Reload, and adding a second file, type the column from it. A column's preferred format is set in the inspector (below).
- **No change to chart furniture.** Gridlines, tick marks, tick labels and axis lines are drawn as they were; the dashboard snapshots were reviewed and they stand.
- **No change to FineType's taxonomy from this side.** The display formats and the percentage cast are FineType's, and Brightfield vendors FineType's release.

Four things are ruled out, because each would undo the point of the design:

- **Misrepresenting a value.** No format invents a convention the file did not use, and no surface shows a number without a way to reach the stored one: in the grid, Stored values (⌃\`) shows every cell as it is stored (`docs/grid-columns.md`). A scaled axis states its unit.
- **A Brightfield-only format.** Nothing is written into a chart file that a Mosaic tool would read differently, such as a private locale attribute or a `G`-to-`B` substitution.
- **A second taxonomy.** Brightfield keeps no table of how each FineType label is shown. That lives in FineType.
- **Slowing the open.** The cast happens in the in-memory copy the flat route already makes.

## Who decides what

A column's representation is derived on demand from its record, by one rule (`representation_of` in `crates/brightfield-shell/src/representation.rs`). The tile generator writes the rule's answer into the chart file; the grid and the tooltip call the same rule when they draw. Nothing derived is stored, so a format cannot drift from the label it came from, and an explorer's override of one chart lives where it always has, in that chart's axis format. Storing a format in the record instead would add a Brightfield property holding a value derivable from the label, which could disagree with the label after it changed; storing it in the Ossie model would leave a lone CSV, which has no model, without one.

The rule uses FineType rather than rebuilding it, so it splits by who knows what:

- **FineType knows what a label implies**: money with two decimals and parenthesised negatives, a fraction shown as a percent, a year with no grouping, a size in bytes. Each label that holds numbers or dates carries a display block in FineType's label definitions: a d3-format specifier for a number or a d3-time-format specifier for a date, and what a specifier cannot say (the value is money, in which currency when the label fixes one, a fraction shown as a percentage, a size in bytes). Brightfield vendors the blocks as `crates/brightfield-protocol/vendor/finetype/displays.json`, beside the `transforms.json` the casts come from, and reads them through `FinetypeDisplays` in `crates/brightfield-protocol/src/display.rs`. Every percentage-shaped label's cast stores a fraction, as Excel does, so d3's `%` prints it correctly.
- **Brightfield knows what only the data shows**: the scale (£bn), the precision a spread needs (`.1%` against `.0%`), the run of years, and the currency symbol and negative style a particular file used.
- **The explorer's preference, where one is recorded, wins over both.** It keeps the one advantage of storing a format, a column format that follows the column everywhere, as an explicit choice the explorer makes, not a stored copy of the default.

## The column record

A source's `datapackage.json` is the record of what the source taught Brightfield, in properties Frictionless and FineType already define (`crates/brightfield-shell/src/column_record.rs`).

- **Inferred**: a field carries FineType's label as `x-finetype-label`.
- **Accepted**: a field may also carry `x-finetype-nominated: true`, the marker FineType's own datapackage emitter writes for a nomination. A nominated label is taken as given: the next open does not ask FineType's classifier about that column and uses the recorded label. In a Protocol of one table the silver step casts the column by it as well.
- **Brightfield's own property.** Everything Brightfield adds to a field sits in one object, `x-brightfield`, so its additions stay in one namespace beside FineType's `x-finetype-*`:

  ```json
  {
    "name": "revenue",
    "type": "number",
    "x-finetype-label": "finance.currency.amount",
    "x-brightfield": {
      "written": { "currency_symbol": "£", "negatives": "parentheses" },
      "prefer": { "number_format": ",.0f" }
    }
  }
  ```

  `written` is how the source wrote the column: the currency symbol its non-null values share (none when they use more than one), and whether its negatives are in parentheses or take a minus. The cast strips both, and the label cannot say which the file used (`finance.currency.amount` accepts both `(…)` and `-`), so they are read from the raw text when the column is cast, and they live on the field because they are facts about the column. `prefer` is the explorer's preferred number and date format for the column, over FineType's default, so a preference follows the column into every chart, the grid and the tooltip; explorers have preferences beyond FineType's defaults, and those need a home.
- **What belongs in the package**: facts and preferences about the source and its columns (how it is written, its accepted labels, an explorer's column formats). What belongs to a view (a chart's layout, a dashboard's choices, a grid's column widths) stays in the chart file or the workspace, so that `datapackage.json` does not become Brightfield's settings file.
- **Other properties survive.** The package is edited as JSON, so a property the record does not model, such as `x-finetype-confidence`, survives a write. A write goes to a temporary file first, so a crash never leaves a half-written record. A Protocol's package that cannot be read is regenerated when its packages are written again. A lone file's record that cannot be read is skipped with a warning and left as it is: the file still opens, its columns profiled afresh.

### Where the record lives

- **A Protocol** (a folder, workbook or database) writes `packages/<source>/datapackage.json` in its own folder. When the packages are written again, each field keeps its old `prefer`, and its nomination with the nominated label, and takes `written` from the values just read, so a recorded spelling never outlives a change to the data. `written` is read from the raw table the silver cast reads, for each column the silver cast casts under a `finance.currency.` label.
- **A lone file's record** lives in Brightfield's own data folder, at `datasets/records/<key>/datapackage.json`, where `<key>` hashes the file's canonical path and nothing else, under a resource named `opened`. Brightfield does not write into folders the explorer did not ask it to write to. The resource carries `x-brightfield-source`: the file's size, its modification time, and its canonical path, which is stored there in plain text. When the size or modification time differs on open, the inferred labels and `written` are derived again, and nominated labels and `prefer` are kept, so an edited or re-exported file keeps the explorer's choices.
- **Pruning.** Once per process, on the first flat open, a thread of its own looks up every recorded file, and the open does not wait for it, since a file on a slow drive could hold it up. A lone file's record is removed when its stamped file reads as not found and the folder that held it is still there and holds something. A file on a drive that is not mounted, one behind a permission error, one in an empty folder, and a record with no stamped path all keep their records: a record is the explorer's choices, and a doubt is not grounds to delete them.

### Read back on open

Every open reads the record before profiling.

- A lone file passes its nominated labels to the profile as given labels, so FineType's classifier is not asked about those columns.
- A single sheet or table opened through a Protocol is reopened on the flat route from a Parquet copy of its cast table, under the Protocol's `.grid/` folder. The flat route recognises a file under the `.grid/` folder of a Protocol folder holding an own-files `arcform.yaml`, whose name is a resource in that Protocol's `packages/`: it takes every labelled field of that resource as given, since the copy was cast from those labels and profiling it again would lose them (a cast currency column would come back unlabelled), and it opens the file as already cast, so a rate is not divided by 100 twice. Any other file in that `.grid/` folder, such as a join preview, is built from cast tables and opens as already cast with no given labels. A `.profile/` snapshot holds the raw table, so it opens on the normal flat route and is cast. A label given this way comes back with full confidence; the confidence the package records is not carried through.

## Casting a lone file

The flat route reads a lone file through FineType's casts, as a Protocol's silver table does (`crates/brightfield-shell/src/flat_cast.rs`).

- **The open is ordered** profile, copy with casts, one aggregate over the in-memory copy, then the dashboard. The aggregate decides each cast, measures each cast column's minimum, maximum and spread, and reads `written` from the raw text; it scans memory, not the file, so the file is read once. This is the cheapest order that gives the rule the cast values' range: profiling the copy again would repeat the classifier.
- **A column is a candidate** when its label is trusted (its values do not contradict it), FineType's own projection casts it, the type it casts to is one a format reads (an integer, float or decimal type, `DATE`, `TIME`, a `TIMESTAMP` form or `BOOLEAN`), and DuckDB stored it as neither a number nor that type already.
  - **A column DuckDB already stored as a number is never cast.** The cast would gain nothing and can lose the value: DuckDB renders a large double as `1e+16`, which a currency transform reads as `116`, and rounds `123.456` on its way to a `DECIMAL(18,2)`, with no NULL to show for either. Its format comes from its label, not its storage type.
  - **A label whose cast targets any other type** (JSON, UUID, INTERVAL, the coordinates struct) is read as it is. No format reads it, and its cast may not even bind; `TRY` catches a value that fails to cast, not a cast that fails to bind, and one cast that fails to bind would leave the whole copy uncast. A Protocol's silver table still casts such a column.
  - **A label FineType types as text passes through.** Some currency and rate labels are typed VARCHAR in FineType's export although their transforms return numbers; they stay text until FineType corrects their type. Brightfield follows FineType rather than second-guessing it.
- **Every non-null value must cast.** The aggregate compares each cast column's non-null count with its text's, and a cast that turned any value into NULL is not made: the column is put back as the file wrote it. A single `n/a` among thousands of amounts keeps the column text and its tile what it was. This is the high-confidence bar: a cast that would silently empty some cells is worse than none.
- **Reversible.** Each cast column's raw text is kept beside it under the reserved prefix `__raw__` (`__raw__revenue`). The grid hides the raw columns the source declares, and shows a file's own column of such a name. Undoing a cast is reading the file again without it.
- **A file over the memory budget**, which is read through the view without a copy, is not cast, and its tiles are what they were.
- **A Protocol's silver cast keeps its own rule**: a value that will not cast becomes NULL and is kept in the table's failed values. Aligning the two routes is separate work.

**The cast is declared in the spec.** The chart file reads the file under `opened_rows` and declares the source `opened` as plain DuckDB SQL over it: `SELECT * REPLACE (TRY(<transform>) AS "c", …), "c" AS "__raw__c", … FROM "opened_rows"`, written as a YAML block scalar so a multi-line transform reads back exactly. SQL holding a control character other than a tab or a line feed, such as a carriage return in a CSV header, is written as a double-quoted scalar with the character escaped, since a block scalar cannot hold it. Any session loaded from the spec, whether a tile switch's rebuild, the written spec opened again or another Mosaic tool, reads the columns as cast.

> **Note: a rebuild re-runs the casts.** Because a lone file's casts are declared in its spec as `TRY` casts over the file's view, a rebuild (a tile switch, the written spec opened again) runs them again on each query over the file. Whether a cast stands was decided once, on open, from the values. A file that gains a bad value after it was opened reads that value as NULL until the next open decides again and puts the column back as text.

## The representation rule

`representation_of` takes a column's profile, the display block FineType gives its label, its record, and whether the label's cast ran on it, and returns:

- **a tick format**: a d3-format or d3-time-format specifier for the chart file;
- **a scale**: a divisor the tile's bin applies, with its unit word, or none;
- **a title unit**: the currency symbol, the scale, or both (`£bn`), or `%`;
- **a cell format** the grid prints a full value with, and **a compact format** the tooltip prints with;
- **the symbol** the source wrote, which the grid and the tooltip print.

A column the rule has nothing to say about (unlabelled, a label with no display block, or a text column) gets an empty representation, and every surface draws it as it did before.

How the data refines FineType's block:

- **Storage decides which kind of format applies.** A number format is given only to a column stored as a number, and a date format only to a date, time or timestamp column. A text column under a rate label gets nothing, since text cannot take a number format.
- **Scale.** A money column whose larger end, by magnitude, reaches 10⁴ is divided by the largest of 10³, 10⁶ and 10⁹ not above it (`k`, `m`, `bn`). A size in bytes from 2²⁰ up is divided by 2²⁰ or 2³⁰ (`MiB`, `GiB`), which d3-format cannot express. Other numbers are not scaled. Negative and zero values keep d3's minus sign and print `0`.
- **The division lives in the bin.** Mosaic's `bin` transform takes a data column or an expression, so a tile bins `{ sql: "\"revenue\" / 1e9" }` and a Mosaic tool bins it the same way, and a brush over it publishes a range in the same units its predicate tests.
- **Precision.** A fraction's precision is the fewest decimals, from 0 to 3, at which five evenly spaced ticks across its spread print distinctly (`.0%` for 12–78%, `.1%` for 4.1–4.6%). Money keeps two decimals in cells; on axes it keeps the decimals the ticks need. A specifier with neither a type letter nor a precision (such as `,`, which FineType assigns to decimal numbers) stays as written in cells and tooltips, and becomes fixed-point trimmed (`,~f`) on an axis unless the column has non-zero sub-micro values (`< 1e-6`) and either stays below `10` in magnitude or opens on a log axis, because d3-scale infers significant digits for an untyped specifier and switches ordinary ticks such as `-10` and `10` over `-12` to `14` into scientific notation (`-1e+1`, `1e+1`) while `f`'s default six decimal places would round sub-micro log decades to `0`. A whole-number format (`d`, `,d`) keeps the decimals the ticks need too, where the range is narrow enough that the ticks step by a fraction: `,d` from 1,000 to 1,002 reads `1,000`, `1,000.5`, `1,001`. Rounding each tick, as d3 does, would print two ticks alike and put a wrong number under one of them. The ticks stay where they are, since a format never moves one. The dot tooltip prints with the decimals its axis draws, and a histogram bin's edges with those the bin's step needs. DEV-0020 in `DEVIATIONS.md` records the difference from Mosaic.
- **A percentage the cast did not store as a fraction.** A column DuckDB already stored as a number is never cast, so a percentage held as `45.0` is 45, not the 0.45 the percentage cast stores. The rule is told whether the label's cast ran on the column (from the session's cast list on the flat route, or from FineType's projection for a Protocol's copy, which holds the cast table), and an uncast percentage gets a plain fixed-precision format with `%` in its title and attached to its cells (`45%`), never d3's `%`, which would print `4500%`.
- **Only `$` reaches a tick.** A column whose recorded symbol is `$` writes `$` in its tick format. A recorded symbol is the currency sign with the letters written against it, so `A$`, `HK$` and `US$` are recorded whole and are not `$`, and a column that mixes `US$` and `A$` records none. Any other currency writes the format without a symbol and names the symbol in the title (`revenue (£bn)`). A label that fixes a currency, on a column with no recorded symbol, names the currency's ISO code in the title only (`CHF bn`): the label fixes the currency, so this invents nothing. A money column with no recorded symbol, because its values mixed symbols or it has no record, is shown with none, and never with `$`.
- **Accounting negatives.** A column whose record says its negatives are in parentheses prints them so (`(£12.00)`); one whose record says minus prints a minus whatever the label's default.
- **A preference wins.** A recorded `prefer` format is used as written on the axis, in the grid and in the tooltip, and the column is not scaled. Two exceptions keep axes readable: a whole-number preference on an axis that steps by a fraction takes the decimals the step needs, and a preference with no type letter and no precision (such as `,`) writes `~f` on the axis (see **Precision**). On a money column a `$` in the preference reaches the tick only when the record holds `$`.

## What a generated tile writes

- `xTickFormat` / `yTickFormat` from the rule, quoted, on the axis the column is drawn on. The count axis of a histogram or a counts-per-date tile writes nothing, since Plot's default and Brightfield's both group thousands. A column drawn through a resampled date bucket writes no tick format, since its label's format does not describe the bucket.
- The axis title with its unit, when the rule gives one: `xLabel: "revenue (£bn)"`.
- A scaled column's bin over its expression, so the bins and the ticks are in the unit the title names.
- `xGrid` / `yGrid` as Brightfield draws them, because Plot draws no gridlines by default and the file should draw the same everywhere. A saved chart names Brightfield's default wherever Mosaic's would draw differently.
- The comment above each tile says which label, or the column's recorded preference, chose the format and the scale, beside the existing sentence on which label chose the tile.

A column put on a generated tile's axis through the shelf takes out the axis's tick format, its title and its listed domain where each still holds what the tile wrote for the old column, in the same edit, so one undo puts them all back. Each describes the old column only: `$` on a count would read `$1,200`, `d` would round a fraction, `revenue (£bn)` would name a unit the new column does not have, and a band pinned to a run of years would match no value of the new column and draw no bar. A format or title the explorer typed stays.

### Years

A `datetime.component.year` column draws as counts per year in time order, through the counts-per-date tile, whatever the category ceiling says: a year is a member of an ordered set, and ranking the busiest ten loses the series.

- The tile writes `xTickFormat: "d"`, because Plot's default number format groups thousands and would print `2,024`.
- The tile writes the full run of years from the profiled minimum to the maximum as a listed `xDomain`, so a year with no rows shows as an empty slot rather than a missing one; a band takes its order from a listed domain. A run of more than 120 years is left to the data: at a tile's width, 120 slots is about the narrowest a year's bar can be and still be seen. A year column stored as text writes no domain, since another Mosaic tool matches a listed domain by value, and the number 2001 is not the word `"2001"`, so every bar would go.
- A band whose categories are all whole numbers, spelled the way an integer prints (no leading zero, no `+`), is a number axis for its text and takes a number format. Text that merely parses (`02134`, `+7`) is an identifier and stays a name, so a format never rewrites it.
- A band over a numeric column is laid out in value order by the renderer whatever `sort:` says. The counts-per-date tile relies on that order. It also means that ranked bars over a numeric category column (integer codes, say) draw in value order rather than by count; a text column's ranked bars keep their count order, which comes from the query. Making a numeric category keep its count order is separate work.

> **Note: an unformatted band of whole numbers prints ungrouped.** A band of whole numbers with no format prints its category text as it is (`2024`), while Plot's band prints `toLocaleString` (`2,024`). Generated year tiles avoid the difference by writing `d`; a spec over a numeric band without a format, such as a hand-written one, draws differently in the two. `DEVIATIONS.md` records it as DEV-0019.

### Brightfield's own default number format

With no format, a continuous number axis groups thousands (`12,000`, `1,234.5`), as Plot's default does, so an unformatted axis reads the same in Brightfield and in Mosaic. Each committed chart that puts a year on a number axis writes `xTickFormat: d`: the file says what it means, as Mosaic needs it to, and the renderer does not guess years from a hand-written chart.

## The grid

The grid (`crates/brightfield-shell/src/data_grid.rs`) formats only columns whose representation has a cell format: a labelled column with a display block, stored as a number or a date. An unlabelled column, or one whose label has no display block, keeps its old display, so an unlabelled identifier is never grouped as `1,234,567`.

- A labelled number prints its full value in the file's convention: `£1,234.50`, `(£12.00)` for an accounting column, `45%`. A date prints through its date format. A timestamp is shown as stored, since its text carries a time of day the date format does not read back.
- The header names the unit after the column with a space, `revenue £` or `share %`, or a fixed currency's ISO code. The grid shows full values, so it never names a scale or a byte unit.
- Hovering a formatted cell shows the stored value wherever the two differ.
- A cell is widened to keep the stored value's own decimals, up to four, for fixed and percent formats, so a fraction stored as `0.455` reads `45.5%`, not `46%`. Ticks and tooltips do not follow a stored value's decimals; they take theirs from the format and the tick or bin step.
- The typed-filter preview reads the file through the casts the session's copy stood on, so a condition reads a cast column as the applied filter does (`share > 0.4` keeps the same rows in both), and it prints its rows the same way, so it never shows stored values under a unit header.
- A preview of a step, a typed statement, a draft operation or a check formats a column by the column it is taken from, not by its name (`crates/brightfield-engine/src/column_sources.rs`). `SELECT price AS cost` shows `cost` as `price` is shown, and `SELECT share*100 AS share` shows the number with no format. The grid's header band takes each column's type and unit the same way. DuckDB works out what each column is taken from: the query is bound on the connection that ran it, and its bound plan (`json_serialize_plan`) is walked down to the tables it reads, so `*`, `RENAME`, joins, set operations and names given twice come out as DuckDB made them. A computed column, an aggregate included, takes no format, and so does a column behind a plan operator the walk does not know (a recursive `WITH`, for one) or a step that alters tables in place (DDL): a column shown as stored is still right, and a format it should not have is not.

## The tooltip

The hover tooltip formats the dot readout (`hover_line` in `crates/brightfield-shell/src/chart_item.rs`) and the histogram bin readout (`bin_hover_lines` in `crates/brightfield-shell/src/chart_item.rs`). It names the column, never the bin's SQL: a line over an expression bin is named for the one column the expression reads. It follows the axis the chart drew, so it never contradicts the axis beside it:

- **The rule's own tick format on an unscaled column** prints as the column's compact format does, matching the axis, with the symbol and a percent sign attached (`45%`).
- **The rule's own tick format on a scaled column** is drawn over the raw values on a dot chart (only a generated bin is divided by the scale), so a dot readout is read like any other written format: `revenue: £2,412,345,000`, beside ticks that read `2,500,000,000`. On a scaled histogram bin (`"revenue" / 1e9`), both edges print at the bin step's precision with the currency symbol and a no-break space (U+00A0) before the unit word (`revenue: £2.0 bn–£2.5 bn`), followed by `count: <n>`.
- **Any other written format** (a chart the explorer wrote, or a format they typed) prints as written, with the currency symbol added where the format prints none. A whole-number format over an axis that steps by a fraction prints with the decimals the ticks do. A stored fraction under a format with no `%` reads as that format reads it, with nothing appended.
- **An axis with no format** prints the grouped default, unscaled, with the symbol. A stored fraction is multiplied by 100 and given its `%`; a column of percentage points has `%` appended. A column whose own tick format is ungrouped (a year's `d`) prints by that format.

Hovering a binned rect (`rectY` / `rectX` / `rect` with `{ bin: ... }`) reads the bin under the pointer from the engine (`Session::bin_at` in `crates/brightfield-engine`) over the top narrowed layer, returning the bin's low and high edges, step, count, source column, and (for stacked histograms) group category. Non-binned category bars still have no hover.

## The inspector

An axis's **format** row (`crates/brightfield-shell/src/shelf/settings.rs`) shows where the axis's format came from.

- A file holding exactly the rule's specifier reads `auto`, with the specifier beside it.
- A file holding no specifier reads `default`, the axis's own tick text, with the rule's specifier beside it as a suggestion where the rule has one. The unset row reads `default` on every column, labelled or not.
- Any other specifier is shown as typed, or as the preset it equals.

The stepper's `default` preset takes the specifier out, and its `auto` preset writes the rule's specifier for the row's column. Where the rule has no specifier (an unlabelled column) the stepper skips `auto`, and where the rule's specifier equals a later preset's (a preference of `~s`, say), it skips that preset too, so every remaining preset stays reachable. Reset means back to Brightfield's choice: on a column the rule gives a specifier, resetting the row writes it, whatever the row held (a typed format, or none), so the row reads `auto`; where the rule gives none, reset takes the key out and the row reads `default`. An axis drawn from an expression, such as a scaled bin, takes the rule's format for the tile's column only when the expression names that column and no other.

The file holds a specifier either way, and no marker says which kind it is: a writer-only marker would be a Brightfield-only attribute, and a saved file is the explorer's document. The generated dashboard is generated again on each open, so it always follows the current label. A chart the explorer has saved keeps the specifier it was saved with: a label changing later shows as that row no longer reading `auto`, and nothing rewrites a saved file.

When an axis's `format` row holds a valid specifier that differs from both the column's rule format and its recorded preference, and the active layer reads a table with a lasting column record (excluding counts of rows, text columns, crossed formats, derived step tables, and layers reading another table), the row offers **Use as `<column>`'s format** directly beneath it (`FormatPreferenceOffer` in `shelf/settings.rs`, rendered in `shelf/list_ui.rs`). Clicking it writes the specifier into the column's `prefer` in the source record (`data_file::set_preference_record`) and updates the column's in-memory representation across the grid, the Columns tab, the tooltip, the inspector drop-down and the shelf's `format` row without reopening the file, so any unsaved chart edits stay intact and saved charts stay open. On the next open or reload, generated tiles read that preference from the record. While an open is fetching, reading on a worker, waiting on the close question, or closing, the click refuses with the settled-window notice and writes nothing.

## Setting a column's format

The inspector's Column section draws a **format** drop-down among the facts of a selected number or date column (`column_format.rs`), one row high so the section's values and commands keep their room. It shows the format in use; its list opens with *FineType's default*, then a few formats of the column's kind, each printed on the column's own greatest value (`1,234,567.89 · two places`), with the one in use checked. A preference the list does not hold, written into the record by hand, is listed after them as *your own*, so the checked row is always the one drawn. A column stored as text has no drop-down, since the rule gives it no format.

Choosing a row writes it into the column's `prefer` in the record the open file is read with (`data_file::set_preference`): the Protocol's `packages/` resource for its grid copy, or a lone file's own record. *FineType's default* clears it. The window then opens the file again, so the generated tiles, the grid and the tooltip are drawn from the record as it now stands, with the column still selected. For a Protocol Brightfield made of a file it opens the table's grid copy as it is, without running the Protocol again: only the record changed, and a run would reread the source and rewrite the Protocol's steps for a display choice. Nothing is written while the window holds unsaved edits (the dashboard's, the YAML editor's or the model pane's), since opening the file again would ask to drop them, or while an open is fetching, reading on a worker or waiting on the close question, or the window is closing; a toast says why, so the record never prefers a format the window is not drawing. While the model pane is behind the grid there is no drop-down, because those rows are the model's table rather than the file the dashboard reads. Nor is there one over a table held from a Protocol Brightfield did not make, or over the table a later step makes: their rows are a temporary or derived copy, which no lasting record is kept for. Nor is there one while a saved chart is open that opening the file again would not read back: that open reads only a Protocol of Brightfield's own files' page of its table (its `dashboards/` chart, or the older `panels/` one), so any other saved chart would give way to another. The rails and the inspector's sections stay as the analyst has them across that open, since the choice was made in the inspector.

Rulings behind it:

- **In the inspector, not a new command.** The drop-down sits with the column's other facts and needs no key, palette entry or menu row; a command with a key would be one more thing for the ribbon and the palette to carry, for a choice made once per column.
- **A short list, each printed on the column's own value.** The analyst sees the result before choosing, and a d3 specifier is never asked for. Formats beyond the list can still be recorded by hand and are shown as they are.
- **A saved chart keeps what it wrote.** A chart file names its tick format (`xTickFormat`), so a chart saved before a preference changed keeps the format it was saved with; the grid and the tooltip follow the preference.
- **In-place offer on the chart shelf's `format` row.** Offering **Use as `<column>`'s format** directly beneath the shelf's `format` row avoids interrupting preset stepping with banners or toasts, works even while the chart carries unsaved shelf edits (including the format edit itself) and on saved charts, and updates the grid, Columns tab, tooltip and inspector immediately without reloading over the open chart.
