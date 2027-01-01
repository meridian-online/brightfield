# The column explorer

The right rail has two tabs, `Columns (N)` and `Details`. The Columns tab is the column explorer: one row for each column of the table the grid shows, painted from the column's profile, with a card under each row the reader opens. When the canvas shows Grid alone over a table with an auto-generated hero chart, a separate rounded sheet holding the collapsible map or main chart preview stacks directly above the `Columns | Details` sheet separated by the 6 pt frame gap. It is the window's one view of a table's columns; the grid holds its rows. This says when each tab is shown, how the auto-chart preview sheet behaves, what a row and a card draw, how the list is filtered and sorted, where the figures come from, how a card's `log` and `symlog` pictures are read, what it replaced and why. The Details tab's sections are in `docs/inspector.md`.

## The cards beside a chart

Where the canvas shows one chart over its rows (`docs/charts-and-dashboards.md`), three cards stand open in the Columns tab: the first three number or date columns, in the table's order, that the chart puts on neither x nor y (`MeridianApp::linked_columns`). A column is on an axis when any mark over that table puts it there, binned, summarised, transformed or named by a parameter as well as plain; an axis worked out from several columns pictures none of them, so each may still have a card.

- **They are the tab's own cards,** not new charts and not saved. A click on a value, a brush, the scale switch and the row that opens and closes a card work as they do over a grid, and a brush filters the chart beside them. A chart file whose rows follow no selection, such as one written by hand with no `filterBy`, has nothing to filter, and its cards say `These rows cannot be filtered from here`.
- **They are listed first,** so they stand together at the top of the tab, and their histograms share what height the list has left over, up to 160 points more each. The other columns follow in the tab's sort.
- **A column with nothing to picture is passed over:** one with a single value, and one that numbers the rows, which draws a flat block.
- **The reader's own choice stands.** A card they close stays closed and one they open is theirs. Putting a column on x or y closes its card and opens the next; a column the shelf only previews changes nothing. Leaving the chart closes the cards the window opened and no others (`ExplorerRail::link`).

## The rail's two tabs

The rail's strip names both tabs, and the collapsed stub names the one that is shown. `Columns (N)` counts the columns the explorer lists; with no table to describe, or while the count is not yet known, it reads `Columns`. ⌘⌥B (`toggle-inspector-rail`) shuts and opens the rail on whichever tab it holds.

Which tab is shown (`window/explorer_rail.rs`):

- **The canvas chooses.** A canvas that moves to a table's grid, alone, in a split or beneath a chart, or to the suggestions for a new chart, shows Columns; a canvas that moves to anything else (a dashboard of several charts, the graph, a report) shows Details. Rows the model pane opened in the grid are a grid; the model pane itself on the canvas is not. Splitting a chart file opened on its own leaves Details up, since the rows beside it have no profiles to list.
- **A tab the reader picks stays** until the canvas moves to another node or view.
- **A click on the node already on the canvas keeps Columns.** A click on the grid's own node or one of its columns, and the selection that settles on the node a grid shows a frame after it opens, leave the tab as it is. Any pick of a node other than the one the canvas shows, with the canvas where it was, shows Details, where that node's details are.
- **An ask borrows Details and gives the tab back.** A foot field, an operation form, `add-check`, by-example or Retype opening the rail shows Details. However the ask ends (Esc, Enter on a foot field, Keep or Cancel on a form, a type chosen or the picker closed for Retype), the tab, the collapse and each section the ask opened go back as the reader left them, once nothing else is still asking: an ask that ends while another holds the rail leaves it to the last one's end, and an ask begun while another is open changes nothing that is put back. A tab the reader picks in the strip while an ask holds the rail is their own choice: the ask's end leaves the rail open on that tab, and still puts the sections back. Another document drops the record, and opens at its own defaults (`window/rails.rs`, `RailBeforeAsk`).
- **Keeping a step reopens a shut rail.** A step kept from a form grows the Protocol, and a grown Protocol takes its rails' defaults however the step was kept, so the collapse after Keep may be the default's rather than the reader's.

With the rail shut over a chart, a column is picked by opening the Columns tab: a command greyed for want of a column says to open Columns in the right rail, since the grid's lists that picked columns are gone and the rail is the one place the columns are listed. Over a grid, alone, in the split or beneath a chart, the rail's key opens it on Columns; over a dashboard of several charts it opens on Details, and a click on the Columns tab shows the columns.

## What it describes

One rule: the Columns tab describes exactly the rows and table the grid's header band describes (`docs/grid-columns.md`).

- **The held table**, a moved-to node's table and the quarantine table included.
- **Under an applied `where`, a selection on a chart, marked rows shown alone or the tab's own filter**, the rows they keep together, measured by the same read as the header band's. While a new read runs the tab holds the last answer under `Reading the rows the filter keeps…`, or on the filter bar's own line while that bar is drawn. Rows that cannot be profiled leave the whole table's figures, under `Showing whole-table profiles (filter preview limit)`. A column the tab's own filter names is the one exception to the rows the band describes ("Filtering by a column's values").
- **An unrun step**, from its preview, under `Not run: profiled from a preview of the step's rows`.
- **A statement on the statement form**, from the statement's own rows, each column keeping the loaded table's type and share of values not valid, as the band does. A new answer to the statement forgets the open cards, the filter and the scales; typing that has not yet brought one leaves them.
- **Rows with no profile**: `Columns not profiled`, with the reason: the rows of an operation being made, a statement or a step's preview whose profile failed or was stopped, a preview with no data file to read, the rows beside a chart file opened on its own, or a model's table whose source copies could not be made.
- **No table on the canvas**: `No table on the canvas`, and a line saying to open a table's grid. Over a node whose rows the window does not hold, the tab says what the grid's pane says, such as a preview waiting for Run because a step it stands on reads a secret.

Its reads are the grid's own, made on workers, so the rail reads nothing on the UI thread. A Columns tab that is not drawn, behind Details or in a shut rail, starts no read of its own: it counts the columns of a read already made, and says plain `Columns` otherwise.

Adopting a document, reloading it or changing the canvas's table forgets the open cards, the filter text, each card's scale and the rebin asks. Opening another document, a change to a chart's encoding and Clear selection also let go of the values and ranges chosen in the cards.

## The auto-chart mini-map card

When the active held table has a live auto-generated hero chart (`ChartDoc::has_auto_hero`) and the canvas shows Grid alone, a collapsible mini-map sheet (`mini_map_card.rs`) sits above the `Columns | Details` sheet in the right rail, separated by the 6 pt frame gap (`chrome::region_gap`).

- **Compact preview:** A 34-point header (`13` pt SemiBold title naming the plotted columns with `Open map` or `Open chart` in link ink on the right) sits over an 180-point live preview composed from `HERO_PLOT` via `PlotPlacement::MiniHero` (`ChartDoc::compose_hero_mini`), budgeting height in short windows so the Column Explorer below stays reachable. Axes, gridlines, graticules, titles, legends, sample notices, and dense-region overlays are stripped for mini-scale legibility while bundled geographic country backdrops and active `Coordinator` selections stay live.
- **Collapse and expand:** Clicking the chevron or title collapses the sheet to its 34-point header bar, freeing the rail height for column rows. The collapse state is held per session in `MiniMapCardState` and is never saved to disk.
- **Expand onto canvas and auto-hide:** Clicking the preview or `Open map` / `Open chart` opens the Chart view (`⌥⌘C`), as the Chart switch does, with the full hero chart over a few of its rows. It opened Split before, which put the chart in half the width without being asked to. Whenever Split or Chart already displays the full hero chart on the canvas, the preview sheet auto-hides so `HERO_PLOT` is composed strictly once per frame at either mini-card or canvas dimensions. Returning to Grid-only view restores the sheet in its previous collapse state.
- **Omitted where no auto-chart applies:** Tables with no auto-generated hero chart, unrun step previews, typed SQL previews, panel-tile grids, and Model-behind-grid peeks omit the sheet.

## A closed row

A closed row is 25 points tall, divided by hairlines and drawn with no border, its figures right-aligned in tabular numerals (`column_explorer/row.rs`). From left to right:

- **The shared column mark**, painted by `column_mark::ColumnMark` (`MarkShape::Inline`) with the same FineType glyph and kind colour the grid header band draws (`docs/grid-columns.md`). Hovering the glyph gives the whole FineType type and the storage type; the name cuts short with an ellipsis and shows whole on hover.
- **A picture of its values**, by the column's shape:
  - a number: a 24-bin histogram folded from the profile's distribution, on a hairline baseline, with a zero line when the range spans zero;
  - a date, time or timestamp: a 24-bin histogram of its span;
  - text, a category or a true/false column whose leading value holds at least one row in twenty: that value's share as a bar beside the rest;
  - any other text: a bar as long as the distinct values are a share of the non-null rows;
  - one value in every non-null row: a full-width soft fill, the value on hover.
- **A summary**: a number's range through its representation (`-1.3k..14k`); a date's range or span (`5 days`); the leading value and its share (`\N 21%`, the empty string as `(empty)`); the distinct count in at most three figures (`7.68K`, with `~` before an estimate); `1 const` for one value.
- **The share of rows not valid**: a muted `-` when every row is valid, otherwise the share of rows that are null or fail their type, rounded as the receipt rounds (never `0%` or `100%` unless exact), and never clipped.

A row with no picture says why in words: `all null`, `no rows` over a table with none, the storage type of a nested or binary column, and the range (`2024-01-01..2024-12-31`) of a date column the profile gave no bins. No row draws an empty box. A leading value that is one of the strings sources write for a missing value (`\N`, `NA`, `N/A`, `NULL`, `null`, `None`, `NaN`, `-` or the empty string, matched exactly) is drawn in the sentinel ink, so it is not read as data.

Rows the scroll leaves off screen are neither laid out nor painted, so a table of hundreds of columns costs what the visible rows cost. While a row has keyboard focus, the Up and Down arrow keys move focus across the whole kept list (stepping past open cards and clamping at the first and last row) and scroll the focused row into view, so a keyboard reader can reach off-screen columns without using the filter box. Focusing a partially clipped row with Tab scrolls it into view as well, while wheel scrolling over a focused row stays where the reader moved it; arrow navigation stands down whenever an overlay owns the keyboard.

## An open card

A click on a row, or Enter or Space on a focused one, opens its card beneath it, and a second click closes it. Several cards may stay open. The click also selects the column, as a click on a column does elsewhere in the window, and the rail stays on Columns (`column_explorer/row.rs` handles the click; `column_explorer/card.rs` draws the card).

Every card opens on a header strip tinted in its column kind's wash, carrying the shared `ColumnMark` inline glyph and title beside the FineType leaf and storage type, the distinct count, and the valid, null and failed counts. Under it, one of four bodies:

- **A number**: the `auto · linear · log · symlog` switch, a step histogram with hairline gridlines and a dashed zero line when the range spans zero, a rug of the values under it, a quartile ladder (a p5 to p95 line, a p25 to p75 bar and a median notch), and `min`, `max`, `p5`, `p25`, `median`, `p75`, `p95`, `mean` and `sd`. Rug and ladder use the bars' own x mapping.
- **A date, time or timestamp**: a 24-bin histogram, the span in words (`Spans 5 days`), and `earliest`, `latest`, `p5`, `p25`, `median`, `p75` and `p95`.
- **Text, a category or a true/false column**: up to ten values, each with a bar in proportion, its label (cut short, whole on hover), its exact count and its share of the rows; then a hatched `Other (N values)` row when other non-null rows remain, and a `NULL` row when there are nulls. The rows add up to the table's rows. A string that reads as `NULL` is drawn in quotes, so it is never taken for SQL NULL, whose row says `Rows with no value (SQL NULL)` on hover.
- **Words**, where the column has no picture: `Every row is null`, `The table has no rows`, `<storage> values have no picture` for a nested or binary column, and `From <earliest> to <latest>` for a date column the profile gave no bins.

## Filtering, sorting and examples

A header strip sits above the rows.

- **`Filter columns…`** keeps the columns whose name, FineType leaf or FineType title holds the typed text, ignoring case, and says `No columns match` when none does.
- **The sort words** `Source`, `Name`, `Valid` and `Distinct`. A click sorts by that field ascending; a click on the active field flips it; `Source` ascending is the table's order. `Valid` sorts by the share of valid rows and `Distinct` by the distinct count. Columns with no value for the field stay last either way, and ties keep the table's order (`column_order.rs`). The sort is kept per document as `grid_sort` in the workspace's `Recent` record; a saved `median` or `range` sort, which no longer exists, reads as `Source`.
- **`Examples`**, filled while it is on, puts one value from each column in each closed row in place of its picture: the first non-null value the profile's scan reached (`ColumnProfile::example`), cut short, whole on hover. A row whose picture is words, or whose column gave no value, keeps what it drew. It is one choice for the window, held for the session and never saved.

A change of sort or filter puts the scroll back to the top. At the rail's 220-point minimum width nothing in the strip, a row or a card overlaps or is clipped to nothing. Each control has a name the accessibility tree reads.

## Filtering by a column's values

A click on a value in a category card, or a drag across a number's or a date's histogram, narrows the grid's rows, every chart crossfiltered with them and every other column in the tab. What is chosen is held in `ExplorerFilterState` (`explorer_filter.rs`) on the document.

- **A value row.** A click chooses the value and a second click lets it go. Several values of one column are any of them (`"iata" IN ('LHR', '\N')`); SQL NULL is `IS NULL`, apart from the text `NULL`; a quote in a value is doubled and a backslash is kept as it is. A chosen value is washed and marked, and the values not chosen are drawn quieter. `Other` is not one value, so it takes no click, and a card of words (`Every row is null`, say) has no rows to click. A chosen value that leaves the ten listed stays listed, with no count.
- **A histogram.** A drag snaps to whole bins and keeps the rows from the first bin's lower edge up to the last bin's upper edge, the last bin of the column closed so its largest value is kept. A click on a brushed histogram lets the range go. A date's range is written as a literal of the column's own type. The histogram is brushed on the bins it draws, so a card on `log` or `symlog` brushes those bins; a range that reaches its first or last bin takes the column's own smallest or largest value there, since the re-binned edges are a rounding away from them.
- **A card of words keeps a way out.** When the other conditions leave a filtered column no rows, or only nulls, its card has no value or histogram to click, so a line under the words, `Clear this column's filter`, lets that column's filter go alone. A held range the picture no longer reaches paints no brush.
- **Columns are joined by `AND`**, with the grid's `where` and any selection on a chart.
- **A filtered column leaves its own filter out.** Its row and card describe the rows every other condition keeps, so the values not chosen stay on screen to be chosen next, and its `log` picture is read over those rows too. Every other column describes the rows the whole filter keeps. Its share of rows not valid is carried to those rows too (`ShownRows::facts`). This is the one place the tab and the grid's header band differ: the band's tile for a filtered column describes the rows the grid shows.
- **The filter bar** is drawn under the sort words while the tab's filter or a chart's selection holds: `Filtered by` followed by shared `ColumnMark` chips (`MarkShape::Chip`) for active filtered columns (or plain `Chart selection` / `Reading the filtered rows…` when a chart selection or loading state holds), `Keep as a step` (a filled primary `meridian_egui::Button` while active and keepable) and `Clear filter` (a quiet `meridian_egui::Button`). `Keep as a step` is offered by the predicate the chart toolbar and the status band offer it by (`ChartDoc::can_keep_selection_as_filter`); where that refuses, over a filter already saved as a step say, it is drawn dimmed, takes no click and says why on hover. While the rows are read it says `Reading the filtered rows…`, in place of the band over the rows, so a click does not move the rows down and back. A filtered column's closed row is marked, and its grid column carries the wash a column named by the `Filter` carries.
- **`Keep as a step`** (also `Shift+W`) writes the filter into the grid's `Filter`, as it does a brush on a chart (`docs/grid-columns.md`), and lets the chosen values go, so the rows are not filtered twice. The tab then describes the rows the `Filter` keeps, the kept column included. **`Clear filter`** is Clear selection: it lets go of the tab's filter and any chart's selection, and the whole table's figures are drawn on the next frame from the profiles already held.
- **Where a card takes no click.** An unrun step's preview holds no table to filter, so each of its cards says `Run the step to brush its columns` under its picture. A statement on the statement form says `Close the statement to filter by a column's values` on hover, and rows no crossfilter selection narrows (a dashboard whose rows mark is not filtered by one) say `These rows cannot be filtered from here` the same way.

How the filter reaches the rows (`app/explorer_filter.rs`): it is published as the `column-explorer` contributor to every crossfilter selection of the document, beside the grid's own `where`, so the grid's rows, the status band's count and the charts follow it through the engine with no path of their own. Each frame the window checks that what is published is what is held (`ChartDoc::publish_explorer_filter`), so a session that was rebuilt or set aside carries the filter again.

How the figures follow (`filter_profiles.rs`, `MeridianApp::follow_grid_condition`): one read on a worker profiles the rows the whole condition keeps and, for each filtered column, that column over the rows the other conditions keep. It runs on the warm preview connection, which keeps the loaded file between reads, under the preview's size, memory and time limits.

- **Only while the figures are on screen.** A read is started while the grid's header band or the Columns tab is drawn, and one under way is stopped when neither is, so a brush on a chart shown alone profiles nothing. The frame that draws either again asks.
- **A drag waits 100 ms** after the pointer last moved before it is read, and a click is read at once.
- **A newer condition stops the read under way**, and an answer is tagged with the ask it was made for, so one that lands after its filter was changed, or after another document arrived, is dropped.
- **The last twelve answers are kept**, so going back to a filter already read reads nothing.
- **A read that cannot be made** leaves the whole table's figures under the whole-table notice, and is not tried again until the condition or the file changes.

## Where the figures come from

Every figure is the profile's (`ColumnProfile` in `brightfield-engine`), read by the same profile pass as the grid's header band: one aggregate pass and one streaming follow-up pass per 64-column chunk, within `SCANS_PER_SOURCE = 3` scans of a source. The moments, quantiles and 24-bin histograms, the leading values (up to ten `approx_top_k` candidates counted exactly) and the example ride that pass. A distinct count is exact where the pass re-checks a small one, and marked `~` where it is an estimate; it is never shown above the column's non-null rows.

The failed values a row and a card count are the table's facts: FineType checks up to 500 of a labelled column's values against its type, carried to the column's non-null values at that rate (`docs/grid-columns.md`, "The valid share"). Under a `where` the kept rows carry the table's rate, since a filtered profile has no type to check against.

The explorer itself (`column_explorer.rs`) is painting over profiles and reads no database. Everything a frame drew is returned as `ColumnExplorerDrawn`, so a test reads the frame from it rather than from a screenshot.

## A card on `log` or `symlog`

Each numeric card has its own scale switch. The choice is per card, forgotten with the card, and never saved. It resolves by `grid_scale::resolve`, a rule a generated dashboard's histogram tile starts from too (`docs/charts-and-dashboards.md`); the grid's header band has no scale switch:

- **`auto`** draws `log`, noting `log x`, when the column's skew is past 3 and its minimum is above zero, and `linear` otherwise.
- **`log`** draws `log` when the minimum is above zero, and otherwise `linear` with the note `linear: has zeros or negatives`.
- **`linear`** and **`symlog`** draw as chosen.

The profile's bins are equal widths in the column's own units, so a card on `log` or `symlog` draws the column binned again in that scale's space (`explorer_rebin.rs`). The bins are read on a worker over a second connection to the window's session, under the condition whose kept rows the card describes, so they cover the rows its linear picture covers; until they land the card draws the linear bins and says `Reading the column on a log scale…`. A `log` picture says how many rows at or below zero it leaves out, and a scale that leaves no row to bin says `No rows to draw on a log scale` (or `symlog`).

- **One read at a time, for a card that is drawn.** A second card waits behind the read under way, and the window draws again for a waiting card only when that read has landed. A read whose card is closed, or hidden behind Details or a shut rail, is stopped.
- **What an answer is kept against**: the session, the table, the data file's path, modified time and length (looked at only for a card that asks, at most once each 300 ms), the condition, the column, the scale and the column's linear counts and extremes, so a file rewritten under the window is read again. Answers every card on screen shows are all kept, so none is read twice; past 16, those no card shows go first.
- **A failure is kept like an answer**, said on the card (`Could not read the log scale: …`) and not asked again until the rows, the column or the scale change. A card the window cannot answer says why rather than that it is reading: while the window closes, or while its rows cannot be read as the read is to start (the session swapped out for a shelf's preview, say), which is tried again on each later frame.
- **Rows no connection keeps stay linear and say why**: an unrun step's preview, a statement other than a filter of the loaded table, and a document with no session or data file behind it. A statement that filters the loaded table is read over the rows its condition keeps. Rows the model pane opened in the grid, a table's or a join's, are held: each opens from a snapshot of its rows in the Protocol's `.grid` folder, which the window's session loads, so its cards are read again there.
- **A close never waits on a read.** A read under way as the window closes is interrupted until its worker has gone.

## What it replaced

The window used to show a table's columns in five places, each drawn its own way:

- the grid pane's `rows · list · charts` switch, whose `list` drew a line per column with a brushable sparkline and whose `charts` drew a receipt and histogram per column, with a pane-wide `auto · linear · log · symlog` switch beside it;
- a 340-point column list drawn beside the rows whenever the grid pane was at least 900 points wide;
- a resting column list under the spine, with `x` and `colour` chips on each row;
- the inspector's Fields section, listing the table's columns;
- the inspector's Encoding section, listing the chart's channels.

All five are gone, and with them the saved `grid_layout` and `grid_scale`. The grid always draws rows, the Columns tab lists the columns, and a chart's encoding is read and edited on the shelf. A layout file holding `grid_layout: list`, `charts` or `columns`, or a `grid_scale`, still loads; it opens on rows, and the scale is ignored.

Two faults of the retired `list` went with it: it could leave out a column typed an ISO date, and switching the pane away from `rows` greyed Filter rows and Sort rows. The Columns tab lists every column whatever its type, and since the grid is always on rows, the two row commands stay available whichever tab the rail shows. `column_explorer::an_iso_date_column_is_listed_and_the_row_commands_stay_available` holds both.

Why: the five places drew the same columns with different figures, sorts and states, so a reader could not tell which to trust, and each took room from the rows or the chart. One list beside the grid, describing exactly what the grid's header band describes, leaves the grid to its rows and gives every table the same view.

The shelf keeps its mark, x, y and colour pickers, each a card hung from its cell while the cell is open (`docs/charts-and-dashboards.md`), since they are the only way to edit an encoding there. `z x`, `z y` and `z c` put the selected column on a channel from the navigator, and the ribbon's chart tab and the column menu do it from anywhere.

The retired `list`'s brushable sparkline came back as the cards' value rows and histograms ("Filtering by a column's values"). The grid's header still takes no brush.

## Rulings and their reasons

- **One rule for data.** The tab describes exactly the rows and table the grid's header band describes, so the two never disagree about a column on the same screen.
- **The tab follows the canvas, and a reader's pick stays.** A click on the node already on the canvas keeps Columns, because the reader is still looking at that table; a pick of any other node that leaves the canvas where it was shows Details, since the Columns tab still describes the canvas's table and the picked node's details are in Details.
- **An ask borrows Details and gives the tab back** once nothing is still asking, so an operation does not leave the reader on a tab they did not choose. A tab the reader picks during the ask is the one they chose, so it stands.
- **Keeping a step reopens a shut rail**, as every growth of a Protocol does, rather than making Keep a special case.
- **A row's click also selects its column.** The retired lists were how a column was selected for the shelf, the ribbon and the column menu, so the tab carries that on.
- **Sort is kept per document, scale per card.** The sort is how a reader arranges a table they come back to, so it is saved with the document; a card's scale is a look at one column, so it goes with the card.
- **Quiet text is in the secondary ink.** The muted ink measures 4.08:1 on the light ground, under the 4.5:1 text needs, so the tab's quieter words use the secondary ink.
- **Cards over rows no connection keeps stay linear and say why**, rather than drawing a `log` picture of other rows or reading the preview again. Rows the window does hold are read, a model's join included: its grid is a snapshot the session loaded, as a table's is.
- **Only the generated dashboard composes its hero alone.** Its other tiles were drawn only in the grid's list and charts layouts, so with those gone no surface draws them. A dashboard draft, a saved dashboard and an authored one compose their whole page, since the page is what the reader picked or wrote (`docs/charts-and-dashboards.md`).
- **A filtered column leaves its own filter out.** A card that described only the rows its own choice keeps would show one bar, with nothing left to choose next or to compare it with.
- **The tab's filter is a selection, not a step.** It narrows what is on screen and is gone with Clear; `Keep as a step` is the one way it becomes the grid's `Filter` and a step that can be saved, so a glance at a value never changes the Protocol.
- **It is one more contributor to the crossfilter selections**, rather than a second filter path, so `Keep as a step`, Clear selection, the status band and the charts treat it as they treat a brush.
- **A selection on a chart moves the tab's figures too**, since the grid's rows follow it and the tab describes the grid's rows.
- **Values are compared as the profile spells them**, against the column itself with no cast, so DuckDB reads the text as the column's type and the condition kept in the `where` reads as a person would write it.
- **A brush snaps to bins**, since the bins are all the card knows of the values: a range between two edges would promise a precision the picture does not have.
- **A card that takes no click says why**, and offers no pointer or hover that promises one.
