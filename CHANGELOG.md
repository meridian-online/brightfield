# Changelog

What each Brightfield release changes, newest first. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/) with the caveat the README gives: before 1.0, any release may change spec semantics, CLI arguments or rendering output.

A release's section here is its release notes. The release workflow refuses a tag that has no section, and publishes the section at the head of the GitHub release. To cut a release, bump `version` in `crates/brightfield-shell/Cargo.toml`, move the items under `[Unreleased]` beneath a heading for that version and the date, and tag the commit that does both.

Releases before 0.1.6 predate this file; their tags and the commit history are the record of what they carried.

## [Unreleased]

- A brush's bounds read in the digits one pixel tells apart, cut outward on a sweep so the clause still covers the ink, and to the nearest digit on a move so a moved brush keeps its width. A map brush names no latitude past ±90° or longitude outside -180° to 360°.
- The status band shortens its widest left-end line with an ellipsis, so a brush's condition no longer runs into the row count.
- While a chart's selection narrows the grid's rows, the grid's foot band offers `Clear selection` beside the count, so a brush can be cleared from the full-width grid.
- On macOS the window's title bar gives way to Brightfield's own title band: the close, minimise and zoom buttons sit at its left, the band moves the window when dragged and zooms it on a double-click, and the open Protocol's Name and Location fields move up into it from the locator band.
- The macOS download and Homebrew cask take their own bundle identifier, `online.meridian.brightfield.direct`, so Finder's Open With lists them apart from the Mac App Store edition, which keeps `online.meridian.brightfield`. After upgrading, macOS asks again for access to the folders Brightfield reads, and the default app for CSV, Parquet and DuckDB files is chosen again, from Preferences (`⌘,`). Recents, trusted Protocols and window layout are kept.
- A data file's grid lives on the canvas beside its chart, shown and hidden by Split (⌘\). The ledger rail no longer has a Rows panel, and ⌘J, which moved the grid into it, is free.
- A live standalone chart spec opened with no Protocol behind it (such as `examples/scatter.yaml`) stays one pane on open and toggles its live rows grid beside the chart on Split (⌘\), including from the command palette.
- The right rail has two tabs, `Columns (N)` and `Inspector`. Columns lists every column of the table in the grid: its type, a small picture of its values, a summary and the share of rows not valid, filtered by name or type, sorted by source order, name, valid share or distinct count, and with one example value per column on `Examples`. A click on a row opens a card under it with a histogram, rug, quartile ladder and statistics for a number, a histogram and quantiles for a date, or the top values with exact counts for text, and selects the column. A numeric card draws on `auto`, `linear`, `log` or `symlog`, binning the column again in that scale off the window's thread, a model's table or join opened in the grid included. The rail opens on Columns over a grid and on Inspector over a chart, a dashboard or the graph, and an operation form borrows Inspector and gives the tab back.
- The grid draws its rows alone. Its `rows · list · charts` and scale switches, the column list beside the rows on a wide pane, the column list and `x` and `colour` chips under the spine, and the inspector's Fields and Encoding sections are gone; their columns are in the Columns tab, and a chart's encoding is on the shelf. A saved layout that opened on the list or charts opens on rows.
- A `where` over a model's table or join opened in the grid narrows the header band to the rows it keeps, as it does over any table, where it was left on whole-table figures before.
- The dashboard generated behind an opened table composes its hero chart alone, since nothing draws its other tiles. A dashboard picked from New chart's suggestions draws its whole page, hero and tiles, as it does once saved and opened again.
- Brushing a column from the column lists is not available for now: a column is brushed on a chart, and `Keep as filter` keeps that brush as the grid's `where`.
- A brush commits what its ink covers, so a filter never takes rows the reader cannot see. A brush moved against a plot's edge and released narrows there, and a drag that leaves no width on a swept axis commits nothing, a sweep made wholly in a plot's margin and a level drag on a two-axis brush included.
- A chart error's banner says the engine's first line, and how many more marks did not run, with the whole error in the log.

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
