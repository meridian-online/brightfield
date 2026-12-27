# Changelog

What each Brightfield release changes, newest first. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/) with the caveat the README gives: before 1.0, any release may change spec semantics, CLI arguments or rendering output.

A release's section here is its release notes. The release workflow refuses a tag that has no section, and publishes the section at the head of the GitHub release. It refuses one with entries still waiting in `changelog.d/`, too. To cut a release, bump `version` in `crates/brightfield-shell/Cargo.toml`, run `scripts/changelog.py gather X.Y.Z`, which moves those entries into a section for that version and today's date, and tag the commit that does both.

Releases before 0.1.6 predate this file; their tags and the commit history are the record of what they carried.

## [Unreleased]

Entries for the next release are files in [`changelog.d/`](changelog.d/README.md), gathered here when the release is prepared.

## [0.1.13] - 2026-12-27

### Added

- The Mac App Store edition now builds in DuckDB's PostgreSQL and MySQL extensions so Protocols reading from Postgres or MySQL run directly without switching to Brightfield Studio.
- Outcome-first Protocol grouping and folding: the Spine groups steps under uniform collapsible stage headers (`Acquire`, `Shape`, `Join`, `Model`, `Publish`, and custom stages), merges 1:1 `(Step, Asset)` rows, nests optional authored `group:` headers, and tucks mechanical ingest, key-cleaning, and publish-gate scaffolding into collapsible plumbing drawers beneath their outcome nodes with rolled-up warning and quarantine badges.
- Default stage and group tile folding for large Protocols (`> 8` non-plumbing steps) with explicit neutral-ink stage eyebrows and kind badges on open Graph cards, stacked tiles for collapsed stages and groups, shared fold state across Spine, Graph, and Model view (`Compact` and `Expand all`), and automatic expansion of collapsed folds enclosing failed steps.
- Non-destructive Workflow Graph filtering and lineage focus: quick-chip filter header (`Find step or table...`, stage chips, contextual kind chips, `Warnings` toggle, and one-click `Upstream` / `Downstream` / `Both` dimmed lineage focus), hidden-match pills on collapsed tiles and drawers, and a compact Spine `Filter` strip when viewing a Protocol's Grid, Chart, or Step pane.
- Narrow the Protocol graph with structured selectors in the filter box (`+name+` for upstream and downstream lineage, `N+name+M` for hop depth, `@name`, `op:`, `step:`, `stage:`, `group:`, `tag:`, `kind:`, `status:`, `*` wildcards, space-separated unions, and comma-separated intersections), dimming non-matching assets while keeping matched operator and validation shield edges at full ink and reporting invalid or unresolvable selectors inline.
- Press `f` over a Protocol's graph to bring the whole of it into view, and again to return to full size. A graph drawn small shows each node as its name, tinted by how its step ran, and a very small one shows its stages.
- An idle Protocol graph now moves a subtle dot along each edge in the direction data flows while the window is focused, stopping cleanly when the window loses focus or Reduce motion is enabled so static arrowheads remain as the still frame.
- Added a **Protocol canvas** preference (off by default) in Preferences to show a gentle moving vector field behind the Protocol graph.
- Expanded SQL CTE cards on the Protocol canvas now show their column count from DuckDB `DESCRIBE` and an estimated row count from `EXPLAIN` (marked as `~N rows (est.)`), and selecting a CTE lists its columns and types in the Inspector without running or materialising the CTE.
- Clicking a step in the spine opens it on the canvas. A SQL step opens in an editor with a live preview of its rows, and `⌘S` keeps the edit; in a restricted Protocol it is read-only, with no preview. An operator step shows its values, and a check or measure step shows its result. `s` on the Protocol graph picks the step that makes the selected table and marks what it reads and writes.
- The Versions panel can now switch to the Protocol's own versions (`p` in the panel, the switch at its head, or `Protocol versions` in the palette) and step the Protocol back to an earlier version, restoring each step's recorded SQL and `model.ossie.yaml` together and rolling the folder back if reopening fails.
- Step settings, in the Inspector's Step section and a step's menu in the spine, sets how often a step is tried, its time limit, when it is skipped and its description. The Step section shows which attempt the last run ended on and why a step was skipped.
- A Protocol that declares parameters has a Run parameters section in the Inspector. A value typed there is used by its next runs and never written to the Protocol file, and the Run log names the value each run used.
- A saved filter's condition is edited in the Inspector's Step section. The filter's rows preview as you type, and Save writes the condition into the same step.
- Protocols now show a warning banner naming any file beside `arcform.yaml` that a run recorded as a possible synced-drive copy, and clear it once a later run finds none.
- Reference-data join suggestions in the Model inspector, Column inspector, and open Column Explorer cards: when a column matches a hosted reference dataset from Meridian's open lake or bundled country boundaries, Brightfield matches values locally on your machine (tidying common postcode, ZIP, and code formats), shows the matched column, match share, columns gained, licence, and download size, and records ordinary reproducible Protocol steps with single-action Undo when accepted.
- A **Reference datasets** switch in Preferences (`Online` / `Offline only`) controlling automatic background refreshes of the compact reference-dataset index, backed by an embedded offline copy.
- Publish tables directly from the window with four file-publishing forms under Publish: Write a file, Write a CSV or delimited file, Write a JSON file, and Write a columnar file or lake table (Avro, ORC, Apache Iceberg, and Delta Lake). Each opens the destination picker for local files or cloud object stores, previews the rows to be written without writing to disk, records the step through arc on Save, and supports editing saved steps in place.
- Export Parquet files with custom schema metadata and optional JSON descriptors using Export to Parquet under Publish, with destination picking for both the Parquet output and descriptor paths.
- A step recorded with arc's new `write-file`, `write-delimited`, `write-json` or `write-columnar` operation previews the rows it will write. Only Run writes the file.
- File-writing steps now display a post-Run output summary in the Inspector's Step section showing the written destination, byte size or directory file count, and a **Reveal in Finder** (local) or **Copy URI** (remote) button once fresh or up to date, alongside a clear preview banner before Run.
- Window forms for fetching files over HTTP and HTTPS (including POST, PUT, and PATCH requests with inline or file request bodies and Keychain-backed headers), discovering links on a web page, and paging REST and application APIs with `dlt` and Keychain credential pickers.
- Window forms for fetching files from, listing, and uploading files to S3, Cloudflare R2, Google Cloud Storage, Azure Blob, FTP, SFTP, and WebHDFS, integrated with the remote destination browser and saved credential sets.
- Window form and live local preview for extracting rows by XPath from saved HTML and XML files (`read-elements`).
- Six more kinds of file can be read into a table from a form: YAML files (`ctrl-y`), web-server access logs and syslog files (`ctrl-e`), OpenDocument spreadsheets (`ctrl-u`), Google Sheets (`ctrl-h`), the repeating records of an XML file (`ctrl-i`) and a table on a web page (`ctrl-f`). Each is also on the Connect tab, in the Protocol menu and in the palette. YAML, log, OpenDocument and XML files on your computer preview as you fill in the form. A Google Sheet and a web page's table are read when you press Run.
- Four new steps in the palette and on the Connect tab: "Unpack an archive" (zip, tar and gzip), "Read a SAS, SPSS or Stata file", "Read the text of a PDF" and "Read a Windows event log". The three readers name their table after the file until you type a name of your own, and add `_2` when the Protocol already has a table of that name.
- Brightfield runs `opendal_fetch` steps, which copy a file from S3, Cloudflare R2, Google Cloud Storage, Azure Blob or HTTPS into the Protocol's folder. Earlier releases opened such a Protocol but refused to run it.
- The Credentials sheet has templates for Google Cloud Storage and Azure Blob.
- The Add sources sheet sorts a folder with the newest first (`s`), and typing a name after `/` finds it in the folder.
- Copy the cell under the grid's cursor with ⌘C, its row with `,`, its column with `|`, or every row the grid shows with `*`. Each copies the stored values as tab-separated text, ready for a spreadsheet.
- Paste a table with ⌘V. Brightfield shows the table on the clipboard, then saves it as a CSV file in the Protocol's folder and adds it as a source.
- Mark rows in the grid as selected (`1`), flagged (`2`) or starred (`3`), or mark every row a filter shows (`4`). Marks are counted at the grid's foot, can be shown on their own (`5`), and are kept in the Protocol's folder, so they are there after a run and when the Protocol is opened again.
- SQL typed in the palette completes names as you type: the Protocol's tables after `FROM` or `JOIN`, and the columns of the tables the statement reads everywhere else. `Enter` or `Tab` takes a name, `Esc` closes the list, and `Ctrl+Space` lists the names before a letter is typed.
- SQL typed in the palette previews the CTE or subquery the cursor is in: the grid shows that part's rows and column statistics, and the line above the grid names it. The query the cursor is in is shaded and the name or expression under it is boxed. Cmd+Enter still keeps the whole statement.
- The Model view marks a table's role as marginal when the evidence for it was thin, in the list, on the diagram and in the inspector, which also lists the score of each role.
- Under the Model view's summary, a line says how much of the data the model was found from and where the column types came from.
- A table combined from several files can be split back into them, with Split in the inspector or Shift+S. Its joins carry over to the separate tables, and Rediscover does not combine them again.
- Spec-declared `menu`, `slider`, `search` and `table` inputs now draw directly on the chart page at the positions laid out by the spec, backed by framework-free models in `brightfield-model`.
- `input: menu` supports data-derived options with a leading **All** entry, `{ value, label }` objects, `null` and list values, `listMatch` (`any` and `all`), initial `value:` filtering on open, and dynamic `filterBy` option refreshes.
- `input: slider` supports `select: interval` and `select: point` alongside scalar parameters, derives missing `min`/`max` bounds from DuckDB (honouring `filterBy`) with a default step of 1/500th of the range, and shares coalesced drag state with the controls rail.
- `input: search` supports `contains`, `prefix`, `suffix` and `regexp` matching, `field:` overrides, `filterBy`-aware autocomplete queries, and coalesced typing.
- `input: table` supports batched incremental scroll loading (`rowBatch`), header-click sorting with Cmd/Ctrl-click reset, per-column `columns`, `width`, `maxWidth`, `height`, `align` and `header` options, `filterBy` reloads, and pointer-stillness row hover selections (`PointSet`).
- Standalone input-only specs (such as a bare `input: table`) now compose and display cleanly without requiring a plot mark.
- A chart file can declare pan and zoom on its plots with `pan`, `panX`, `panY`, `panZoom`, `panZoomX` and `panZoomY`, naming axis selections (`x`, `y`) and column overrides (`xfield`, `yfield`).
- Plots that share an axis selection move together when a pan or zoom settles, and views filtered by that selection narrow to the visible range.
- **Reset view** clears pan and zoom axis selections and returns every linked plot to full extent.
- A chart file whose marks name `fx` or `fy` draws a grid of small charts, one for each value of the column, all on the same axes.
- A chart file can pick rows by hover: `nearest`, `nearestX` and `nearestY` choose the row nearest a resting pointer, and let it go when the pointer leaves the plot.
- A chart file can pick rows by dragging a rectangle over the marks with `region`. Drag the rectangle to move it, and click off it to clear.
- `toggle`, `toggleColor` and `toggleZ` choose the clicked mark's own values. Hold Shift or Command to add another or take one away.
- A plot answers every click, brush and hover its file declares, and not only the first.
- A number on a chart's x or y can be drawn as its average, total, smallest, largest or count for each group, chosen on its own cell of the chart shelf, which names the one in use (`wind, average`). Bars start on the average; dots, lines and areas draw every row until you choose a summary. `y: { count: column }` in a chart file now counts the rows that hold a value.
- The choice of average, total, smallest, largest or count on a chart's x or y is offered only for a column of numbers, even when a filter leaves the chart with no rows. A chart file's own count of a column of names still shows, and says why it does not change.
- A text mark on a chart has a label cell on the chart shelf (`t`), and a dot has a size cell (`s`). Add a layer over bars and make it text, and each bar carries its value; put a number on a scatter's size, and it sizes the dots.
- A text mark can print an average, total, smallest, largest or count for each group, such as `text: { avg: wind }`.
- The mark's size and opacity are set on the chart shelf: `Tab` on the mark cell's list turns to its settings.
- Setting a chart axis's format on the chart shelf now offers to keep that format as the column's preference, so the grid, tooltip, Columns tab and generated tiles follow it without discarding unsaved chart edits.
- Colour's scale on the chart shelf offers `quantile` and `log` beside linear, diverging and steps on dot charts and choropleths. Quantile cuts the rows into nine colours of about equal count, or as many as you type.
- Add layer on the chart shelf offers the chart's own table, so a line can go over bars of the same data. It opens with `a` from the shelf as well as by a click, and the new layer starts on the first one's x and y. If the chart filters the table's rows, the new layer draws the same filtered rows.
- Marks now support Mosaic's `filter:` option as a column name or `{ sql: ... }` expression, drawing only rows where the filter holds while keeping scales across every row.
- Marks can now carry inline row arrays directly under their own `data:` key, and `text` marks support `frameAnchor` to position labels against the plot frame when `x` or `y` is absent.
- A chart file can give its rows under `data:` beside a `select`, and name a file's format with `type`, so a CSV can have any file ending.
- `export-png` draws a Protocol's charts and dashboards, as well as its panels.
- `export-png --theme light|dark` draws a chart, dashboard or panel in the dark theme as well as the light one, which stays the default.
- The Downloaded assets sheet shows how much space earlier versions of the example Protocols take, under Runtime artefacts, and Clear removes the ones you have not changed.

### Changed

- The downloaded and Homebrew app is now `Brightfield Studio.app`, so it reads apart from the Mac App Store's `Brightfield.app` in Spotlight, Launchpad, the Dock and Open With when both are installed. The `brightfield` command, `brew install meridian-online/tap/brightfield` and your settings are unchanged. Homebrew replaces the old app when it upgrades. If you installed from the disk image, delete the old `Brightfield.app` after you drag the new one in, unless it came from the App Store. A Dock icon kept from the old app needs adding again.
- The window's frame uses two tones: each region stands as a sheet on a darker ground with gaps between them instead of separator lines. The title band shows the Protocol's name as a quiet button that opens its Name and Location fields (`F2`), the ribbon drops from a stage's name, the console hides until opened from the status band's run status (`⌘J`), key hints move to hover and the Keys sheet (`?`), and at most one button on screen is filled at a time (`Run`, drawn filled only when a saved step is owed a run and no unkept filter or unsaved edits come ahead of it).
- When a ribbon tab's commands do not fit, the rest move into a `More` menu with their full labels, rather than shrinking to icons or keycaps.
- Banners, refusals and other notices are reworded in plain language that says what to do next.
- In the Mac App Store edition, Run asks for access to a folder outside the Protocol's own that one of its steps writes a file to, before the run starts. A Protocol opened from elsewhere no longer fails part way through a run for want of that folder.
- Upgraded FineType to `v0.6.71`. Opening a CSV or Parquet file with typed columns is faster, since FineType no longer rebuilds its value checks for every value, and six more timestamp formats are recognised.
- Every Protocol graph, including shipped starts and data-file Protocols, is now drawn from arc's reading rather than a separate SQL reader.
- Updated Protocol Graph keyboard shortcuts: `/` now focuses the Graph filter search in place of the retired node-jump overlay, `za` toggles stage, group, family, and CTE folds, `Enter` expands a focused folded tile or opens a node, and `Escape` unwinds filter search focus, active filters and lineage focus, and the Steps sheet in order.
- The ribbon's Connect tab and the Protocol menu say Add sources, not Read a file, and `⇧A` opens the sheet from the grid of a Protocol with one table.
- Dropping or opening a folder with two or more top-level data files (not counting `.json` files) now opens the Add sources list on that folder's own files first, whether or not any of them join, and loads only the ticked files. Every top-level data file starts ticked except `.json` files, which appear unticked so you can include them explicitly; folders with one readable data file skip the list, and both editions list the dropped folder itself rather than its parent so the Mac App Store edition no longer opens an empty Add sources sheet when it cannot list the parent folder.
- The spine shows a source file's path from `~`, in the case the file has.
- The grid's compact header band names each column's type by its title on a row of its own.
- While SQL you type is incomplete or has an error, the grid fades the last rows that worked, so you can tell they are from the earlier statement. A statement that returns no rows now says so.
- Typed SQL is answered sooner after each pause: Brightfield works out whether a statement is a filter itself, instead of starting a separate process each time.
- The rows of a SQL statement typed in the palette follow the typing sooner: it is read once the text rests for 100 ms, down from 300 ms. DuckDB's reason for refusing a statement still waits for 300 ms, so it does not flicker while you type.
- With the YAML editor focused, the Inspector offers **Save file** and, where there is a Protocol to save, **Save Protocol**. The palette lists the same two saves as **Save editor changes** (`save-spec`) and **Save** (`save-protocol`); `save-spec` used to save the Protocol there and now writes only the editor's file.
- A chart shelf's lists of columns, marks and settings open as a card on the cell you click, over the plot, rather than under the spine in the navigator rail.
- Each mark on a chart is a layer you edit by itself, including two marks a chart file draws over one table, such as an area with a line along its top. A column put on one no longer moves the other.
- On a plot that declares pan or zoom without a brush, a plain drag pans it; beside a brush, plain drag brushes and secondary drag pans.
- A plot that declares pan without zoom ignores wheel scroll, and a single-axis pan or zoom moves only that axis while holding the other axis steady.
- A click chooses the bar, dot or shape under the pointer. A click on empty space beside a bar now clears the choice, where it used to choose the bar's row.
- Hexbin and raster tiles now start their colour ramps and legends at the lowest drawn value rather than zero, matching dot tiles with a numeric fill.
- In a generated dashboard, the histogram of a column with a long right tail, no zero or negative values and a maximum at least ten times its minimum now opens on a log axis, so its rows spread across the bars instead of piling into the first few.
- A label moved off its place with `dx` or `dy` has room inside the plot, so the figure over the tallest bar is no longer cut away. A chart that already has such labels is drawn slightly smaller to make that room.

### Fixed

- Brightfield no longer links the private macOS window blur functions that App Review refuses in a Mac App Store build. Brightfield never used them.
- Quitting while background work is still running no longer crashes, and macOS no longer stops the next launch to ask about reopening windows after an unexpected quit.
- While a macOS folder picker sheet is open, the controls behind it no longer take clicks.
- Choosing Keep when macOS asks about making Brightfield the default app no longer shows "The file couldn't be opened" for each kind of file. The banner says which files kept their app and how to change that, and the question says beforehand to choose Use.
- In the Mac App Store edition, a file added from Downloads is recorded and shown by its own path, not one inside Brightfield's sandbox container.
- In the Mac App Store edition, a Location typed from `~`, such as `~/Work`, is in your own home folder rather than in the app's private folder. The panel that allows access to a folder opens on your home folder too.
- In the Mac App Store edition, "Trust a folder above it" offers folders up to your home folder, and no longer the folders above it.
- Closing Brightfield removes the temporary folder it wrote generated charts to. Before, each run left one behind.
- Opening the first file in a session no longer waits while Brightfield cleans up stored column records for previously deleted files.
- Preferences takes a folder that holds the current Protocols folder, so a subfolder chosen by mistake can be set back to its parent. The Protocols already inside it stay where they are.
- `export-data` finds a chart or dashboard in `charts/` and `dashboards/` as well as a panel in `panels/`, as `export-png` does. A dashboard writes every table its charts read. A name more than one folder holds now needs its folder in front.
- Opening an unfamiliar Protocol on the command line by its `arcform.yaml` now opens restricted with the Trust band until you trust it, matching opening the Protocol by its folder.
- Previews no longer contact database servers or write to attached databases (including local SQLite and DuckDB files), and opening an unrun table backed by a database server now shows which database it reads and prompts you to click Run.
- Adding a local data file to a Protocol that also declares a password-protected database connection now previews and loads the new file without asking for database credentials.
- Opening a Protocol of your own files, adding a file or a join to it, or looking at a table no run has made no longer runs its `parquet_export`, `datapackage_describe`, `ducklake_write`, `ducklake_publish` and `lake_descriptor` steps. Only Run writes or publishes their files.
- Opening a Protocol of your own files, adding a file or a join to it, or looking at a table no run has made no longer runs its `COPY ... TO` and `EXPORT DATABASE` steps. Only Run writes their files.
- Opening a Protocol now leaves out steps that read an unwritten export through a leading-wildcard glob (such as `read_csv('*.csv')`) and `command:` steps or hooks that name an unwritten export without declaring `depends_on:`.
- A step that makes a table and writes a file no longer runs twice when you open the Protocol and then Run it. Before, a plain `CREATE TABLE` failed on the table already there, and an `INSERT INTO` added its rows again. Such a step now waits for Run unless it rebuilds its tables from scratch.
- Two Brightfield processes opening the same gallery start for the first time no longer run it at once, where the second could delete the database the first was writing. The second waits, then opens on the first one's run. A Run and a preview of one Protocol folder in two processes take turns too.
- Adding a source to an open Protocol no longer freezes the window while the data loads.
- Clicking Add sources on the Connect tab over a one-table Protocol now shows its keyboard shortcut reminder in the status band.
- After pasting a table as the first source of a New Protocol, pressing `A` in the same window now opens Add source on the renamed Protocol folder with the pasted file listed, instead of an empty folder that no longer exists.
- A CSV, TSV, Parquet, JSON or Excel file added from a folder named like `data [2024]` loads its own rows. Before, a folder beside it whose name fitted the brackets, such as `data 2`, could be read in its place without an error. A load step saved before this keeps the path it has.
- Opening a data file whose name contains capital letters no longer collides on case between the manifest's `produces:` entry and its load model.
- Opening the step that loads a CSV, TSV, JSON or Excel file now shows the rows it loads. Before, it showed `Parser Error: CREATE TABLE AS requires a SELECT clause`. A step that loads from a SQLite or DuckDB file says why it has no preview.
- The step pane's live preview now uses the run parameters typed in the Inspector's Run parameters section and refreshes automatically when a parameter changes.
- Step previews now read table names with accented or other non-ASCII letters whole instead of splitting them when checking in-place mutations and prefix tables.
- Step settings no longer rewrites an untouched block-scalar `command: |` precondition or blocks saving and running a step with a multi-line command precondition when only other settings change.
- A SQL step that only inserts rows into a table now shows on the Protocol canvas wherever Brightfield reads the step's SQL itself, with what it reads wired into the table it fills.
- Clicking a step in the navigator rail of a Protocol with a Model now opens that step's pane, with `Model` one click away in the breadcrumb.
- When a Protocol opened on the Model view is missing secrets, every Run button, shortcut and menu item is greyed with the same reason.
- Run in the model window now greys with its reason whenever a step that would run reads a secret, even when every secret is already supplied, and stays available when an unsupplied secret's step is fresh and will be skipped.
- A step you have kept and not saved says `not recorded` on its row in the spine again, in place of its row count.
- The Inspector's **DATA** run-state field now reflects local edits (`stale`) after editing a saved step in place, instead of continuing to show `fresh` from the prior run.
- The Protocol inspector now displays an asset's content hash beside its row count and size when the run recorded one, and omits the row when none was recorded.
- Protocol graph tiles now draw their amber degrade badge whenever a node carries an issue regardless of node kind (including Table and Internal nodes), omit it when an Opaque chip carries no issue, and fall back to the corner badge when a card's warning pill label is blank.
- Protocol warning badges on Graph cards, Spine rows and collapsed tiles count each distinct warning once instead of double-counting warnings shared by a step and its output table.
- A Protocol's `Warnings` filter keeps the table or statement a warning is about, with the step and any folded stage, group or drawer holding it, and no longer keeps the step's other tables. Its count matches.
- A publish validation gate stays in its drawer even when its schema file sorts alphabetically before the data file it checks.
- Typing in the Protocol Graph search no longer loses keyboard focus to graph shortcuts when a run finishes or the Protocol lays out again.
- Opening the command palette with Space or the Keys sheet with `?` now starts with an empty search query rather than inserting the opening key's character.
- Toast notices now let clicks pass through to controls beneath them, and cap their width with wrapping so long messages do not span the window.
- A Protocol you have not trusted yet now shows the charts in its `charts/` and `dashboards/` folders, drawn from the results it came with. Before, only charts in `panels/` were shown.
- Opening a chart spec on its own (with no Protocol behind it) now describes the chart and its data sources in the navigator and console instead of reporting that a Protocol declares no assets.
- The notice that a folder opened as a Protocol gives the folder's name instead of its full path. With a long path, the notice covered the Join Profile's Quick Normalise buttons and took the clicks meant for them.
- In the Join Profile, the key clean-up options such as `Trim spaces` stay in view once one is on. The fixes bar took its height from the columns above it, which squeezed the options to a sliver; the panel now grows to fit the bar.
- The Join Profile offers a match in one click only where the other table's value begins the unmatched one, word for word, such as "Fiji" for "Fiji region" or "Solomon Is." for "Solomon Islands". Near spellings, such as "Togo" for "Tonga", now wait behind Choose. A value that has already matched is still suggested for other spellings of it.
- Joining columns that hold different kinds of value, such as a number and text, now names both columns, what each contains and a value that does not fit, in place of DuckDB's error over generated names. The message also shows when a working join is changed to one that cannot run.
- Join labels at the edge of the Model diagram are no longer cut off.
- Rediscover no longer freezes the window while it samples the tables. The Model view stays usable, its status line says when the sample has been folded in, and changes you make in the meantime are kept.
- After a run, the grid of a saved sort shows its rows in the sorted order, as its CSV and Excel exports already did. The grid of every table a run makes now follows the order the run stored its rows in.
- Wide tables in the data grid now cache natural column widths per held window and measure cold windows without shaping every held cell, keeping scrolling smooth on tables with 50 to 100 columns.
- Copying a binary (`BLOB`) column or cell from the grid now puts DuckDB's text representation on the clipboard instead of an empty value when the bytes are not valid UTF-8, while missing values still copy as empty.
- A table opens on its rows when none of its columns can be charted. Before, opening one showed an error in place of the rows, so pressing "6 failed rows" could lead to nothing.
- A SQL preview no longer gives a computed column the format of a source column with the same name: `SELECT share*100 AS share` reads `4500`, not `4500%`. A column taken as it is keeps its format under a new name.
- While a typed filter previews, the grid bounds its scroll to the previewed rows and shows their count at the foot (`first 128 of ... rows`), and says when rows cannot be shown.
- Text that does not parse yet, typed over a step's table, no longer makes the next preview load the data file again.
- Typed SQL parses without triggering a first-use download of DuckDB's JSON extension, so it works offline.
- `⌘S` in the YAML editor now saves the text into the Protocol when its chart has never been saved. It wrote only a temporary file, showed nothing left to save, and lost the text when the window closed.
- Text saved in the YAML editor while a new, unsaved chart is open is no longer lost. `⌘S` writes it into the Protocol, and until then the window stays marked unsaved and closing it keeps the text in Versions.
- Opening a tile from a Protocol's panel gallery, or changing an axis setting on the chart shelf, no longer freezes the window while the data loads.
- With a filter typed in the grid, changing a chart's scale, column or mark, or showing one of its versions, runs the chart's queries once instead of twice, unless a chart on the page has a fixed domain.
- The status band's mark count leaves out dashboard tiles that are not drawn.
- In a short window, a dashboard's tiles keep their column names whole instead of cutting them in half. A tile too short for its name leaves it out.
- Narrow chart tiles now keep their axis line and tick marks inside the tile instead of drawing backwards or overflowing when margins or axis insets exceed the available width.
- A chart keeps its place, axes and legend when a selection leaves it no rows. It used to disappear from the page until the selection changed.
- A whole-number axis over a narrow range no longer prints the same label on two ticks.
- Decimal number axes and the grouped column format no longer print scientific notation (such as `-1e+1` and `1e+1`) for ordinary values like `-10` and `10`.
- Hand-written or imported charts that summarise a column against itself (such as `x: wind, y: { sum: wind }`) now report an uncomputed-transform notice instead of silently drawing the group value on the summary axis.
- A bar over several rows that share a category ends at their total, as Mosaic draws it, where it stopped at the largest row. Rows below zero stack downwards, `sort` and `limit` rank and keep whole categories, and a table too large to draw row by row is added up rather than sampled.
- Raster, heatmap, contour, and density marks now bin numeric axes within the plot's explicit `xDomain` and `yDomain` and exclude out-of-domain rows rather than spreading over the full table extent.
- A raster, heatmap or contour over a date or time column is drawn, on a time axis.
- A regression line with a named colour, such as `stroke: steelblue`, is drawn. It was left out with an error about a missing column.
- A chart with more points than can be drawn at once now opens when its colour runs along a linear, logarithmic or stepped scale, or when it shares the plot with a hexbin coloured by count. Each point has the colour it would have with every row drawn.
- A chart whose file sets its own colours for a column of names, as the Palmer Penguins and Online Retail II examples do, no longer shows a warning on the chart shelf's colour cell. The chart was already drawn in those colours.
- The chart shelf's colour scale row now offers only the scales the chart's marks actually draw (for example, choropleths no longer offer diverging or stepped scales, hexbins no longer offer diverging, and cell, heatmap and raster charts stay on linear), and warns when a file sets a colour scale that those marks ignore.
- Editing a colour setting that came from `plotDefaults:` now saves cleanly, and changing one mark's encoding no longer drops a colour scale still used by another mark in the plot.
- A click on `columns`, `settings` or `set` at the top of a chart shelf list turns the list to it, as `Tab` does.
- The chart shelf names the mark drawn over a map's or chart's grey background marks, so the earthquake map reads `hexbin` rather than `dot`, and the mark list switches it between hexagons and points.
- Adding a layer from the chart's own table when the chart reads that table through a `$param` now marks the table as "on this chart" in the Add layer sheet and carries over the mark's `filter`, `filterBy`, `fx`, and `fy` onto the new layer.
- Adding a layer from another table to a chart that already has a brush no longer turns the brush onto the new layer's columns.
- A vertical brush on a layered chart whose y column shares a name with an earlier layer's x column now draws its committed band along the y axis instead of the x axis.
- A brush now filters on a plot whose first mark has no columns of its own, such as a frame drawn around a scatter plot. It uses the columns of the marks that have them.
- Brushing a chart over a `TIMESTAMPTZ` axis now filters using UTC bounds instead of shifting by the machine's local time zone.
- A brush or click whose selection the chart file does not list under `params` now filters the other charts, as it does in Mosaic, and no longer raises a note saying it is not declared.
- A colour legend filters by its plot's colour column when the plot's first mark is a frame or another mark in one written colour.
- A chart that reads its table through a parameter, as `data: { from: $data }`, draws that table, and draws the other one when the parameter changes.
- Charts and panels inside a Protocol that read their table through a parameter (`from: $data`) now supply the declared table and every table an input can switch to, and pass the chart check.
- A chart file's `where` and `select` on a data file are followed, so a chart draws only the rows and columns its author asked for.
- A chart file's `delimiter` and `sample_size` on a CSV are followed.
- A chart file that sets a loading option Brightfield does not use now says so in the window.
- A chart file that asks for DuckDB's map functions with `extensions: spatial` can use them in its data.
- A table is drawn as a map only when FineType labels a longitude and a latitude column, or two columns are named as them. Two ordinary measures whose values happened to fit degrees, such as a rating from 0 to 1 beside a duration of 60 to 180 minutes, used to draw one.
- A point map moved to an area with no points keeps its frame over the country outlines.
- Clicking a country on a choropleth whose table comes from a `$param` now selects its rows, the unmatched-rows note appears below the map, and a failed keyed map no longer reports a missing model relationship when one is recorded.
- In the Epoch AI example, the title over the bars of models published says that each bar covers five years, not one.
- The NYC yellow taxi example opens without a warning: its trip-distance histogram counts on a linear axis, where the bars can be compared.
- The USGS earthquakes example opens without a warning: its depth histogram counts on a linear axis, where the bars can be compared.

## [0.1.10] - 2026-12-20

### Added

- Mac App Store edition (`online.meridian.brightfield`) built for App Sandbox with folder grants (deferred until Save or New Protocol on first open), statically compiled DuckDB extensions (`excel`, `sqlite`, `httpfs`, `ducklake`, `spatial`, and `finetype`), and plain-text Brightfield Studio guidance when a Protocol uses a step outside what the Store edition can run.
- Opt-in usage telemetry: off until you choose **Send usage** on the front door or in Preferences (`⌘,`), backed by a random per-install ID, a local transparency log, and managed-preference opt-out.
- Stage ribbon (`Connect`, `Shape`, `Model`, `Publish`, and a contextual tab) that collapses to its tabs, shows keycap hints while holding `⌥`, and pairs with a bottom Console (`⌘J`) with live run logs and Problems, vertical open places above the spine, `⌘P` quick switcher, and an always-present status band.
- The right rail has two tabs, `Columns (N)` and `Inspector`. Columns lists every column of the table in the grid: its type, a small picture of its values, a summary and the share of rows not valid, filtered by name or type, sorted by source order, name, valid share or distinct count, with one example value per column on `Examples`, and click-to-filter column cards (histogram, rug, quartile ladder and statistics for numbers, histogram and quantiles for dates, exact top-value counts for text, and off-thread `auto`/`linear`/`log`/`symlog` re-binning). Inspector describes the selected column (including format overrides), chart reads and parameters (leaving chart encodings on the chart shelf), step values, or table checks and measures.
- Window operation forms across arc's catalogue (hide, rename, derive, derive-by-example, fill nulls, cast, filter, sort, limit, remove duplicates, summarise, join, append, reshape, correlate, SQL checks, acquire, JSON/NDJSON/columnar/XML sources, tokenise-text, and DDL), schema-driven operator forms with live validation, and in-place Edit step from the Step section or spine row menu.
- Direct Model-view join creation with collapsible join quality profiles and inline key cleaning.
- First-class chart nodes with a suggestion four-square on New chart, mark switching and multi-table mark layering on the shelf, adding saved charts to a dashboard, composition-time chart quality checks (zero-baseline and red-green palette), point maps over bundled country boundaries with named dense regions, interactive choropleths, and direct opening of authored `dashboards/` and `charts/` YAML files.
- Bound Markdown reports with live Typst preview in the window, offline PDF export on the Publish tab, and packaging in shared Protocol archives.
- Share menu beside Run to save a portable Protocol archive (carrying its last run's results and optional small sources) and export any table's rows as CSV or an Excel workbook (`.xlsx`).
- Hand-written Protocols open through arc's reading with standard marks on steps outside the open standard, and once trusted can be run and extended from the window.
- Downloaded asset packs manager with confirmation before large downloads, title-band progress and Cancel, and sandbox-safe storage inside the Store container.
- macOS Keychain secret store with explicit Protocol bindings and stdin run injection.
- Automatic macOS Dark Mode support and an Appearance setting in Preferences (`⌘,`).

### Changed

- On macOS the window's title bar gives way to Brightfield's own title band: the close, minimise and zoom buttons sit at its left, the band moves the window when dragged and zooms it on a double-click, and the open Protocol's Name and Location fields move up into it from the locator band.
- The macOS download and Homebrew cask take their own bundle identifier, `online.meridian.brightfield.direct`, so Finder's Open With lists them apart from the Mac App Store edition, which keeps `online.meridian.brightfield`. After upgrading, macOS asks again for access to the folders Brightfield reads, and the default app for CSV, Parquet and DuckDB files is chosen again, from Preferences (`⌘,`). Recents, trusted Protocols and window layout are kept.
- A data file's grid lives on the canvas beside its chart, shown and hidden by Split (`⌘\`). The ledger rail no longer has a Rows panel, and `⌘J` opens the console.
- A live standalone chart spec opened with no Protocol behind it (such as `examples/scatter.yaml`) stays one pane on open and toggles its live rows grid beside the chart on Split (`⌘\`), including from the command palette.
- The grid draws its rows alone: its `rows · list · charts` and scale switches, the column list beside the rows on a wide pane, the column list and `x` and `colour` chips under the spine, and the inspector's Fields and Encoding sections are replaced by the Columns tab and chart shelf. A saved layout that opened on list or charts opens on rows.
- The dashboard generated behind an opened table composes its hero chart alone, while a dashboard picked from New chart's suggestions draws its whole page (hero and tiles).
- Single-file opens default to a calm Grid, thin spine, and collapsed ribbon and console; the default-app prompt waits until after the first file open.
- A brush's bounds read in the digits one pixel tells apart (cut outward on a sweep and rounded on a move, clamped to valid map latitudes and longitudes) and commit only what the ink covers; while a chart selection narrows the grid, the grid's foot band offers `Clear selection` beside the row count, and the status band shortens its widest left-end line with an ellipsis. Brushing a column from the column lists is not available for now (`Keep as filter` keeps a chart brush as the grid's `where`).
- A chart error's banner says the engine's first line and how many more marks did not run, with the full error in the log.
- Upgraded DuckDB to `2.0.1` and FineType to `v0.6.69`.
- Opening saved Protocols, new data files, and grid scroll windows runs on background workers so the window stays responsive.
- Command palette ranks operations by arc's matcher, matches other tools' vocabulary, and keeps per-command frecency between sessions.

### Fixed

- A `where` over a model's table or join opened in the grid narrows the header band to the rows it keeps, as it does over any table.
- Dropping a file onto the Mac App Store window opens folder-grant and Protocols-folder pickers as sheets instead of aborting.
- A Protocol with an unreadable step file opens over its last run's tables and names the refused file, and a Protocol whose source folder was deleted reports the missing file instead of prompting for a folder grant.
- Intel macOS builds refuse to run under Rosetta on Apple Silicon and point to the Apple Silicon build.
- macOS menu items no longer hijack open-place and window shortcuts, and opening a data file inside another Protocol's folder announces which Protocol opened.

## [0.1.9] - 2026-11-21

### Added

- The macOS download is signed with Meridian's Developer ID and notarised by Apple, for Apple silicon and Intel. `Brightfield.app` opens from Finder with no Gatekeeper block, and the release page no longer asks anyone to clear the quarantine mark.
- Every open makes a Protocol. A data file, folder, workbook or database becomes a Protocol in the Protocols folder, `~/Documents/Protocols` by default, named after its first source (`earthquakes_2024`, then `earthquakes_2024-2`). The folder is a setting in Preferences (`⌘,`), which offers to move the old folder's Protocols when it changes.
- Open files the Mac's ways: double-click or Open With in Finder, drop onto the Dock icon or the front door, or `⌘O`, one panel for a file, a folder or a Protocol.
- Opening a file that already has a Protocol reopens it when that Protocol reads only that file and no other Protocol reads it; otherwise a sheet asks which.
- `⌘S` saves the Protocol from anywhere in the window. Making a Protocol, adding a source, accepting or dropping a join, and rename are kept at once; every other edit is a draft until `⌘S`. Closing the window, going Home, opening another Protocol, adding a source or quitting over a draft asks to save, close without saving or keep editing, and closing without saving keeps the edits as a version.
- Rename a Protocol from the window (`F2`) or its row on the front door, which renames its folder; move it with the Location field in the locator band. A Protocol moved in Finder is repaired when opened.
- `⌘N` makes a new, empty Protocol, asking where.
- `d d` removes a step from a Protocol's spine, and puts it back.
- `o` organises a Protocol's joins: tick a proposal to keep it, untick a join to drop it, and `Enter` applies the changes as the model pane's own Keep and Drop.
- The front door lists Recents and a tree of the Protocols folder, with each Protocol's run state. Brightfield's own previews are not runs: a Protocol only previewed reads "previewed, not run".
- Relaunching restores the Protocol that was open.
- The first launch from the app asks once whether to make Brightfield the default app for CSV, Parquet and DuckDB files, and Preferences does the same at any time. macOS confirms each kind of file itself.
- The sources browser adds files, folders and databases to a Protocol by key or by click: the places, the folder's list, and a preview of a file's first rows or of the joins dovetail proposes between a folder's tables, accepted with `Space`. The keys that apply stand along its foot. It opens from New Protocol, `⇧A` in a Protocol, an empty Protocol's Add source…, and over a folder whose tables dovetail proposes a join between.
- Drop a data file or folder onto an open Protocol's window to add it as a source, or drop a Protocol or a Protocol archive there to open it.
- Open in Brightfield: a `brightfield://open?url=<address>` link to a Protocol archive on meridian.online downloads it into the Protocols folder and opens it. `⌘O` and a drop open a Protocol archive too. An archive whose entries or paths leave its folder, name a path on another Mac, or pass 10,000 entries or 2 GiB is refused, and leaves nothing behind.
- A Protocol Brightfield did not make opens restricted: its steps and sources are shown and its charts draw from the results it carries, and nothing runs until it, or a folder above it, is trusted from the band over the canvas. Preferences lists the trusted folders, each with Remove.
- `⌘⇧U` (`untrust-protocol` in the palette) stops trusting the open Protocol and opens it again restricted. A Protocol a folder above it trusts stays trusted until that folder is removed in Preferences.

### Changed

- Homebrew installs Brightfield as a cask in place of the formula: `brew install meridian-online/tap/brightfield` puts `Brightfield.app` in the Applications folder and links a `brightfield` command into it, so the Dock and the terminal run the same install. `brew update` moves an existing formula install to the cask; where Homebrew does not move it, installing the cask stops and names the command to run first, `brew uninstall --formula brightfield`.
- A single CSV no longer opens as a bare file with its Protocol written beside it on Save. It opens as a Protocol made in the Protocols folder, and Save and Run write there.
- The front door lists a Protocol from the moment it is made, saved or not.
- The failed-values step and its table show on the spine only when they hold rows.
- The spine lists a Protocol's joined tables first, then the model step, a curve for each join, and the sources with no join under a heading.
- The model pane has the Protocol's spine on the navigator rail beside it, the model step selected. A click on a table's row opens its rows in the grid with the spine kept on the rail, and a click on the model step or another table's row goes back.
- A Protocol an agent wrote, or any other Protocol folder Brightfield did not make, opens restricted from the window until trusted. The first launch of this build records the Protocols Brightfield made before it as trusted, and one named on the command line still opens unrestricted.

### Fixed

- Opening the same CSV again no longer makes another Protocol of it each time.
- A Protocol whose folder was deleted or moved in Finder says so instead of writing the folder again on Save.

## [0.1.8] - 2026-11-02

### Added

- The front door offers six starts: Palmer Penguins, the USGS earthquakes of 2025, NYC yellow taxi trips, Online Retail II, Epoch AI's notable models, and a run of the EDGAR↔GLEIF crosswalk. The first five are arc Protocols that run on the first click and open their dashboard beside its grid; the taxi, retail and Epoch AI cards fetch their data over the network on that first run and say so.
- A filter typed in a dashboard's grid narrows its charts, as a brush on a chart narrows the grid.
- Open a folder of CSV, TSV or Parquet files, an Excel workbook, or a DuckDB or SQLite database. Each table is loaded by an arc Protocol with the file, sheet and row it came from, profiled by FineType, and cleaned through FineType's casts, with the values that fail a cast kept in a table of their own. The tables open on a model pane as a diagram, a list or the Ossie file, where the analyst keeps, drops and adds joins, sets each table's role, folds reference tables in, leaves tables out and retypes columns. Until dovetail is built in, no joins are proposed, and the analyst adds them by hand.
- Copy the chart under the pointer to the clipboard as a picture (`⌘⇧C`), or save it as a PNG (`⌘⇧E`), from the window or its palette.
- The compact header band names each column's FineType type by its title, with its icon where FineType's catalogue gives one.

### Changed

- Brightfield reads Meridian's open datasets at their new addresses on `openlake.meridian.online`, each under its publisher's namespace: the EDGAR↔GLEIF crosswalk at `library/edgar_lei.parquet`, SEC's company tickers at `sec/company_tickers_exchange.parquet`, GLEIF's LEI records at `gleif/lei.parquet` and NAICS at `census/naics_2022.parquet`. The crosswalk start and the EDGAR↔GLEIF Protocol read them there. The old flat addresses (`edgar_gleif.parquet`, `edgar.parquet`, `gleif.parquet`, `naics.parquet`) no longer change and will be retired no sooner than 90 days after this release, after which 0.1.7 and earlier cannot open those starts: upgrade before then with `brew upgrade meridian-online/tap/brightfield`.
- The California Housing card fetches the dataset from StatLib, where its authors published it, the first time it is opened, and says on the card that it needs the network. Brightfield no longer ships a copy, and the release's `examples/data/` holds a reduced copy of the EDGAR↔GLEIF crosswalk instead. The table now has all 20,640 block groups and the source's own nine columns, with rooms, bedrooms and households as totals rather than per-household averages.

## [0.1.7] - 2026-10-20

### Added

- An agent-written Protocol opens with its charts drawn, and from the command line its report exports to PDF and each of its panels to PNG or data.
- Type SQL in the chart palette: preview its result, then keep it as a step or as a filter.
- Apply a filter or a sort from the grid's cursor; it is recorded as a step of the Protocol.

### Changed

- A right-hand legend starts under its plot's title, so it no longer covers the title.
- The grid shows doubles, and the band shows its range, at two decimal places.
- The shelf's mark cell no longer shows a chevron, since it does not yet open a list.

### Fixed

- The EDGAR↔GLEIF crosswalk chart's colour legend is back, below the grid.

### Release

- A release whose packaged artifacts carry no DuckDB engine fails before it is published.
- The sealed release read-back opens a Parquet file, and refuses the artifact when it cannot.
- rustls is at 0.23.46, for four TLS advisories.
- A release tag must be `v` and three numbers matching the shell crate's version, with a section in this file; that section becomes the release notes.

## [0.1.6] - 2026-10-14

### Added

- The shelf band under the hero pane: a cell per channel showing its column, its key and its hue. Put a column on a channel from the Outline by key or by its chips, take the last one back with `u`, and Save writes each edit into the chart file as a change to one line.
- Settings lists for an axis and for colour: ticks, grid, zero, reverse, scale, range, format, title and tick count for an axis, and scheme and reverse for colour. Each part of an axis is a click target into its row, and Tab turns an axis's shelf list to its settings.
- Colour by a number column: sequential, diverging and quantized ramps, `colorScheme`, `colorDomain`, `colorRange` and `colorReverse`, with a legend placed right, below or nowhere and written into the chart file.
- Saved versions: each Save records a version of the chart file in arcform's local history, the ledger's Versions panel lists them newest first with what changed, and a chart can step back to one.
- The axis attributes `xDomain`, `yDomain`, `xyDomain`, `xZero`, `yZero`, `xNice`, `yNice`, `xReverse`, `yReverse`, `grid`, `xGrid`, `yGrid`, `xTicks`, `yTicks` and number and date tick formats.
- A cell cursor on the grid, moved with the grid's keys.
- Closing a window with an unsaved chart edit asks whether to save and close, close without saving, or keep editing.
- The design system's square look across rails, tabs, rows, the hover readout and the chart's menu and checkbox boxes.

### Changed

- The warning banner names a plot attribute, axis instruction, scheme or scale this build does not draw, rather than ignoring it.
- A numeric column's rug is drawn in the Outline's column list in place of its type.

### Fixed

- A plot's right-hand legend is drawn beside the plot, not past the edge of the page.
- An analyst's comment above a line that a reset removes is kept.
- The finetype extension stays byte-identical through a Homebrew install.
