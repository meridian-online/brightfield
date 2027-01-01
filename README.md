# Brightfield

> **Early Release** — Brightfield is in early development. The project is in the discovery and design phase. Expect breaking changes to spec semantics, CLI arguments, library APIs, and rendering output between releases. Pin to a specific version if stability matters for your use case.

GPU-native desktop application for interactive data visualisation over large tables. How large depends on the mark: an aggregating mark — density, binned density, heatmap, bar — is served from a small pre-aggregated summary, so a gesture costs what the summary costs rather than what the table costs; a row-level mark such as a raw scatter draws one mark per row, has no summary to stand in for it, and its cost tracks the rows. [What makes an interaction fast](docs/interaction-speed.md) says which marks get which, and the measured gap between them is in [`benchmarks/results/`](benchmarks/results/). Brightfield combines [Mosaic](https://idl.uw.edu/mosaic/)'s declarative specification grammar and coordinator architecture with a [Vello](https://github.com/linebender/vello) GPU 2D scene renderer hosted in an [egui](https://github.com/emilk/egui)/[eframe](https://github.com/emilk/egui/tree/main/crates/eframe) application shell (sharing one wgpu device) and [DuckDB](https://duckdb.org)'s analytical query engine — all implemented in Rust for a single-process, zero-serialisation-overhead experience.

The goal is a tool that can interactively visualise and explore datasets from thousands to billions of records with fluid, GPU-rendered interactions, without the performance ceiling of browser-based rendering or the overhead of a webview shell — reached today for aggregating marks and not for row-level ones, which is the split [what makes an interaction fast](docs/interaction-speed.md) sets out and [`benchmarks/results/`](benchmarks/results/) measures.

On the `main` branch, this README can describe changes that are not in a release yet. [`CHANGELOG.md`](CHANGELOG.md) says which release each change is in, and the README at a release's tag is the one for that release.

## Quick Start

Install the released app on macOS with Homebrew. This puts the notarised `Brightfield Studio.app` (`Brightfield.app` in v0.1.10 and earlier) in `/Applications`, which Gatekeeper accepts as notarised, and a `brightfield` command on your path:

```sh
brew install meridian-online/tap/brightfield

# Open a chart spec, a data file, or a Protocol an agent wrote with arc
brightfield path/to/protocol/arcform.yaml
```

The same binary exports a Protocol with no window, for an agent or a script. In v0.1.10 `export-png` and `export-data` take a panel in `panels/`; from v0.1.13 they also find a chart or dashboard by name, as below, and `export-png` takes `--theme dark`. Each command needs the Protocol to have run, prints the path it wrote, and exits non-zero naming the problem when it cannot:

```sh
# The Protocol's bound report (report.md or manifest report:) as a PDF, with inline values, tables, charts and provenance
brightfield export-pdf path/to/protocol

# One chart, dashboard or panel as a PNG, drawn as the window draws it
# (a bare name is looked for in charts/, dashboards/ and panels/; charts/<name> names one folder)
brightfield export-png path/to/protocol <name>

# The rows a chart, dashboard or panel reads from the Protocol's database, as CSV, Parquet or Excel
brightfield export-data path/to/protocol <name> --format parquet
```

`brightfield --help` lists their options. `--out` names the file to write; for `export-data`, a path that is a folder, or ends in `/`, is a folder to write one file per table into. `export-png --theme dark` draws in the dark theme (light when not given) and writes to the same default path, so give each theme its own `--out` to keep both. `export-png` and `export-pdf` print what a chart or panel's load has to say (an option nothing draws, colours that repeat, a mark that drew nothing) on stderr, one line per note naming the file, and still write their file; `export-pdf` also exits non-zero when a guarded `check:` premise fails or did not run unless `--allow-failed-guards` is passed. None of them needs the network; the PDF and PNG exports draw on the machine's GPU.

To build from source instead, Brightfield needs a recent Rust toolchain (1.95+, matching the CI pin). From a clone of the repo, render the self-contained example spec:

```sh
# Opens the native, GPU-rendered window
cargo run -p brightfield-shell -- examples/scatter.yaml

# Headless / CI — render the composed chart straight to a PNG
cargo run -p brightfield-shell --bin brightfield-shot -- \
  --spec examples/scatter.yaml --out scatter.png --vello-only
```

A build run from source has no FineType bundle beside it, so its column headers name no types. `scripts/stage-finetype-bundle-for-source-run.sh` downloads the pinned bundle into `target/debug/finetype` (pass `release` for a `--release` build), where the next `cargo run` finds it. It lives under `target/`, so git ignores it.

`examples/scatter.yaml` is inline data — nothing external to download. Over 50 further Mosaic specs ship under [`crates/brightfield-spec/vendor/mosaic-specs/yaml/`](crates/brightfield-spec/vendor/mosaic-specs/yaml/); note that many read from Parquet/CSV files that are not bundled, so not all of them render out of the box yet.

The live window and the headless shot both run on the egui/wgpu stack. macOS (Metal) is the validated target today; the Linux/Windows window stack is wgpu-supported but not yet CI-validated (see [Platform Support](#platform-support)).

## Design Principles

- **Spec-driven.** The Mosaic declarative specification (YAML/JSON) is the stable contract. Users author visualisations and dashboards as portable spec files. The rendering backend is an implementation detail.
- **Database-first.** All data-intensive computation — filtering, aggregation, binning, joins, window functions — is pushed to DuckDB. The renderer receives only the minimal data needed for display.
- **Single-process, in-memory.** DuckDB runs in-process via `duckdb-rs`. No HTTP server, no WebSocket layer, no serialisation boundary between the query engine and the coordinator. Data flows as Arrow record batches in shared memory.
- **GPU-native rendering.** Charts are drawn as [Vello](https://github.com/linebender/vello) 2D scenes rasterised on the GPU via wgpu (Metal on macOS, Vulkan on Linux). The egui/eframe shell hosts the window and widget chrome on the same wgpu device, so a Vello scene lands on a texture egui samples directly — no second device, no CPU readback.

## Features

- **Mosaic spec compatibility** — author dashboards as portable YAML/JSON spec files; specs authored for Mosaic's web environment should work unchanged
- **Reactive params** — single-value variables shared across components; slider and menu widgets drive live re-queries
- **Cross-filtered selections** — first-class query predicates combine filters from multiple interactors across multiple views, with `intersect`, `union`, `single`, and cross-filter resolution
- **Grammar-of-graphics marks** — dot, bar, rect, cell, text, rule, line, area, density (KDE), regression, geo (GeoJSON), hexbin, contour, raster/heatmap ([how much of Mosaic's published schema is supported, and which marks are not yet](docs/mosaic-support.md))
- **Interactive navigation** — pan, zoom, brush (`intervalX/Y/XY`), toggle, nearest-point hover, highlight
- **Multi-view composition** — `hconcat`, `vconcat`, `hspace`, `vspace` arrange plots, inputs, and legends into dashboards
- **Query optimisation** — automatic pre-aggregation at pixel resolution, result caching, and interactions coalesced to the newest, with the query in flight interrupted. Interaction cost stops tracking row count *where a summary can be pre-computed*: 0.6 to 2.0 ms per gesture at ten million rows on an aggregating mark, against 23.8 to 29.4 ms without one (p50 to p95). [What makes an interaction fast](docs/interaction-speed.md) sets out when you get that and when you do not
- **Direct data loading** — Parquet, CSV, JSON, inline data, and DuckDB database files
- **Your own files as a model** — a folder of CSV, TSV or Parquet files, an Excel workbook, or a DuckDB or SQLite database opens with each table typed by FineType and cleaned through FineType's casts, and the tables drawn as an [Apache Ossie](https://github.com/apache/ossie) model you reshape
- **Single native binary** — no webview, no HTTP server, no runtime dependencies beyond system graphics drivers

## Architecture

The system comprises four layers:

```
┌──────────────────────────────────────────────┐
│              Mosaic Spec (YAML/JSON)         │
│         Declarative application definition    │
└──────────────────┬───────────────────────────┘
                   │ parse
                   ▼
┌──────────────────────────────────────────────┐
│              Spec Parser → AST               │
│       Abstract syntax tree representation     │
└──────────────────┬───────────────────────────┘
                   │ drives
                   ▼
┌──────────────────────────────────────────────┐
│            Coordinator (Rust)                 │
│  Params, Selections, query management,       │
│  caching, pre-aggregation optimisation        │
│                                              │
│  ┌─────────────┐    ┌─────────────────────┐  │
│  │ Query Engine │    │ Selection Manager   │  │
│  │ (SQL gen)    │    │ (predicates, cross- │  │
│  │              │    │  filter resolution) │  │
│  └──────┬───────┘    └─────────────────────┘  │
│         │                                     │
│         ▼                                     │
│  ┌─────────────────────────┐                  │
│  │  DuckDB (in-process)    │                  │
│  │  via duckdb-rs          │                  │
│  │  Arrow record batches   │                  │
│  └─────────────────────────┘                  │
└──────────────────┬───────────────────────────┘
                   │ minimal data
                   ▼
┌──────────────────────────────────────────────┐
│        Renderer (Vello scene + egui)          │
│  Marks, axes, scales, legends, interactors    │
│  Vello 2D scene, GPU-drawn via wgpu           │
│  (Metal/Vulkan); presented by the egui shell  │
└──────────────────────────────────────────────┘
```

**Spec parser.** Mosaic-compatible YAML or JSON specifications are parsed into a Rust AST mirroring Mosaic's `parseSpec()` output structure. Scope covers data definitions, param/selection declarations, plot/mark/encoding definitions, input widgets, layout, metadata, and config.

**Query engine.** A Rust equivalent of Mosaic's `mosaic-sql` package. Translates AST marks and encodings into DuckDB-dialect SQL, handling aggregates, window functions, bin calculations, and dynamic parameter substitution via Mosaic's `$param` expression syntax.

**Coordinator.** A Rust equivalent of Mosaic's `mosaic-core` package. Manages reactive params, first-class selections with resolution strategies, SQL-keyed result caching, automatic pre-aggregation, and an interaction loop that coalesces a backlog to the newest interaction and interrupts the query in flight. Data flows as Arrow record batches via `duckdb-rs`, staying in Rust memory throughout.

**Renderer.** A framework-free `brightfield-render` crate turns marks, scales (linear/log/sqrt/band/ordinal/time/colour), axes, legends, interactors, and layout primitives into a [Vello](https://github.com/linebender/vello) `Scene` — no UI-framework dependency, so the same scene builder feeds both the live window and the headless PNG path. The egui/eframe shell (`brightfield-shell`) rasterises the Vello scene on the shared wgpu device and presents it, wiring pointer events into the interaction transitions. Text is shaped and rendered with [skrifa](https://github.com/googlefonts/fontations).

### Agent-written Protocols

An [arcform](https://github.com/meridian-online/arcform) Protocol that has run and holds a `panels/` folder opens as one tile per `panels/*.yaml`, in file-name order. Each panel is a Mosaic spec whose marks read the tables the Protocol's run made, by name: a mark's `data: { from: T }` reads table `T` from arc's database whenever the panel's own top-level `data:` does not define `T`, the rule arc's own panel check applies.

Brightfield never holds that database open, since DuckDB refuses a writer while any reader holds the file and an open handle would make the next `arc run` fail. After arc's panel check, it attaches the database read-only to an in-memory DuckDB, copies each table a panel reads, detaches, and writes the copies to a Parquet snapshot in a temporary folder. Each panel is composed against the snapshot, and the snapshot is taken again when a new run record appears. A panel that cannot draw shows its problem in its own tile, naming the file (a missing table or column from arc's check, a mark Brightfield does not draw, a parse error), and the others draw. A panel's notes are shown above its chart.

Whether opened from the window (the front door, Recents, `⌘O`, Finder or a drop) or named on the command line (by its folder or its `arcform.yaml`), a Protocol an agent wrote is one Brightfield did not make, so it opens restricted until the explorer trusts it or a folder above it, as [Open in Brightfield, and trust](#open-in-brightfield-and-trust) sets out.

The headless exports find a chart, dashboard or panel by name in `charts/`, `dashboards/` and `panels/`. `export-png` draws it as the window does, legend included. `export-data` copies the tables a chart, dashboard or panel reads (for a dashboard, those its charts read too) out of the Protocol's database as CSV, Parquet or Excel. `export-pdf` discovers the Protocol's bound report (`report:` in `arcform.yaml`, or `report.md` when omitted), resolves inline `{{ ... }}` value bindings, inline `{{ table(...) }}` tables, inline `charts/` / `dashboards/` / `panels/` embeds, and `<!-- guard: ... -->` premise checks via `arc::spec::resolve_report`, renders each referenced chart on the GPU, and hands the resolved segments, chart images and run provenance to `brightfield-report`. It exits non-zero when the latest run failed, when steps changed after the latest run, when a binding fails to resolve, or when any guarded premise check failed or did not run unless `--allow-failed-guards` is passed (which writes a PDF flagged with a page-1 warning notice and inline **Premise failed** callouts).

In the window, `⌘⇧C` copies the chart under the pointer to the clipboard as a picture and `⌘⇧E` saves it as a PNG; both are in the Space palette as `copy-chart-picture` and `export-chart-picture`. With the pointer over no chart they take the one the keyboard's pan and zoom act on. The picture is drawn as `export-png` draws a panel, at twice the window's size, and cut to the chart and its legend, so the hover readout and the focus ring are not in it. The save dialog opens in the Protocol's `exports/` folder, where `export-png` writes, or beside a chart spec opened on its own. Both export PNG only: the window draws with Vello, which rasterises, so an SVG would need a second renderer.

**`brightfield-report`** typesets that resolved bound report to PDF through Typst, offline, with the fonts bundled with the design system: A4 portrait (switching top-level wide tables of 10 columns or more to landscape), numbered pages, tables with numbers kept whole, failed-guard callout boxes, a fresh *How this was derived* and *Run* provenance appendix, and each embedded chart drawn in place and never split across pages. It knows resolved Markdown segments, Typst and PNG bytes and nothing of panels, databases or the GPU; the shell resolves the report, renders the charts and passes the inputs in.

### The front door's starts

With nothing open, the window shows the front door: on the left Open a file, New Protocol, Keys, and the Protocols to pick up again with the tree of the Protocols folder (see below); on the right a chart of a dataset that ships inside the binary, drawn live, over a row of tiles. The large chart and the tiles are the six starts, and each tile shows the first chart of what a click opens, or the graph of a Protocol that has no chart:

- **The USGS earthquakes of 2025** are the large chart, a map drawn when the door is, of those around the Pacific among the 8,502 the binary carries. They and **Palmer Penguins** carry their data in their folders, so their first run reads no network.
- **NYC yellow taxi trips** (January 2026, from the TLC), **Online Retail II** (from the UCI Machine Learning Repository) and **Epoch AI's notable models** fetch their data from the publisher's own URL on their first run, and their tiles say "over the network". With no network, a banner names the URL the run could not reach, and the window stays up.
- **A run of the EDGAR↔GLEIF crosswalk** opens a Protocol with a recorded run, and reads no network.

The first five are shipped Protocols: the arc Protocol folders under [`examples/starts/`](examples/starts/), each holding a manifest, a load step, a saved schema, one panel, and a `datapackage.json` naming the source and its terms, compiled into the binary. Taking one writes its folder to `datasets/protocols/v<revision>/<id>` beside Brightfield's layout file, runs it with Brightfield's own arc runner when it has no successful run there yet, and opens its panel beside its grid, where an explorer's own run of the same Protocol would land. While the run is going the canvas says so, naming what it fetches and from where. A later click, or a relaunch that remembers the start, opens the run already there with no network. A failed run leaves no database, so the next click runs the Protocol again. A build that changes a folder raises its revision and writes the new folder beside the old one, which stays, since the reader may have saved edits there.

**A filter typed in the grid reaches the charts.** A dashboard's grid takes part in its crossfilter both ways: a brush narrows the grid, and a condition typed in the grid narrows every chart that reads the selection, while a grey layer that shows the whole table stays whole.

### Your own files

Brightfield opens Protocols, not files. The Protocol is the native file format of Brightfield and arcform, and nearly every action applies to one, so every way of opening data ends with a Protocol open: an existing Protocol folder (one holding `arcform.yaml`) opens where it is, and anything else makes a new Protocol at once, with the file, folder, workbook or database as its first source. A single CSV, TSV or Parquet file opens on its grid and dashboard, and so does a folder whose one readable file is one. A folder holding more tables than that, an Excel workbook or a DuckDB or SQLite database file loads every table and opens on the model pane. One sheet of a workbook or one table of a database opens on its grid like a single file. More sources are added to an open Protocol with the sources browser or by a drop onto its window, and a Protocol shared from a web page arrives by an Open in Brightfield link ([Open in Brightfield, and trust](#open-in-brightfield-and-trust)).

**Where Protocols live.** New Protocols are made in the Protocols folder, `~/Documents/Protocols` by default, visible in Finder. Hugh's reason: a Protocol is a directory of files, and he did not want much unmanaged change inside it, so Brightfield keeps the Protocols it makes in one place, as Tableau kept its workbooks, while a Protocol that already exists is worked on where it is. The folder is a setting in Preferences (`⌘,`), and changing it offers once to move the old folder's Protocols across, one at a time, stopping at the first that fails and saying which moved; Esc cancels the whole move, and a Protocol with a run still going is skipped and named. Hugh asked for a Protocols folder setting in Preferences and for a choice of location when making a Protocol.

**Naming.** A new Protocol is named after its first source: `earthquakes_2024`, then `earthquakes_2024-2` when that name is taken. The first takes the bare name. A Protocol exists from the first open, so the explorer never has to save one into existence.

**Ways in on a Mac.** Brightfield registers as an app that opens CSV, TSV, Parquet, Excel workbooks, DuckDB and SQLite files, and Protocol folders. Each of these makes or opens a Protocol the same way: double-clicking in Finder or Open With, dropping onto the Dock icon, dropping onto the front door, and `⌘O`, which is one panel that takes a file, a folder or a Protocol. A batch from one gesture (a Finder multi-select, a multi-file drop) makes one Protocol with every file as a source, named after the first; a batch holding Protocol folders opens the first and says the rest were not opened. A drop onto an open Protocol's window adds to it, as **Drops onto an open Protocol** below says. A launch that carries an open request skips restoring the last Protocol. Hugh's reason: a Mac user moves files into an app without learning it first, and he called this important and valuable.

**The default app.** Registering does not make Brightfield the app a double-click opens a file in when another app, such as Numbers for a CSV, already has it, so Brightfield asks. The first launch from the app asks once whether to make it the default app for CSV, Parquet and DuckDB files, and Preferences has a button that does the same at any time. Either way Brightfield asks macOS (`NSWorkspace`'s `setDefaultApplication(at:toOpenContentType:)`, macOS 12 and later), which shows its own confirmation for each kind of file, with Keep preselected, so Brightfield says beforehand to choose Use and says afterwards which kinds were kept; Hugh ruled for both the question and the button, and that Brightfield never makes itself the default silently. The answer to the question is kept in the Preferences file as `default_app_asked`, so it is not asked again; a Preferences file that does not read asks nothing rather than be written over, and a build run from the repo, which macOS cannot make a default, leaves the question for the app's first launch.

**Reopening a file's Protocol.** Opening a file that already has a Protocol would otherwise make another each time, and five opens of one CSV left five Protocols of it. Hugh's rule is that a lone file reopens its Protocol only when that Protocol is single-source and the only Protocol that uses the file; otherwise Brightfield asks which, with a sheet listing each Protocol that reads the file and a New Protocol choice, and Esc opens nothing. It looks among the Protocols in the Protocols folder and in Recents, matching by the file's resolved path. A workbook or database is one file and so one source, whatever sheets or tables it holds, and reopens its Protocol by the same rule; a folder makes a new Protocol each time.

**A folder of two or more data files.** Opening or dropping a folder holding two or more top-level data files (not counting `.json` files), by any way in (the picker, `⌘O`, the front door, Finder, a drop), opens the Add sources sheet first on that folder's own files, whether or not any of them join, and only the ticked files load. Every top-level data file starts ticked except `.json` files, which are listed unticked so metadata files such as `datapackage.json` stay out unless explicitly ticked. Because the sheet lists the folder itself rather than its parent, both the full and Mac App Store editions behave the same way even when the parent folder cannot be listed. Suggested joins appear alongside the selected file's preview so joins can be accepted before loading; for a folder with more than 16 data files or over 256 MiB of them, suggested joins show on the Model diagram after loading. Cancelling with `Esc` loads nothing. A folder with one readable non-`.json` data file skips the list and opens directly on its grid and dashboard.

**Drops onto an open Protocol.** A data file or folder dropped onto an open Protocol's window is added to it as a source, as the browser's add is, and kept at once. A dropped folder with two or more top-level data files (not counting `.json` files) opens the Add sources sheet on that folder's own files first by the rule above, so only the ticked files are added; a folder of one such file skips the sheet and is added at once. A Protocol folder, its `arcform.yaml` or a Protocol archive dropped there opens that Protocol instead, after the close question over a draft; a data file that sits inside another Protocol's folder is data, and is added. A drop holding a Protocol and other files opens the first Protocol and adds nothing else, and a banner says the rest was not added. A drop onto a Protocol with no sources yet goes the same way, renaming an untitled Protocol after the dropped folder when all ticked files come from it. Data dropped onto a Protocol Brightfield did not make is refused at once, with a banner saying the sources were not added and no close question, since sources are added only to a Protocol Brightfield made.

**What is kept, and what waits for Save.** Hugh split the save model in two so that a Protocol is real from the first open while an unwanted filter or chart edit stays out of it when the explorer closes without saving:

- Kept at once: making a Protocol, adding a source, accepting or dropping a join, and rename.
- A draft until `⌘S`: every other edit, such as a step kept from the grid, typed SQL, a removed step or a chart edit. The title shows an unsaved mark while one is pending.

`⌘S` saves the Protocol from anywhere in the window; in the YAML editor it saves the buffer first. Closing the window, going Home, opening another Protocol, adding a source and quitting with a draft pending all ask first: save, close without saving, or keep editing, and Enter saves. Close without saving keeps the unsaved edits as a version in the Protocol's history, so nothing is lost silently, and a kept grid view and kept typed SQL are recorded as well as a chart's text. Closing the window shows the front door, and a quit or close during a run waits for the run, saying so; a second one ends the app and says the run record may be lost.

**Rename and Location.** A Protocol is renamed from the window (`F2`, or the name in the title band at the top of the window) and from its row on the front door, and the rename renames its folder in Finder too, as Hugh ruled. Brightfield moves arc's working database, and the Protocol's Recents entry and version history follow it. A source path recorded relative to the folder that points outside it is rewritten, in the data packages and the model, so the Protocol still finds its sources. The title band also shows the Protocol's folder, and editing it, or choosing a folder with Choose…, moves the Protocol to another parent with the same repair, kept at once. A Protocol moved in Finder is repaired the same way the next time it is opened.

**New Protocol.** `⌘N` or the front door's button asks where to make an empty Protocol, with the Protocols folder preselected and its groups and any other folder on offer, and opens the sources browser over its empty canvas, whose Add source… opens the browser again once it is closed. Only New Protocol asks: Hugh chose that opening a file asks nothing, so the first picture comes without a question, and the Location field moves a Protocol later.

**Remove a step.** `d d` removes the step that makes the selected asset, and again puts it back. A removal is a draft until `⌘S`, and a load step, the model step, or a step that later steps read is refused with a sentence naming them.

**The front door's Protocols.** Under `Pick up where you left off` the door lists the Protocols most recently opened, wherever they live, each with a small spine, its name, and in words how it stands: when it ran, that it changed since it last ran, or that its last run failed. The small spine has up to six marks in the colour of their steps' states: one for each step of a short Protocol, and in a longer one each stands for neighbouring steps and shows the one that most needs attention. A Protocol whose steps cannot be read has one mark for the whole of it. Below it the tree draws the Protocols folder from disk: an ordinary folder is a group, a directory holding `arcform.yaml` is a Protocol, and groups nest to any depth. The tree is reread whenever the door is shown, so Protocols arranged in Finder appear arranged; Hugh said Finder is enough for organising for now. A Protocol is listed from the moment it is made, saved or not. Each row says what the Protocol's newest finished run record says when the door is drawn. Loading, profiling and dovetail's passes while sources are added are previews, and a Protocol that has only been previewed reads "previewed, not run", not as failed or empty; a stopped run does not erase an earlier good one.

**Relaunch.** Relaunching restores the Protocol that was open, as saved, as macOS restores windows. Drafts are not kept across launches, because the quit's question has already settled each one.

**The sources browser.** The first hour Hugh described for a stranger ends with them seeing how easy adding sources is, so the browser is the showcase, built for someone who uses a GUI and learns shortcuts by reading panes rather than someone who already knows yazi. It follows yazi, and the prototype Hugh drove, with three columns: the places (Home, Desktop, Documents, Downloads, the Protocols folder, and each volume mounted under `/Volumes`), the current folder's list, and a preview of the row under the cursor. A file previews its first 50 rows, and a workbook or database lists its tables. A folder previews as a canvas of the joins dovetail proposes between its tables, found by dovetail's sample pass over a scratch Protocol of the folder in the system's temporary folder, which is removed once read. A folder holding more than 16 data files at its top, or more than 256 MiB of them, is not read for a preview, and says its joins come once it is added. Previews are read off the frame thread, one at a time, as the grid's summaries are, so a slow read never holds the window. The browser opens on the Protocol's first source in that source's folder, or on the home folder for a Protocol with no sources, from New Protocol, from `⇧A` on a Protocol's spine or graph (the palette's `open-sources-browser`) or in its grid while it has one table, from **Add sources** on the ribbon's Connect tab, from an empty Protocol's Add source…, and on a dropped or opened folder of two or more data files as above. It is a sheet sized to the window, on the modal scrim and framed as the window's other sheets are, its header naming the folder by place (`Documents / datasets / shop`). It takes the window's theme in light and dark: the prototype's browser drew a dark terminal palette over a light window, and Hugh ruled that "the theme should always be consistent", so no sheet or panel draws a palette of its own.

| Key | Action |
|---|---|
| `j` `k`, or the arrows | move; on a folder's canvas, between joins |
| `h`, or left | up a folder; clear a typed name or glob; on the canvas, back to the list |
| `l`, right or `Enter` | one action: into a folder, or add the file; on a folder's canvas, add the folder with the joins accepted on it |
| `a` | add what is highlighted without going into it: the folder with the joins accepted on its canvas, the file, or the marked files |
| `Space` | mark or unmark a file; on the canvas, accept or drop the highlighted join |
| `Tab` | move between the places, the list and a folder's canvas |
| `/` | find a name in the folder, or type a glob |
| `s` | sort with the newest first, or by name again |
| `g t` | fill the browser with the preview, or give the columns back |
| `v` | preview a folder as its canvas or as its list of files |
| `Esc` | close, adding nothing more |

Hugh's rulings on the keys: `l` and `Enter` are one action, as his own yazi's smart-enter binds `l`; a join is accepted by key, since he expected one where the prototype took a click, with `j` `k` between joins and `Space` accepting as it marks a file; and `a` adds a whole folder without going into it. Every key also has a click, for the stranger who has not learnt them: a row is clicked to move to it and double-clicked as `Enter`, a join is clicked as `Space` on it, and the keys the focused column answers stand along the browser's foot, where a click on one does what the key does. The keys live in the key registry's own browser context, so they do not fire while a text field holds the keyboard and do not collide with the chart's own `Space`, `a` and `v`; each is a default that a keymap file will let an explorer change, as Hugh ruled, which is separate work.

Marks follow yazi: they survive a change of folder, and with files marked, `a` or `Enter` on a file adds the marks. Text typed after `/` that holds no `*`, `?` or `/` is a name to find: the list keeps the folder's own rows whose names hold it, ignoring case, and `a` and `Enter` act on the row under the cursor as they do in the whole folder. `s` puts the most recently modified first, folders among the files, so a file just downloaded is at the top; the order holds from folder to folder and for a glob's matches until `s` is pressed again. A glob takes `*` and `?` within a name and `**` across folders, ignores case and matches data files only. Its walk stops after 2,000 folders, and a glob that stopped refuses the add and asks for a narrower one, so a partial set is never written; a glob's matches are added each as its own source. `Tab` and `g t` reach the canvas only while a folder with proposed joins is previewed as its canvas. An add is kept in the Protocol at once, with no Save, and carries only the joins accepted on that folder's canvas; a table added beside one of the same name takes `_2`, and its accepted joins follow the new name. The browser closes when the Protocol it adds to is replaced.

**Organising a Protocol's joins.** `o` on a Protocol's spine or graph opens a sheet over the joins its model holds: the Protocol's tables down the left, one curve per join, and a row per join, every key column shown on each side, so a join on two columns reads `orders.customer_id, region → customers.id, region`. A join that is part of the model opens ticked and reads "kept"; a possible join dovetail proposed and the explorer has not kept opens unticked and reads "proposed", the same test the model pane uses to offer Keep. The keys are the sources browser's canvas keys: `j` `k` between joins, `Space` or a click on a row to tick or untick, `Enter` (or `l`, or `a`) to apply, and `Esc` or a click on the backdrop to close changing nothing. A Protocol of fewer than two tables has no joins to organise, and `o` says so in a toast. The Protocol palette lists the verb as `organise-joins`, but that palette is drawn over the graph, which holds the canvas only for a Protocol of one source; over several the model pane holds it, and its own palette lists the model's verbs, so there the sheet is reached by `o` with the spine holding the keys. Applying makes the model pane's own Keep or Drop for each changed join, reported in a toast as the pane's buttons report them: a proposal ticked is kept as the explorer's, and a join unticked is dropped to the model's rejected joins. The changes are applied in order and saved with one save and one run of the Protocol, so organising several joins at once runs arc once. A drop the model refuses, such as the only join folding one table into another, is reported and the other changes still land. The sheet adds no join, changes no keys, brings back no rejected join and runs no new discovery.

Three rulings shape it, taken while Hugh was away and each undoable without changing the rest. `Enter` applies only what the explorer changed, not every unticked row: unticked is the state a proposal opens in, so dropping every unticked join would reject each proposal the explorer merely looked past, and a rejected join is kept out of later discovery; rejecting a proposal outright stays the model pane's Drop. The sheet is its own, not a mode of the sources browser: the browser's canvas is the preview of the folder under its cursor, while a Protocol's tables can come from several folders and single files, so the sheet shares the canvas's drawing and the Browser context's keys instead. And a row is ticked by whether the join is part of the model, not by who decided it: discovery's likely joins are dovetail's and already in use, so ticking only the explorer's would show them as proposals that `Enter` could never drop.

**The spine groups by stage and folds plumbing under outcomes.** Rather than listing raw ingest, silver, and failed-values scaffolding flat beside analytical steps, the Spine renders uniform collapsible stage headers on the left edge (`Acquire`, `Shape`, `Join`, `Model`, `Publish`, plus custom stages), merges 1:1 `(Step, Asset)` pairs into single rows, nests optional authored `group:` headers inside open stages, and folds mechanical plumbing chains into one-click drawers beneath their outcome node with rolled-up warning and quarantine badges (`docs/protocol-grouping-and-filtering.md`). Protocols with more than 8 non-plumbing steps fold upstream `Acquire` and `Shape` stages at rest; smaller Protocols open fully expanded. A multi-source Protocol made or opened in the window shows the model pane with this Spine on the navigator rail beside it, the model step's row selected, and rebuilds when the model changes, a run lands, or the manifest changes on disk.

**The spine beside the model.** Clicking a materialised table's row (or a step row targeting a table) opens that table's rows in the grid with its dashboard while the model waits behind it. The Model rail shares one `FoldState` with the Protocol Spine and Graph, so stage, group, family, and plumbing-drawer folds stay synced across Model view, Grid view, and Graph width (`Compact` and `Expand all` act on the shared fold state). A table left out of the model, folded into another, or part of a combination has no rows of its own to open, so no row answers for it. While a table's grid shows, the rail keeps the Protocol's Spine with that table's row selected: the model step's row goes back to the model, another table's row switches to that table, and unsaved edits in the grid hold either click behind the unsaved-edits notice. While a table is in the grid the head row's graph chip is a readout too, and the column outline under the spine stays the opened table's. The rail shares the dock rail's panel ids, so its collapse and dragged width carry between the two.

**The spine and the failed rows.** A source's `failed_<table>` step sits inside its collapsed ingest plumbing drawer at rest; the drawer carries a trailing amber `<N> values not converted` badge only once `<name>__failed` holds rows (and when expanded lists the ingest steps, `failed_<table>` included). Outside a plumbing drawer, the spine omits an empty `<name>__failed` table and its producing step until rows are quarantined. The Protocol file and its run are unchanged.

**What is read.** A folder is read at its top level only, with no recursion. It takes `csv`, `tsv`, `parquet`, `xlsx`, `duckdb`, `db` and `sqlite` files. A file it cannot read (a `notes.txt`, a corrupt CSV, an empty sheet) is passed over with its reason, which the model pane's header names, and the open goes on with the rest. Each table is named after its file, its file and sheet, or its database table, and two that would share a name get `_2`, `_3` in path order. What DuckDB can read, DuckDB reads: rows come from `read_csv`, `read_parquet`, the `excel` extension's `read_xlsx` and the `sqlite` extension, in SQL a Protocol step records, so the transformation can be rerun and traced. Those two extensions download the first time they are needed, and the canvas names the one it is fetching. DuckDB's `excel` extension cannot list a workbook's sheets, so only the sheet names are read with the `calamine` crate.

**Lineage to the row.** Every loaded and cleaned table starts with three columns: `__source_file`, `__source_part` (the sheet or database table, NULL for a flat file) and `__source_row`, the 1-based data row. A bad value in the model points at the line of the extract it came from.

**The Protocol folder.** It is made in the Protocols folder, named after its first source, and reads the explorer's files where they are; nothing is written beside them. Save and Run write into the Protocol's own folder, never beside a CSV. It holds:

- `arcform.yaml`, with a `load_<table>` step per table (`models/01_load_<table>.sql`, making `raw_<table>`) and a silver and a failed-values step per table kept in the model (`models/02_silver_<table>.sql`, `models/02_failed_<table>.sql`);
- `packages/<source>/datapackage.json`, a Frictionless 2.0 data package per source file, each field carrying its FineType label;
- `model.ossie.yaml`, the model;
- `.sources.json`, the tables the open found and the files it passed over, so the folder reopens without finding them again.

**Silver tables.** Each table kept in the model is cast column by column through its FineType label's transformation contract, the `transform` expression `finetype validate` applies, wrapped in `TRY`; a label with no transform falls back to `TRY_CAST` to its DuckDB type, and a VARCHAR or unlabelled column passes through. A value the cast turns to NULL is kept, with its lineage and raw text, in `<table>__failed`. A reference table folded into another is joined into it as one `STRUCT` column named by its `fold_column` (falling back to the reference dataset's name), with its fields read as `category.name`. The transforms are vendored from FineType's label definitions at the pinned tag (`scripts/vendor-finetype-transforms.sh`), and the `finetype-pin` gate step refuses the table when its tag is not the bundle's pin.

**The model.** `brightfield-ossie`, a crate with no UI or DuckDB dependency, reads, writes and validates the Ossie document (version `0.2.0.dev0`, checked against the Ossie JSON Schema vendored at a recorded commit). Ossie's core has datasets, fields and relationships. Meridian's additions ride in `custom_extensions` entries under the `MERIDIAN` vendor name: each table's role (entity, event, reference, bridge, snapshot or unclear), each join's grade (likely or possible) and evidence, folds, tables left out, and who decided each element, the discoverer or the explorer. What the explorer decided (a join kept, dropped or added, its keys, a role, a fold, a table left out, a column's type) is never changed by discovery, verification or a rerun; a join's measured evidence and warning are refreshed after each run.

**The model pane.** One model, shown three ways, with one inspector. `v` steps through them, and `1`, `2` and `3` pick one:

- the diagram, with each table a card banded by its role (events on the left, entities on the right, the rest below) and each join an edge labelled with its keys and cardinality, possible joins dashed;
- the list, each table a row grouped by role with the joins routed in a gutter on its left;
- the Ossie file, editable as text. A save redraws the picture; a save that breaks the YAML or the schema leaves the last good model on screen and shows the error at its line.

Selecting a card or an edge dims what is not connected to it. The inspector shows a join's keys, grade and evidence with a preview of its joined rows on a sample, and a table's role, columns with their FineType types, what was folded into it and its failed values.

**Reshaping.** Each change is a verb in the keyboard registry, reached by key or the Space palette, and rewrites the Ossie file, the silver steps, and reruns the Protocol: keep a possible join (`y`), drop a join (`shift-d`), add one (`shift-a`, or drag one card onto another, which opens the picker with keys guessed from a shared column name), change a join's keys (`shift-c`), set a table's role (`r`), fold a reference into the table it labels (`z`) or unfold it (`shift-z`), leave a table out (`shift-x`) or bring it back (`i`), and retype a column (`shift-t`).

**Rerun and Rediscover.** After each run, and when the pane opens over a Protocol already run, each join's evidence is measured again on the silver tables, and a join the data no longer bears out carries a warning on its pill and in the inspector; the model is not restructured. Rediscover (`shift-r`) proposes afresh around the explorer's decisions.

**Discovery.** Proposing roles and joins runs in two passes: a quick one over a sample, whose model the pane opens on, and a full one on a worker, folded into the model as it stands when it lands, edits made in the meantime included. A pass that a newer one supersedes is stopped. A discoverer run as a child process writes its proposal to `.discovery/<pass>.ossie.yaml`, and Brightfield alone writes `model.ossie.yaml`. [dovetail](https://github.com/meridian-online/dovetail) is the discoverer: it proposes the roles and joins, in both passes, reading a copy of the database so the Protocol's own is never held. An opened folder or workbook with several tables shows dovetail's proposal, and Rediscover asks it again. A single table has nothing to relate, so it is opened without a model.

**How dovetail runs.** dovetail is linked into this binary at a pinned commit, with its machine-learning typer left out, and runs as a child process of it: `main` hands the process to dovetail's command line when `BRIGHTFIELD_RUN_AS_DOVETAIL` is set, as it does for arc under `BRIGHTFIELD_RUN_AS_ARC`, because dovetail's entry point reads the process's arguments. Each pass runs `dovetail model` with the Protocol's data packages, the model already held as `--base` so the explorer's decisions are carried through, and, for the full pass, the sample pass's proposal as `--verify`. The child writes to a file of its own run, which Brightfield reads and renames into place only if no newer pass has started since; a superseded pass's child is killed and its files removed, and files left by a run that did not finish are removed by the next pass. A full pass removes the sample proposal once it has used it, so a later full pass never verifies an old one.

**Why a copy of the database.** dovetail opens its database read-only, and DuckDB will not let another process write a file one process holds open. The pane runs arc over the Protocol after every save while a full pass may still be running, so pointing dovetail at the Protocol's own database would make an edit's run fail. Each pass copies the database (and its log, when there is one) under a lock that the own-files flow's runs also take, and dovetail reads the copy. The lock is held for the copy only, never for the pass, so an edit waits at most for the copy. Holding runs back until a full pass landed was the other way, and it would have made the silver tables and their joins' measurements lag each edit by a whole pass.

**When dovetail cannot answer.** If dovetail's sample pass fails during an open, the folder opens on the stand-in's model, every table unclear with no joins, and the full pass then asks dovetail again, saying in the status line why when it fails too. A failed Rediscover says why and leaves the model as it was. A join's `warning` has one home: Brightfield's own measurement over the silver tables, after each run, overwrites the warning a full pass wrote, since the silver tables are what charts read.

**Combined tables.** dovetail combines tables that are one kind of thing split across files (a partition, a series of snapshots, a duplicate) into a dataset whose source is a query over the parts' raw tables. That dataset gets the silver table, built from its query, and each part, marked `combined_into` it, gets none; joins are measured against the combined table. Leaving out or deleting a combined dataset while its parts still point at it is refused, as stranding a fold is; folding a combined dataset into a host that keeps its table is allowed, and its rows reach the host's. dovetail's query does not carry the lineage columns yet, so a combined table's are empty until it does. A reference folded into its host is written as one `STRUCT` column named by `fold_column` (falling back to the reference dataset's name), and charts, filters, and column cards read its leaf fields as `category.name`.

**Hand edits and passes.** A hand edit in the file view marks an element the explorer's only where the text differs from the text the editor started from. Where the two agree, the element takes the model's current version, so a pass that changed it while the editor held older text is not reverted by an unrelated edit.

### Open in Brightfield, and trust

The first hour Hugh described for a stranger starts before the app: they meet a Protocol on a page of meridian.online, shared on social, in a message or by email, open it, and are then encouraged to make one of their own. He ruled that Open in Brightfield must be visible. The website's half (the button on each Protocol page, its link previews, and the fallback for a visitor without Brightfield) is the website's own work, and builds against the format here.

**The link** is `brightfield://open?url=<address>`: the scheme `brightfield`, the host `open`, and one `url` query parameter, percent-encoded as a query value is, whose value is an `https` address with the host `meridian.online` or one ending in `.meridian.online`. For example, `brightfield://open?url=https://meridian.online/protocols/usgs/earthquakes_2025.zip`. Other query parameters are ignored. A link with no `url` or with two, an address over `http`, or one on another host (`meridian.online.evil.example` among them) is refused with a sentence saying why, before anything is fetched. Brightfield registers the scheme in its `Info.plist` and takes the link from macOS's get-URL Apple Event, including the one that launches it. The download runs on a worker with a progress banner. It follows at most 5 redirects, checking each address it is sent to as the link's own was, so a redirect off meridian.online is refused, and it gives up after 30 seconds with no bytes arriving, so a stalled server cannot hold the one download the window runs at a time; a second link while one downloads is refused with a banner. A refused link or a failed download says "Could not open that link".

**The archive** is a `.zip` whose top level is one Protocol folder holding `arcform.yaml`. Each source it reads is a file inside that folder, addressed relative to it, or a remote address its steps fetch, as the example Protocols' `http_fetch` steps do. Before anything is written, Brightfield checks every entry: none may be absolute, hold `..` or be a link; two whose paths differ only in case are refused, since a Mac writes one file for both; there are at most 10,000 entries, and the sizes their headers declare add up to at most 2 GiB. It refuses, naming the path, a Protocol that names an absolute path on the Mac it was made on, which could run on no other Mac, or a relative path that climbs out of its folder. The check reads the manifest's `db:` and `dotenv:` paths, each step's `sql:` path, the file literals in each `.sql` file the archive holds (the arguments of DuckDB's file readers such as `read_csv` and `sqlite_scan`, and the literal after `FROM`, `JOIN`, `ATTACH`, `IF NOT EXISTS`, `TO`, `LOAD` or `DATABASE`, but not a pattern after `SIMILAR TO` or `IS [NOT] DISTINCT FROM`), the tables in `.sources.json`, and the resource paths of each data package. The Protocol is then unpacked into the Protocols folder under its top folder's name, `-2` and so on on a clash, with its manifest as written, counting the bytes actually written and stopping at the same 2 GiB, since a header can understate a size. It is written into a hidden folder in the Protocols folder first and moved under its name only once every entry is written, so a stopped unpack leaves nothing, and one the app quits under leaves no half-written Protocol; the next launch removes the hidden folder it left. Brightfield does not register for every `.zip` in Finder, which would take over Finder's handling of all of them; it takes an archive through the link, `⌘O`, the picker and a drop. A local archive unpacks on a worker, as a link's does, with a banner naming it, so one near the size limit does not hold the window; a refused one says "Could not open that archive". The unpack starts as soon as the archive is handed over, and the Protocol opens once it lands, with the close question asked then over whatever draft the window holds, so an edit made while it unpacked is asked about too. An archive handed over among other files says the rest were not opened once it lands, and says nothing of them when it is refused. One archive downloads or unpacks at a time: another archive or link while one runs is refused with a banner saying which is still running. An archive handed over while the close question is up waits behind it, as any open does. A local folder or workbook still opens on the UI thread.

**The results an archive carries.** The first picture still comes before any question, so an archive carries its last run's results and a restricted Protocol draws tiles for its `dashboards/`, `charts/` and `panels/` from them. The results are either the database the manifest's `db:` names inside the Protocol folder (in arc's own working-database format, as `examples/protocol/edgar_gleif` keeps `db: build/edgar_gleif.db`) or Parquet tables in `.results/` beside the charts (the format Share writes, with the tables read by `dashboards/`, `charts/`, `panels/` and any bound report). A restricted Protocol that carries neither opens showing its spine with its tiles saying it has not run when it has files in `panels/`, and opens on its graph otherwise.

**Trust.** Hugh adopted the shape of VS Code's Workspace Trust: a Protocol's steps are SQL, which can read and write any file on the Mac, so a Protocol Brightfield did not make runs nothing until the explorer trusts it.

- **Restricted.** A Protocol with no record in the trust store, and under no trusted folder, opens restricted: one from a link or an archive, and any Protocol folder Brightfield did not make, wherever it sits. Its spine, steps and their SQL, and the sources it reads and fetches are shown; no arc run, fetch or extension load happens, and its charts are pictures, since opening a tile live (a brush, an edit, its Data pane) re-queries through sessions the confinement does not reach. A band over the canvas says where it came from (the link's host, the archive, or the folder it sits in) and offers Trust this Protocol, or Trust a folder above it, up to the home folder. There is no dialog, and no key or palette verb trusts a Protocol, so no keystroke can. Trust reopens the Protocol as any open does, with the close question first over a draft.
- **An operator this Brightfield does not know.** arc refuses a manifest whole when a step names an operator outside the catalog of the arc Brightfield pins, or a version of one it lacks, which a Protocol written for a newer arc may do. Refused whole, the explorer would see nothing of it, so Brightfield reads past such a step (`crates/brightfield-shell/src/unknown_operator.rs`): arc is handed a stand-in `command:` step that keeps the step's name, `depends_on:` and `produces:`, and the step is put back as an operator step arc does not know. The Protocol opens restricted in either edition, trusted or not, with its spine, steps and SQL drawn. The band says "Step geocode_places uses the operator geocode@1, which this version of Brightfield does not know.", then that its steps will not run and that a newer Brightfield may run it, and offers no Trust, since trust would not let the step run, and Run is refused in the same words. The spine draws only what that step's `depends_on:` and `produces:` declare, since what its operator reads and makes is known only to the arc that has it. An archive or door link holding such a Protocol unpacks, and its folder then opens the same way. A malformed operator reference, a `with:` block a known operator does not take, or a step that is an operator and something else at once is not a newer arc's, and arc still refuses it in its own words.
- **Confined drawing.** A restricted Protocol's charts read only the results it carries (its shipped database or `.results/`), copied to a Parquet snapshot: DuckDB's `allowed_directories` is set to the snapshot (and the shipped database while it is copied), external access is off, extension autoload and autoinstall are off and the extension repository does not resolve, and the session spills into a folder inside its snapshot rather than the system's temporary folder, which DuckDB would otherwise let it read. arc's panel check is skipped for it, since that opens the database without the bound, and a chart naming a missing table says so in its own tile.
- **Trusted.** Protocols Brightfield makes itself (from a data file, a folder, or New Protocol, wherever it is made) are trusted. Trust is a record in `trust.json`, in the config folder beside `preferences.json`, and never inferred from what a folder holds or where it sits: no marker, layout or location can make one trusted, so an archive unpacked into `~/Documents/Protocols` stays restricted until trusted, and a copy of a Protocol made in Finder is a new folder Brightfield did not make. A record keeps the folder's path and its identity on disk (its volume, file number and the moment it was made), so a Finder move on the same volume keeps a Protocol trusted, and a folder made where a trusted one was is a different folder. Rename, Location and the Preferences move repoint a record by path, so a copy across volumes follows too, and a volume renumbered on remount is matched by path.
- **A folder can be trusted with everything under it**, the Protocols folder included, and that covers Protocols added beneath it later. Hugh chose VS Code's rule over a narrower one, accepting that an archive unpacked into a trusted Protocols folder then arrives trusted and a link opens and can run without a band. A folder's trust is recorded against that folder, so a new Protocols folder is not trusted because the old one was, and a Protocol trusted only through a folder above it is given a record of its own when the explorer renames or moves it, so a move they asked for never leaves it restricted. Preferences lists the trusted folders, each with Remove; a Protocol trusted only through a removed folder opens restricted from its next open. A Protocol's own record is taken away with `untrust-protocol` (`⌘⇧U`, or the palette over the open Protocol). Every Protocol Brightfield makes is recorded as trusted, so a list of them in Preferences would be long; the verb acts on the Protocol in front of the explorer instead, as rename does. Revoking opens the Protocol again at once, restricted, as Trust opens it again at once, trusted, so the window never shows a Protocol able to run that the store no longer trusts. Over a draft the reopen asks the close question first; kept editing, the Protocol stays on the canvas as it was drawn, and no arc run of it starts, from Run, the model pane or a save, until it is trusted again. A Protocol a folder above it still trusts stays trusted and open, and the window says to remove that folder in Preferences.
- **Protocols from before trust.** The first launch of a build that keeps trust records, once, the own-files Protocols in the Protocols folder and in the older Application Support folder, and the Protocols in Recents of a shape Brightfield writes (a one-step or generated Protocol beside its data, or an own-files Protocol of no, one or several sources), as trusted. After that, the store gains a record only when Brightfield makes a Protocol or the explorer presses Trust.
- **What is gated.** Each open that reaches a Protocol: the front door, Recents and the tree, the picker, `⌘O`, Finder and Open With, the Dock, drops, links, the relaunch that restores the last Protocol, and the command line (whether named by its folder or its `arcform.yaml`). A restricted Protocol counts as open, not the front door, even with nothing to draw, and the window watches its folder as it does any open Protocol's. The front door's shipped starts are not gated.

### Numbers and dates from a column's type

A file opens with each value written the way its type is read: money as money, rates as percentages, years as `2024`, on tile axes, in the grid and in a dot chart's tooltip. [Numbers and dates formatted from a column's type](docs/column-formats.md) sets out the design and the reasons for each of its rulings.

- **FineType says what a label implies**, in a display block per label (a d3-format or d3-time-format specifier, and whether the value is money, a fraction or a size in bytes), vendored beside its casts. Brightfield keeps no table of its own; it adds what only the data shows (the scale, a percentage's precision, the currency symbol and negative style the file used), and an explorer's recorded preference wins over both.
- **The column record** is the source's `datapackage.json`: each field's FineType label, whether it was accepted, and one `x-brightfield` object holding `written` (how the source wrote the column) and `prefer` (the explorer's format). A Protocol keeps it in `packages/`, and a lone file's record lives in Brightfield's data folder, keyed by the file's path. Every open reads it back, so a cast column keeps the label that says what it was.
- **A lone file is cast on open**, through FineType's projection, when its label is trusted, the cast gives a type a format reads, the column is not already stored as a number, and every non-null value casts. The casts are declared in the chart file as `TRY` casts over the file, so a rebuild and another Mosaic tool read the columns as cast; each cast column's raw text is kept beside it.
- **A generated tile writes its formats in Mosaic's terms**: `xTickFormat`, an axis title naming the unit (`revenue (£bn)`), a bin over a scaled expression, a listed year domain, and gridlines. Only `$` reaches a tick, since a chart file carries no locale; any other symbol is named in the title. Unformatted continuous number axes group thousands, as Plot's do; a band of whole numbers with no format prints them ungrouped (DEV-0019).

### Chart versions

Each chart file Brightfield saves, including each panel file, is recorded in arcform's local history (`~/.arcform/history`, or `$ARCFORM_HISTORY_DIR`): the text a Save replaces, the text it writes, and the text a window closes without saving. A panel's Versions list joins that store with `protocol-versions.jsonl`, the log arc keeps in the Protocol's folder, which names each version, when it was made and by which route. The WHO column shows that route: Brightfield, arc (command line), or arc (agent tool) for arc's MCP server. The log travels with the folder and the store's text does not, and the store keeps only a file's newest versions, so a version the log names whose text the store does not hold is listed with its text marked as not kept on this machine, dimmed, and cannot be shown or stepped back to.

### The chrome

The chrome is what the window draws around the content: the menu bar, the title band, the ribbon, the spine, the pane headers, the inspector, the console and the status band. Its job is context, so that a glance away from the content hands back what ran, where the analyst is and what can be done next, with a command's key shown wherever an analyst looks for one: the menus, the palette, a hover, the ribbon's row and the Keys sheet that `?` opens. The window is two tones, a frame and the sheets the content stands on, with no line between regions at rest but the rule under an open ribbon's row, and it is never smaller than 960 by 640 points. `docs/chrome.md` says what each region is for and the rulings behind them.

- **The title band** is the window's top edge: the mark, the document's name, which opens the Protocol's Name and Location fields when pressed, the ribbon's tabs, Share and Run. A run's progress stands in Run's place while the run is under way, and Run is drawn filled, with its key, only while a saved step is owed a run.
- **The ribbon** is collapsed to its tabs at rest, and a press on a tab drops that tab's commands in a row under the title band. Left open, its command row is a band under the title band (`docs/ribbon.md`). Open, the header is two rows, and collapsed it is one.
- **The navigator rail** lists the open places above the spine of the Protocol's steps (`docs/open-places.md`). ⇧⌘B takes the spine between a thin column of state marks, a list and the graph, and ⌘P opens any table or view by name.
- **The canvas** shows one node in one activity. Its pane header names the node and the step that made it and switches between Grid, Chart and Model, and ⌘\ splits it into a chart and the rows it reads. The header's controls draw their names alone and name their keys on hover.
- **The right rail** has two tabs: Columns, one row and an optional card for each column of the table in the grid (`docs/column-explorer.md`), and Details, one stack of sections describing the selection (`docs/inspector.md`).
- **The console** is the bottom rail (below).
- **The status band** leads with the count for what the canvas holds, then names the focused node, activity and column. At its right end the run status says how the Protocol's last run went and opens the console when clicked, and `Press ? for keys` says where the keys are listed. After a command is chosen with the pointer, its centre names the command's key for four seconds.

### The console

The bottom rail is the console, with five tabs: Run log, Problems, Versions, Editor and Tests.

- **Run log** receives each step's line as the step finishes during a run (`load · ok`, or `load · ok · 1.2s` when the stream carries a step duration or a `running` timestamp; today's `arc` writes `{step, state, ts}` on completion alone, so live lines omit the duration until `arc` emits one). When the run ends, the captured runner output follows those lines under the run's id and outcome. A run read from a record carries no log, since arc writes none, so it shows the header alone.
- **Problems** lists each step the last run failed, and each check that warned, in run order, with what the record says of it: the asset the failure left unmade, or for a check how it fared, the risk it guards against and the rows it returned (`docs/inspector.md`, "A table's checks and measures"). The run record carries no error text of its own, so the error arc printed is in the Run log. Over a run with none, it says "The last run had no problems."
- **Versions** is the chart's versions (see Chart versions above).
- **Editor** shows the chart file's YAML, the read-only SQL of the step in front, or the open Protocol's `tests.yaml` when opened from Tests. Hugh accepted it as a fourth tab when the chrome was designed, since leaving it out would remove the only way to edit a chart file by hand.
- **Tests** runs `arc test` on the open Protocol (all tests or one test at a time), lists each declared test as passed, failed or not run alongside the risk it guards and what happened on failure, and opens `tests.yaml` in the Editor tab for editing.
- **Put away, the console draws nothing,** and the canvas reaches the status band. The status band's run status says how the last run went (`Not run yet`, `Ran just now, 1.9 s`, `Failed 23 Oct`), and a click on it opens the console on the Run log.
- **Open, the console's strip says the latest entry at its trailing end,** beside the `Close` that puts it away. During a run, the latest entry is the newest finished step's line. Otherwise it is the last run's state (`last run · failed`), or, for a run that ended before arc wrote a record, the last line of its log, which is the one place the reason is.
- **⌘J opens and closes the console.** It used to move the grid between the canvas and the bottom rail; the grid now lives on the canvas and the split shows it beside a chart. ⇧⌘L, ⇧⌘M and ⇧⌘Y open the console on Run log, Problems and Versions; ⇧⌘M is Problems in VS Code. The palette lists Console, Run log, Problems, Versions and Tests; Tests has no key of its own, the Editor tab is opened from the console's strip or from **Edit tests.yaml**, and Console is on the Window menu.

### Commands, menus and keys

Every command is one entry in the key registry (`crates/brightfield-keys`): its name, its label, its keys, and what it needs before it can act. The palette, the menu bar and the ribbon all read that entry, so a command is named, keyed and greyed the same way wherever it appears. `docs/ribbon.md` says what the ribbon's tabs list and how a greyed command says why.

- **A command declares what it needs, with the sentence it says when a need is unmet.** A need is a count of sources, a selected column (picked in Columns in the inspector on the right, as the greyed sentence says), something selected or on the canvas (a Protocol, its graph, a chart, a table's rows, a grid cell, an asset, a removable step, the model, a table or a join in it), an edition, or a condition the window holds (a selection on the chart, a column kept from the shelf, unsaved work, a Protocol to run, something to save, a Protocol folder, trust, a data file to reload, the shelf drawn). The window reports what it holds as one value (`MeridianApp::situation`), and a command's availability is that value read against its needs: available, or missing with the first unmet need's sentence, such as "Organise joins needs two or more sources. Add another source first."
- **An unavailable command stays visible and says what it needs.** Hugh's call in the chrome's design: a command the selection cannot take keeps its place, greyed, with a sentence naming the missing input, because a command that vanishes cannot be discovered and a greyed one that does not say why is a dead end. The palette lists such a command with its sentence and says the sentence in place of running it; it used to leave the row out. Greyed means a missing input and not a missing feature.
- **The keyboard is learnable from the screen.** Hugh's call: the best grid explorer he has used took a long time to learn because its keys are not shown, so Brightfield shows a command's key wherever an analyst looks for one. Each menu item shows its command's key, and so do its palette row, the ribbon's row when it is dropped or open, the hover on its control and the Keys sheet that `?` opens. The pane header's controls (the activity switcher, New chart and Step back) and the title band's Share and Run draw their names alone and name the key on hover, and New chart is not drawn where the header has no room for it. Run draws its key only while it is the window's one filled button. The design ruling's reason: an analyst finds keys through the menu bar, the palette, a long hover and `?`, and a key on every control at rest made the frame louder than the content. The status band says `Press ? for keys` (`docs/chrome.md`).
- **Conditions are a fifth kind of need,** beside sources, a column, a selection and an edition. Undo, Clear selection, Save, Run and Reload depend on what the window holds and on none of the other four, and without a condition they would read live and do nothing. Save, Save editor changes, Run and Stop trusting each wait on a condition of their own, since each acts in a different set of windows: Save waits on any unsaved change, Save editor changes on the YAML editor's text alone, Run on a Protocol it can run, saved or not, and Stop trusting on a Protocol kept in a folder.
- **The menu bar is eight menus built from the command list** (`brightfield_keys::menu_bar`): Brightfield, File, Edit, View, Protocol, Data, Window and Help. A menu holds commands and not motions: a cursor step, a pan and a pane's own navigation are in the Keys sheet and the palette. A label is in sentence case, and a menu adds "…" where choosing the item asks for something more. No command is in two menus, and a test holds that each menu command is built and has a key.
- **On macOS the menus are native, and they claim no key.** An item shows its command's key, or a chord written after its title ("Remove step  D D"), and the menus answer AppKit that none of them has a key equivalent for an event. So each key keeps the one path it had, through the window's own handlers: a letter typed into a text field is typed, and ⌘S with the YAML editor holding the keys is the editor's. The cost is that Minimize carries no working ⌘M. As a menu opens, its items are greyed from what the window last published, with the command's sentence as the tooltip. The Brightfield menu is the app menu winit makes, with Preferences… and Quit routed to the window as before.
- **On a host with no menu bar, the mark in the title band opens the same menus,** on the front door too, with keys written as that host writes them (Ctrl+O). There the mark cannot also lead home, so Home is the File menu's third item and ⇧⌘H. On macOS the mark still goes home.
- **A command chosen from a menu goes to the window on its open queue,** as a file opened from the Finder does, and is applied with the frame's own requests. The window performs it where it is available and says its sentence in a toast where it is not. A command chosen under the palette, the Keys sheet or quick open closes that picker first. While a sheet waits on an answer (Preferences, the sources browser, the close question) each menu item is greyed with one sentence and a chosen command is dropped, except Quit and Save, whose keys are read under a sheet too; Save stands down under the close question, which asks about saving itself.
- **Every key the Keys sheet lists reaches a handler.** The window records the command each key performed, and `tests/keys_answered.rs` presses every binding of a built command, in each of the contexts a binding can name, in a window where the command can act; it fails on a key no handler took, and on a context no sweep presses. Four listed keys reached nothing before this and are wired: ⌘⇧P opens the palette Space opens, ⌘⇧U stops trusting the open Protocol, ⌘⇧R reads its data file again, and Esc lets go of the chart's selection, after an overlay, a field holding the keyboard and the shelf have had the key. `tests/menu_commands.rs` chooses every menu command where it is available and fails on one nothing performed.
- **A command whose feature is not built is reserved, and is on no menu and not in the Keys sheet.** Reserved today: the chart's mark verbs and its colour scheme cycle (editing a chart from the keys), the moves between a chart's plots (a focus that moves between them), and presentation, the spec reload and the gallery (the workspace shell). A reserved verb binds no key, so its old key is free. A command joins the menus when the feature behind it is built.

## Platform Support

- **macOS** — primary target (Metal via wgpu). Full support; the whole suite, pixel tier included, runs here.
- **Linux** — secondary target (Vulkan via wgpu). The stack supports it; the system-dependency matrix is not yet CI-validated.
- **Windows** — the egui/wgpu stack supports it in principle; unvalidated.

## Distribution

One native binary, no runtime dependencies beyond the OS graphics stack — no
server, no webview, no language runtime, and no network required to start,
render, or open a local protocol. A release artifact carries one more
executable: the official DuckDB v2.0.1 command-line shell (`engine/duckdb` in
the tarball, `Contents/Helpers/duckdb` in the app), which the Run control hands
a Protocol's SQL steps to so a run needs nothing installed.
`scripts/fetch-duckdb-cli.sh` pins it by sha256; `scripts/package.sh` stages it
when `BRIGHTFIELD_DUCKDB_CLI` names the directory that script wrote. A local
build may leave it out; a release may not. The release reads it back out of
both packaged artifacts with `scripts/check-artifact-engine.sh`, and fails the
job when it is missing, is not the pinned bytes, or is not the DuckDB the
binary links. On the native leg the packaged binary's `--check-engine` runs it.

Each tagged release is installed with `brew install meridian-online/tap/brightfield` (the same as `brew install --cask`), and the installed binary carries the headless exports (`export-pdf`, `export-png`, `export-data`) as well as the window. Brightfield is a cask, not a formula, so the installed app is the notarised one, unmodified; an older formula install moves to the cask on `brew update` once you trust it with `brew trust --cask meridian-online/tap/brightfield`, or by hand with `brew uninstall --formula brightfield` and then `brew install --cask meridian-online/tap/brightfield`. The release workflow's `update-homebrew` job moves the tap to the new release: it writes `Casks/brightfield.rb` in [meridian-online/homebrew-tap](https://github.com/meridian-online/homebrew-tap) with `scripts/write-brightfield-cask.sh` to address that tag's disk images and checksums, only when the build was notarised, and checks each address before it pushes, so the cask never points at a release that is not there. Edit the cask in that script, not in the tap. A release's notes are its section in [CHANGELOG.md](CHANGELOG.md), and a tag with no section there, or whose number is not the shell crate's version, fails before anything is published.

A release built with Meridian's Developer ID is published as a full GitHub release, which GitHub shows as the latest. The app in its disk image is signed and notarised by Apple with the ticket stapled to it, so it opens from a browser download as any other application does. The tarball's binary is signed with the same Developer ID, but a tarball cannot be notarised, so the release notes say to unpack it with `tar` in a terminal rather than in Finder. A build made without the signing secrets is ad-hoc signed and published as a pre-release, and the `update-homebrew` job refuses it, so the cask never moves to it. v0.1.9 was the first full release; every release before it is a pre-release.

```bash
# Package: release build → linked-library audit (OS allowlist) →
# brightfield-<version>-<target>.tar.gz + .sha256 under dist/
scripts/package.sh

# Prove the air-gapped claim against the artifact itself: a negative control
# (curl must FAIL inside the jail), then the *packaged* binary refuses a remote
# spec by name, and runs an agent-written Protocol and draws its charts to a PDF
# and a PNG, with the network denied (sandbox-exec / unshare -rn) and no window
scripts/verify-airgapped.sh dist/brightfield-*.tar.gz
```

The tarball contains the binary, `LICENSE`, the third-party notices in `licenses/`,
a README, the DuckDB engine, the FineType bundle and the examples: everything its
own verification opens. Tag pushes run the same
`package.sh` per target in CI (`.github/workflows/release.yml`) and lift the
results onto a GitHub release; the `<tool>-<version>-<target>.tar.gz` +
`.sha256` asset naming is the contract the `install.meridian.online`
convention consumes.

A release tag is `v` and three numbers, and it must match `version` in `crates/brightfield-shell/Cargo.toml` and have a section in [`CHANGELOG.md`](CHANGELOG.md), with no entry left waiting in `changelog.d/`. The release workflow's first job, `tag-guard`, refuses any other tag before anything is built, and publishes that section at the head of the release notes. `CHANGELOG.md` says how to cut a release.

### Editions and the Mac App Store

Brightfield ships two desktop editions from the same code base, both free and MIT-licensed, differing in what they may run. The Mac App Store edition is not in the Store yet; install Brightfield Studio with Homebrew or the `.dmg`.

| Edition | Channel | Bundle ID | What it runs |
| --- | --- | --- | --- |
| **Brightfield** (`managed-edition`) | Mac App Store | `online.meridian.brightfield` | Sandboxed under App Sandbox. Runs `arc`'s built-in operators, the bundled FineType CLI helper, and the DuckDB extensions compiled into the app (`autocomplete`, `excel`, `sqlite`, `postgres`, `mysql`, `httpfs`, `ducklake`, `spatial`, and `finetype`, alongside core `parquet`, `json`, and `icu`). Runs no program outside the app bundle and installs no extensions over the network. |
| **Brightfield Studio** (default build) | Self-installed (Homebrew cask, notarised `.dmg` download, tarball) | `online.meridian.brightfield.direct` | Unsandboxed. Runs everything: `command:` steps, shell preconditions, outside programs such as `uv`, any DuckDB extension, and the `brightfield` CLI command. |

**What runs and what opens restricted.** In the Mac App Store edition, Protocols using SQL steps, `arc`'s built-in operators (including `http_fetch`, `ducklake_publish`, and `finetype_validate`), downloaded asset packs (stored inside the app's sandbox container), Keychain-backed secrets, and the compiled-in DuckDB extensions run as they do in Brightfield Studio. Standalone `INSTALL spatial; LOAD spatial;` (or `INSTALL <name> FROM core`) statements for compiled-in extensions are skipped automatically by `arc` so Protocols authored for Studio run without edits. A Protocol that uses a `command:` step, a shell precondition, an operator that starts an outside program (such as `uv`), an unbundled DuckDB extension, `FORCE INSTALL` or `UPDATE EXTENSIONS`, or a connection or secret requiring an unbundled extension opens in restricted mode: its spine, steps, SQL, and any saved results remain visible, no step runs, and the banner names the first step that needs Brightfield Studio. Trusting the Protocol does not lift an edition restriction.

**First open and the Protocols folder.** Cold launch asks for no folder up front. Opening or dropping a raw data file before choosing a Protocols folder stages its Protocol inside the app's sandbox container so you reach your data immediately. The first time you save a staged Protocol (`⌘S`), choose **New Protocol** (`⌘N`), open a Protocol archive or `brightfield://open` link, or set the folder in Preferences (`⌘,`), Brightfield asks once where to keep your Protocols (proposing `Protocols` inside `~/Documents`, or offering an existing `~/Documents/Protocols`) and saves a read-write bookmark for it.

**Folder grants and refused access.** Under App Sandbox, Brightfield reads and writes only your granted folders, `~/Downloads` (covered by the Downloads entitlement), and its sandbox container. Grants are kept as read-write security-scoped bookmarks in `grants.json` inside the container, resolved automatically on relaunch; moved or renamed folders are followed and re-saved, and folders on unmounted external drives are remembered until the drive returns. Opening a Protocol's `arcform.yaml` alone asks for its enclosing folder rather than drawing a Protocol without its models, and the sources browser lists granted folders and Downloads alongside **Allow access to a folder…**. Whenever macOS blocks a model read, source read, run, or write (in either edition), the window raises the **Brightfield cannot access a file** banner naming the path and how to allow it (prompting to grant an uncovered folder in the Store edition, or pointing to file permissions / System Settings); for refused model reads, headless `brightfield-shot` also exits `3` after writing its PNG rather than treating a half-read Protocol as success.

**Opening from Terminal.** The Mac App Store edition installs no `brightfield` binary on `PATH`. Use macOS's `open -a Brightfield <path>`, which enters through the same open-documents event as Finder and grants Brightfield access to the path. To keep a short `brightfield` command in your shell, add a function to `~/.zshrc` or `~/.bashrc`:

```sh
brightfield() {
  open -a Brightfield "$@"
}
```

See [`docs/app-sandbox.md`](docs/app-sandbox.md) for the managed edition's architecture, design rulings, and sandbox measurements, [`docs/managed-duckdb.md`](docs/managed-duckdb.md) for the statically linked DuckDB build and parity gate, and [`packaging/README.md`](packaging/README.md) for the Store bundle layout and signing path.

## Technology Stack

| Component | Technology | Rationale |
|-----------|-----------|-----------|
| Language | Rust | Performance, memory safety, single-language stack |
| 2D scene renderer | Vello (via wgpu) | GPU-accelerated vector 2D; marks, axes, scales, legends drawn as a retained `Scene`; renders live and headless |
| Application shell | egui + eframe (+ egui_tiles, egui_table) | Window, docked panes, spec editor, and widget chrome; hosts and presents the Vello scene on a shared wgpu device |
| Query engine | DuckDB via duckdb-rs | Best-in-class analytical database, in-process, Arrow-native |
| Data transfer | Apache Arrow (arrow-rs) | Zero-copy columnar format, shared between DuckDB and renderer |
| Spec format | Mosaic spec (YAML/JSON) | Best available declarative grammar, portable, well-documented |
| YAML / JSON | serde + serde_yaml / serde_json | Standard Rust deserialisation |
| Geo support | DuckDB spatial extension | GeoJSON handling within the database |

## Success Criteria

- A Mosaic YAML spec defining a two-view cross-filtered dashboard over a large Parquet file stays fluid as the table grows: interaction latency independent of row count for the aggregating marks, where a pre-aggregated summary can stand in for the source. A row-level mark such as a raw scatter has no such summary, so its cost tracks the rows and this criterion does not claim it — [what makes an interaction fast](docs/interaction-speed.md) says which marks fall on which side of that line. That is a *property to demonstrate, not a figure to inherit* — Mosaic's published numbers were measured on Mosaic's coordinator, and this project quotes only numbers measured here. The measured record, with its machine, dataset and methodology, lives in [`benchmarks/`](benchmarks/); re-measure with `./scripts/bench-baseline.sh`. A CI gate (`scripts/check-borrowed-benchmarks.sh`) keeps upstream figures from being restated as ours.
- The same spec, unmodified, produces equivalent output to Mosaic's web rendering.
- The application is a single native binary with no runtime dependencies beyond system graphics drivers.

## Status

Early development. The project is in the discovery and design phase. The architecture favours vertical slices — a working end-to-end pipeline for a single chart type — over horizontal layers completed in isolation.

Feature cards and specifications are tracked centrally, outside this repository.

## Relationship to the Meridian Ecosystem

Brightfield is part of the [Meridian](https://meridian.online) project family, alongside [FineType](https://github.com/meridian-online/finetype) and [Arcform](https://github.com/meridian-online/arcform).

- **FineType** classifies and validates text data types, providing a transformation contract from raw text to typed DuckDB expressions.
- **Arcform** orchestrates local-first analytical pipelines — ingestion, validation, modelling, and export.
- **Brightfield** renders the resulting data interactively as native GPU-accelerated dashboards.

The three libraries are designed to compose: Arcform prepares data, FineType types it, and Brightfield visualises it.

### Working on the design system alongside brightfield

Brightfield's look — every colour, gap, radius, and the egui `Style`/`Visuals`/font
bridge — comes from the [Meridian design system](https://github.com/meridian-online/design),
consumed as two git dependencies: `meridian-design` (the framework-neutral tokens) and
`meridian-egui` (the egui emitter). Both are pinned once, in the workspace root `Cargo.toml`, and the crates that use them inherit that entry.

To iterate on a token or the theme bridge without a publish-and-bump round trip, clone the
design repo **beside** this one so the two sit side by side:

```
meridian-online/
  brightfield/      ← this repo
  design/           ← git clone of meridian-online/design
```

Both crates resolve from the git revision the workspace root `Cargo.toml` pins, so no sibling
clone is needed to build. To work on the two together, add a local, uncommitted
`[patch."https://github.com/meridian-online/design"]` section there that redirects both crates to
`../design/meridian-design` and `../design/meridian-egui`. A change in the clone is then picked
up on the next `cargo build` here.

The fastest way to *see* a design-system change in context is the in-app gallery: run the
shell with `BRIGHTFIELD_GALLERY=1` and a **Gallery** tab joins the chart view, rendering
the shared component vocabulary — rows, pills, chips, the query line, the focus ring, the
icon set — inside the real window, under the live theme, each entry with a status pill so
unfinished coverage is visible rather than absent. Headlessly,

```sh
cargo run -p brightfield-shell --bin brightfield-shot -- \
  --gallery list-row --out list-row.png --theme dark
```

captures one component solo through the same deterministic pipeline the pixel tests use
(`--size WxH` is honoured on this path). The per-component conformance gate lives in
`crates/brightfield-shell/tests/gallery_gate.rs`.

### Regenerating the protocol frame published outside this repo

A published picture of Brightfield rendering the `edgar_gleif` Protocol — outline rail and
DAG, without the operator rail or the steps band — is a build output, not a screenshot taken
once by hand:

```sh
BRIGHTFIELD_PROTOCOL_OFFLINE=1 cargo run -p brightfield-shell --bin brightfield-shot -- \
  --spec examples/protocol/edgar_gleif/arcform.yaml --scale 1.0 --theme light \
  --crop 1000x815+0+0 --out brightfield-protocol-light.png
```

Swap `--theme dark` for the dark variant. `--crop WxH+X+Y` trims the capture after it is
rendered (see the flag's own doc comment in `src/bin/brightfield-shot.rs`); the pixels are
the same deterministic real-UI capture `--spec`/`--gallery` always produce, only the file on
disk is the named rectangle instead of the whole window, written at the smallest of the 18
PNG compression/filter combinations this crate's `image` dependency exposes (measured over
this picture; see [`write_png_smallest`](crates/brightfield-shell/src/capture.rs)'s own doc
comment for the numbers and why `NoFilter` wins here specifically). Running the command twice
on the same commit writes byte-identical files, down to the SHA-256 — the capture path has no
wall-clock or randomness in it (see `capture.rs`'s module doc), and the encoding is pinned to
one setting rather than left to a default that could move. That determinism is a property of
running *this* command, not of the PNG format: a file cut by a different tool (ImageMagick,
Pillow, `oxipng`) will not match these bytes even when its pixels are identical, because
different encoders produce different compressed streams for the same input. Diff decoded
pixels, not files, when comparing across tools.

### Regenerating the homepage's picture

The picture of Brightfield on [meridian.online](https://meridian.online) is the dashboard it
generates for the California Housing sample, in both themes at 2x, cut at a release tag so it
shows what the installed app draws:

```sh
cargo build -p brightfield-shell --bin brightfield-shot
scripts/homepage-plate.sh target/debug/brightfield-shot out/
```

The script opens the file in a 1320x814 point window (`--size`), clicks its way to the whole
dashboard and crops away the run log and status bands. Its clicks are fixed positions, so look at
both pictures before publishing them: a changed layout can send a click astray without an error.
`--size` is what makes the text larger on the page; `--scale` only makes it sharper.

### Recording the first hour as a clip

`brightfield-shot --clip <data file> --out clip.mp4` records the real window opening a file, drawing its dashboard, brushing a chart and copying it. [`docs/clip.md`](docs/clip.md) says what it needs and what it shows.

### The arcform dependency (`arc`)

Brightfield **loads, validates and edits** `arcform.yaml` specs with the
[`arc` crate](https://github.com/meridian-online/arcform) — the same loader, the same
validators and the same format-preserving write path the `arc` binary itself uses. There is
deliberately **no brightfield-side copy of the spec schema**: two schemas drift, one cannot.
A spec this app accepts and a spec `arc run` accepts are the same thing by construction, and
edits made here preserve every byte they do not target (asserted by the hand-authored corpus
under `crates/brightfield-protocol/tests/corpus/`).

**What is pinned, and why.** `arc` is pre-1.0, so the root `Cargo.toml`'s
`[workspace.dependencies]` pins it by git **rev** (`arc = { git = …/arcform, rev = <sha>,
default-features = false }` — the default `cli` feature is a binary entry point that parses
the caller's argv, so it is switched off). `brightfield-protocol` and `brightfield-shell`
both inherit that one entry; the shell adds the `cli` feature to run a Protocol as a child
process, `opendal` so that process can fetch from and list remote storage, and `libpostal` so it can run `parse_international_address`, the operator that splits addresses from any country. `libpostal` compiles libpostal's C source and links it statically, which needs `make` and a C compiler, and for GCC 14 and later `CFLAGS=-Wno-incompatible-pointer-types` in the environment of the build (arc sets that in its own `.cargo/config.toml`, which Cargo does not apply to a dependency). Treat every bump as potentially breaking and move deliberately.

**One sqlparser.** arc parses SQL with crates.io `sqlparser`, and the workspace's own `sqlparser` entry is held on the same version, so Cargo.lock resolves one sqlparser for both. When an arc bump moves its sqlparser, move the workspace entry with it in the same change. Cargo.lock also lists sqlparser 0.60, which `polars-sql` asks for: the crates behind arc's `stata_write` name `polars-sql` as an optional dependency and nothing turns it on, so that sqlparser is never compiled. The upstream package is named `arcform`; the root entry says `package = "arcform"` so the crate stays `arc` in this workspace's source.

**To bump the pin**, move two things in lockstep, in one commit:

1. the `rev` on `arc` in the root `[workspace.dependencies]`;
2. `Cargo.lock` — run a build, and if the resolver pulls a transitive dep above the CI
   toolchain pin (`tree-sitter-iter` has done this: arc pins `yamlpath = "=1.27.0"`, but a
   fresh resolve can still float its deps), pin it back with
   `cargo update <crate>@<ver> --precise <ok-ver>`.

A pull request that moves the pin runs the DuckDB parity check in its gate (`docs/pull-request-gate.md`, "When the parity check runs").

arc pins `duckdb` exactly, so a bump that moves arc's DuckDB moves the workspace `duckdb` pin and the CLI pin in `scripts/fetch-duckdb-cli.sh` with it, and the version named in the Distribution section above. `the_linked_duckdb_is_the_release_the_cli_is_pinned_to` fails when the linked DuckDB and the CLI pin name different releases, as it would if a libduckdb-sys release compiled its DuckDB under a development version again (1.20000.0 did, and the workspace defined the release's version for its build until 1.20001.0). The packaging scripts read the CLI version from that pin, and `scripts/check-artifact-engine.sh` refuses a release whose pin and `libduckdb-sys` in `Cargo.lock` name different DuckDBs.

**How far the pin lags open-analytics.** open-analytics' Protocols may use arc operators newer than this pin, and that is allowed: the two repositories move at their own pace, and the gate tests Brightfield's own Protocols (the gallery starts, the vendored `examples/protocol` copy and the committed fixtures). Bump the pin when Brightfield needs what the newer arc has. The pin once drifted three weeks behind arcform's operator catalog with no signal but somebody opening a published Protocol in the shell and reading `unknown operator 'text_embed' (not in the operator catalog)`, so the nightly reports the lag: `crates/brightfield-protocol/tests/sibling_manifests.rs` loads every `arcform.yaml` on open-analytics' `main` through the pinned `arc` and lists each one refused, with arc's own diagnostic, and the nightly posts the count as its `nightly-open-analytics` status without failing its verdict. Its two tests are `#[ignore]`d because their input is not in this checkout; the `sibling-manifests` step runs them with `--ignored` and holds libtest's executed count to a floor, so a filter matching nothing cannot pass for coverage. To run it against a sibling clone:

```
cargo xtask ci --step sibling-manifests
```

Then run the whole suite: `crates/brightfield-protocol/tests/roundtrip.rs` is the canary for
write-path behaviour changes, and the protocol/render/shell fixtures are the canary for
validator tightening (arc's gate rejects what the old in-tree parser tolerated — an armless
step, an unknown operator, an incomplete `with:` block — so a stricter arc surfaces here as
fixture failures, which is the point).

**DuckDB note:** arc's engine links DuckDB even when only the spec library is consumed.
`brightfield-protocol` therefore enables `duckdb/bundled` (compiled from source) so the
workspace builds hermetically — no system `libduckdb`, no `DUCKDB_LIB_DIR`, on any machine
or CI runner.

## License

MIT — see [`LICENSE`](LICENSE)

## Contributing

Bug reports, fixes, documentation and tests are welcome directly; a new feature starts as an issue. [CONTRIBUTING.md](CONTRIBUTING.md) says how to build and test Brightfield, what the Mac App Store edition can run, and how to extend it.

## Credits

Part of the [Meridian](https://meridian.online) project.

Built with [Vello](https://github.com/linebender/vello) (Linebender's GPU 2D scene renderer) on [wgpu](https://wgpu.rs/), hosted in [egui](https://github.com/emilk/egui)/[eframe](https://github.com/emilk/egui/tree/main/crates/eframe), with text shaped by [skrifa](https://github.com/googlefonts/fontations), [DuckDB](https://duckdb.org) via [duckdb-rs](https://crates.io/crates/duckdb), [Apache Arrow](https://arrow.apache.org/) via [arrow-rs](https://github.com/apache/arrow-rs), and [Serde](https://serde.rs).

Chart labels are rendered with [Inter](https://rsms.me/inter/), bundled (with its SIL Open Font License 1.1) via the Meridian design crate.

Spec format, grammar-of-graphics semantics, param/selection model, and query optimisation strategies derived from the [Mosaic](https://idl.uw.edu/mosaic/) project (UW IDL + CMU DIG — see [Mosaic TVCG'24](https://idl.uw.edu/papers/mosaic)).

Interaction and dashboard design informed by [Embedding Atlas](https://github.com/apple/embedding-atlas) (Apple, MIT licence) — its schema-inferred default dashboard, ghosted total-behind-filtered histograms, saved SQL predicates, and point-map-as-chart treatment. Design study only; no Embedding Atlas code is vendored here. See Ren, Hohman, Lin & Moritz, *Embedding Atlas: Low-Friction, Interactive Embedding Visualization*, [arXiv:2505.06386](https://arxiv.org/abs/2505.06386).
