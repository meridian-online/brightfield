# Changelog

What each Brightfield release changes, newest first. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/) with the caveat the README gives: before 1.0, any release may change spec semantics, CLI arguments or rendering output.

A release's section here is its release notes. The release workflow refuses a tag that has no section, and publishes the section at the head of the GitHub release. To cut a release, bump `version` in `crates/brightfield-shell/Cargo.toml`, move the items under `[Unreleased]` beneath a heading for that version and the date, and tag the commit that does both.

Releases before 0.1.6 predate this file; their tags and the commit history are the record of what they carried.

## [Unreleased]

### Added

- A number on a chart's x or y can be drawn as its average, total, smallest, largest or count for each group, chosen on its own cell of the chart shelf, which names the one in use (`wind, average`). Bars start on the average; dots, lines and areas draw every row until you choose a summary. `y: { count: column }` in a chart file now counts the rows that hold a value.
- A chart file whose marks name `fx` or `fy` draws a grid of small charts, one for each value of the column, all on the same axes.
- Outcome-first Protocol grouping and folding: the Spine groups steps under uniform collapsible stage headers (`Acquire`, `Shape`, `Join`, `Model`, `Publish`, and custom stages), merges 1:1 `(Step, Asset)` rows, nests optional authored `group:` headers, and tucks mechanical ingest, key-cleaning, and publish-gate scaffolding into collapsible plumbing drawers beneath their outcome nodes with rolled-up warning and quarantine badges.
- Default stage and group tile folding for large Protocols (`> 8` non-plumbing steps) with explicit neutral-ink stage eyebrows and kind badges on open Graph cards, stacked tiles for collapsed stages and groups, shared fold state across Spine, Graph, and Model view (`Compact` and `Expand all`), and automatic expansion of collapsed folds enclosing failed steps.
- Non-destructive Workflow Graph filtering and lineage focus: quick-chip filter header (`Find step or table...`, stage chips, contextual kind chips, `Warnings` toggle, and one-click `Upstream` / `Downstream` / `Both` dimmed lineage focus), hidden-match pills on collapsed tiles and drawers, and a compact Spine `Filter` strip when viewing a Protocol's Grid, Chart, or Step pane.
- The Downloaded assets sheet shows how much space earlier versions of the example Protocols take, under Runtime artefacts, and Clear removes the ones you have not changed.
- The Credentials sheet has templates for Google Cloud Storage and Azure Blob.
- Brightfield runs `opendal_fetch` steps, which copy a file from S3, Cloudflare R2, Google Cloud Storage, Azure Blob or HTTPS into the Protocol's folder. Earlier releases opened such a Protocol but refused to run it.
- A saved filter's condition is edited in the Inspector's Step section. The filter's rows preview as you type, and Save writes the condition into the same step.
- SQL typed in the palette completes names as you type: the Protocol's tables after `FROM` or `JOIN`, and the columns of the tables the statement reads everywhere else. `Enter` or `Tab` takes a name, `Esc` closes the list, and `Ctrl+Space` lists the names before a letter is typed.
- A step recorded with arc's new `write-file`, `write-delimited`, `write-json` or `write-columnar` operation previews the rows it will write. Only Run writes the file.
- Five forms for matching records and tidying contact details, each found from the palette (`Space`):
  - **Split US addresses** (`Ctrl+U` on a column) adds street number, street name, unit, city, state, ZIP code and nine other parts as columns, previewed as you set it up.
  - **Split international addresses** does the same for addresses from any country. It needs an address model that is downloaded once (763 MB, 1.9 GB on disk): Brightfield names it and its size once the step is saved, and Run asks before downloading.
  - **Standardise names and phone numbers** splits people's names into title, given, middle and family names, and writes phone numbers in international and national form with a valid flag.
  - **Match names to a reference service** looks up each value of a column in a service that answers the Reconciliation Service API, such as Wikidata's, and keeps the best match, its score and whether it needs review. The form says which column's values are sent and to which host.
  - **Score record pairs with Splink** takes Parquet inputs, a Splink settings file and a threshold. Running it needs Brightfield Studio: the Mac App Store edition cannot start Python.

### Changed

- With the YAML editor focused, the Inspector offers **Save file** and, where there is a Protocol to save, **Save Protocol**. The palette lists the same two saves as **Save editor changes** (`save-spec`) and **Save** (`save-protocol`); `save-spec` used to save the Protocol there and now writes only the editor's file.
- Updated Protocol Graph keyboard shortcuts: `/` now focuses the Graph filter search in place of the retired node-jump overlay, `za` toggles stage, group, family, and CTE folds, `Enter` expands a focused folded tile or opens a node, and `Escape` unwinds filter search focus, active filters and lineage focus, and the Steps sheet in order.
- In a generated dashboard, the histogram of a column with a long right tail, no zero or negative values and a maximum at least ten times its minimum now opens on a log axis, so its rows spread across the bars instead of piling into the first few.
- The downloaded and Homebrew app is now `Brightfield Studio.app`, so it reads apart from the Mac App Store's `Brightfield.app` in Spotlight, Launchpad, the Dock and Open With when both are installed. The `brightfield` command, `brew install meridian-online/tap/brightfield` and your settings are unchanged. Homebrew replaces the old app when it upgrades. If you installed from the disk image, delete the old `Brightfield.app` after you drag the new one in, unless it came from the App Store. A Dock icon kept from the old app needs adding again.
- Upgraded FineType to `v0.6.71`. Opening a CSV or Parquet file with typed columns is faster, since FineType no longer rebuilds its value checks for every value, and six more timestamp formats are recognised.
- Typed SQL is answered sooner after each pause: Brightfield works out whether a statement is a filter itself, instead of starting a separate process each time.
- The rows of a SQL statement typed in the palette follow the typing sooner: it is read once the text rests for 100 ms, down from 300 ms. DuckDB's reason for refusing a statement still waits for 300 ms, so it does not flicker while you type.

### Fixed

- A CSV, TSV, Parquet, JSON or Excel file added from a folder named like `data [2024]` loads its own rows. Before, a folder beside it whose name fitted the brackets, such as `data 2`, could be read in its place without an error. A load step saved before this keeps the path it has.
- `⌘S` in the YAML editor now saves the text into the Protocol when its chart has never been saved. It wrote only a temporary file, showed nothing left to save, and lost the text when the window closed.
- Opening a Protocol of your own files, adding a file or a join to it, or looking at a table no run has made no longer runs its `COPY ... TO` and `EXPORT DATABASE` steps. Only Run writes their files.
- Text that does not parse yet, typed over a step's table, no longer makes the next preview load the data file again.
- Joining columns that hold different kinds of value, such as a number and text, now names both columns, what each contains and a value that does not fit, in place of DuckDB's error over generated names. The message also shows when a working join is changed to one that cannot run.
- The USGS earthquakes example opens without a warning: its depth histogram counts on a linear axis, where the bars can be compared.
- The chart shelf names the mark drawn over a map's or chart's grey background marks, so the earthquake map reads `hexbin` rather than `dot`, and the mark list switches it between hexagons and points.
- On the chart shelf, colour's scale row now warns when a chart file asks for a `log` or `quantile` colour scale on a mark that does not draw one, such as a hexbin or a cell, and says the chart draws linear.
- Choosing Keep when macOS asks about making Brightfield the default app no longer shows "The file couldn't be opened" for each kind of file. The banner says which files kept their app and how to change that, and the question says beforehand to choose Use.
- A Protocol you have not trusted yet now shows the charts in its `charts/` and `dashboards/` folders, drawn from the results it came with. Before, only charts in `panels/` were shown.
- Opening the step that loads a CSV, TSV, JSON or Excel file now shows the rows it loads. Before, it showed `Parser Error: CREATE TABLE AS requires a SELECT clause`. A step that loads from a SQLite or DuckDB file says why it has no preview.
- In the Mac App Store edition, dropping a folder of tables lands on the Model diagram. An empty Add sources sheet no longer opens over it when Brightfield cannot list the folder it sits in.
- Join labels at the edge of the Model diagram are no longer cut off.
- The Join Profile offers a match in one click only where the other table's value begins the unmatched one, word for word, such as "Fiji" for "Fiji region" or "Solomon Is." for "Solomon Islands". Near spellings, such as "Togo" for "Tonga", now wait behind Choose. A value that has already matched is still suggested for other spellings of it.
- A click on `columns`, `settings` or `set` at the top of a chart shelf list turns the list to it, as `Tab` does.
- A bar over several rows that share a category ends at their total, as Mosaic draws it, where it stopped at the largest row. Rows below zero stack downwards, `sort` and `limit` rank and keep whole categories, and a table too large to draw row by row is added up rather than sampled.
- Two Brightfield processes opening the same gallery start for the first time no longer run it at once, where the second could delete the database the first was writing. The second waits, then opens on the first one's run. A Run and a preview of one Protocol folder in two processes take turns too.
- Preferences takes a folder that holds the current Protocols folder, so a subfolder chosen by mistake can be set back to its parent. The Protocols already inside it stay where they are.
- In a short window, a dashboard's tiles keep their column names whole instead of cutting them in half. A tile too short for its name leaves it out.
- With a filter typed in the grid, changing a chart's scale, column or mark, or showing one of its versions, runs the chart's queries once instead of twice, unless a chart on the page has a fixed domain.
- Closing Brightfield removes the temporary folder it wrote generated charts to. Before, each run left one behind.
- The NYC yellow taxi example opens without a warning: its trip-distance histogram counts on a linear axis, where the bars can be compared.
- A table opens on its rows when none of its columns can be charted. Before, opening one showed an error in place of the rows, so pressing "6 failed rows" could lead to nothing.
- A table is drawn as a map only when FineType labels a longitude and a latitude column, or two columns are named as them. Two ordinary measures whose values happened to fit degrees, such as a rating from 0 to 1 beside a duration of 60 to 180 minutes, used to draw one.

## [0.1.11] - 2026-12-22

### Added

- Clicking a step in the spine opens it on the canvas. A SQL step opens in an editor with a live preview of its rows, and `⌘S` keeps the edit; in a restricted Protocol it is read-only, with no preview. An operator step shows its values, and a check or measure step shows its result. `s` on the Protocol graph picks the step that makes the selected table and marks what it reads and writes.
- `export-png` draws a Protocol's charts and dashboards, as well as its panels.
- The mark's size and opacity are set on the chart shelf: `Tab` on the mark cell's list turns to its settings.
- `export-png --theme light|dark` draws a chart, dashboard or panel in the dark theme as well as the light one, which stays the default.
- Colour's scale on the chart shelf offers `quantile` and `log` beside linear, diverging and steps on dot charts and choropleths. Quantile cuts the rows into nine colours of about equal count, or as many as you type.

### Changed

- A chart shelf's lists of columns, marks and settings open as a card on the cell you click, over the plot, rather than under the spine in the navigator rail.
- The grid's compact header band names each column's type by its title on a row of its own.
- When a ribbon tab's commands do not fit, the rest move into a `More` menu with their full labels, rather than shrinking to icons or keycaps.
- Banners, refusals and other notices are reworded in plain language that says what to do next.

### Fixed

- `export-data` finds a chart or dashboard in `charts/` and `dashboards/` as well as a panel in `panels/`, as `export-png` does. A dashboard writes every table its charts read. A name more than one folder holds now needs its folder in front.
- The status band's mark count leaves out dashboard tiles that are not drawn.
- Brightfield no longer links the private macOS window blur functions that App Review refuses in a Mac App Store build. Brightfield never used them.
- Opening a tile from a Protocol's panel gallery, or changing an axis setting on the chart shelf, no longer freezes the window while the data loads.
- A whole-number axis over a narrow range no longer prints the same label on two ticks.
- Quitting while background work is still running no longer crashes, and macOS no longer stops the next launch to ask about reopening windows after an unexpected quit.
- While a macOS folder picker sheet is open, the controls behind it no longer take clicks.
- A point map moved to an area with no points keeps its frame over the country outlines.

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
