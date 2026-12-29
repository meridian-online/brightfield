# Share

Share is how an analyst answers "I need to tell someone" about what they made. A Share button beside Run opens a menu that hands over the selected chart's picture, the selected table's rows, or the Protocol itself as an archive that runs on arrival. Read this before changing the Share menu, the rows export, the Save a copy to share dialog, the archive Share writes, or an early-access link.

## Why three hand-overs

An analyst tells someone in one of three ways, and each means something different:

- **A picture says "look at this insight."** It is pasted into a chat or a slide.
- **A file says "here's the cut you asked for."** It is the cleaned rows of one table, for someone who will open them in a spreadsheet.
- **The Protocol says "let's work on this together."** It assumes the receiver will open it in Brightfield and run it.

Offering all three for every node would be a list of every format. The menu offers the one that fits what is selected, plus the Protocol.

Each hand-over also has a next step it cannot do yet: keeping a chart published, sending rows on a schedule, working on one Protocol together. The menu names that step at the moment of sharing, as a quiet row that opens meridian.online's early-access page in the browser. No price is shown and nothing can be bought. Brightfield itself sends nothing over the network.

## The Share menu

The `share` verb (⌘⌥S, Global, so it opens from any pane) opens the menu below the Share button at the right of the title band, beside Run. It needs an open Protocol; on the front door it says so. `share_menu.rs` holds the pure part: which sections show and which verbs each lists. The window draws them (`MeridianApp::share_menu_ui`) with the design system's `Popover::show_menu`, `menu_item` and `menu_separator`.

The menu shows the selected node's section first, then the Protocol's. Each section has a quiet heading naming what it shares: the chart's title, the table's name, the Protocol's name.

| What is selected | Section | Rows, in order |
|---|---|---|
| A chart: a chart node, a dashboard, or a panel opened from its tile | Picture | `copy-chart-picture`, `export-chart-picture`, `early-access-publish` |
| A table: a step in the spine or graph, or the grid over it | Rows | `save-rows-excel`, `save-rows-csv`, `early-access-schedule` |
| Always | Protocol | `share-protocol`, `early-access-collaborate` |

- **A chart over a table shares its picture.** Both the chart and the table's rows are in focus there, and the picture is what the chart is for (`share_menu::sections`).
- **The panel grid keeps the picture section, greyed.** With no tile open there is no chart to draw, so the picture rows are unavailable with "Open a tile to share its picture." They stay listed because the picture is what the grid is there to hand over, and the sentence says how to reach one.
- **Every row is a registered verb.** The menu offers nothing the palette, the ribbon's Publish tab and the keys do not reach too, and each row reads its label, keycap and unavailable sentence through `ribbon::ribbon_views`, as the ribbon does. A row that opens a dialog or the save panel ends in an ellipsis, and an early-access row ends in ↗ (`share_menu::menu_label`).
- **A row that writes a file names its format.** The menu reads "Export chart as PNG…", "Save rows as Excel (.xlsx)…", "Save rows as CSV (.csv)…" and "Save a copy (.zip)…" (`share_menu::file_label`), so an explorer knows what lands on disk before the save panel opens. These words are the menu's alone: the palette and the ribbon keep each command's own label, which is what the palette searches and ranks (`docs/palette-search.md`), and a refusal sentence keeps naming the command by that label. Copy chart as picture writes no file and names none. The early-access rows keep their own words, with ↗ and no price. The menu is as wide as its widest label, so a named format never wraps.
- **Keys.** The arrows walk the rows and wrap, Enter takes the row under the cursor, and Escape or a press outside closes the menu. Every greyed row states why it is unavailable inline directly beneath the disabled row.

The ribbon's Publish tab lists `share`, the two picture verbs, the two rows verbs and `share-protocol`.

## The picture

The picture rows are the chart-picture verbs that were there before Share: the plot under the pointer, or the first plot, drawn as the headless export draws it with its legend beside or under it (`chart_picture::render_plot`). Copy confirms with a toast, and so does a saved picture ("Exported <name>.png").

- **The name it is offered under.** The save panel opens in the Protocol's `exports/` folder with the chart's own name, the one Rename chart shows: a draft's name, or the stem of the saved chart's or dashboard's file (`MeridianApp::chart_name_on_canvas`). A panel opened from its tile offers the panel's file name, and the table's generated dashboard, which has no name of its own, offers its title. With neither, it offers `chart`.
- **The panel opens once the menu has gone.** The save panel blocks the window, so whatever is on the screen when it opens stays there behind it. The Share menu closes in the frame its row is picked, but that frame was drawn with the menu open, so the panel waits two frames (`SAVE_DIALOG_WAIT_FRAMES`) and opens over a window that no longer shows the menu. The rows' save panel waits the same way.
- **A map's picture leaves out the pane's empty space.** A map keeps its shape, so in a box taller than it needs, such as a portrait pane beside the grid, it is drawn centred with empty space above and below it. Its picture closes each run of empty rows outside the rows the map spans (`legend::map_span`) up to 12 points (`chart_picture::MAP_PICTURE_GAP`), so what is handed over is the heading, the map and its legend at the map's own shape. Rows inside the map, such as the sea between two coasts, are never closed. `tests/choropleth_pick.rs` (`a_named_maps_picture_has_its_title_and_legend_and_not_the_panes_empty_space`) holds the name, the heading, the legend and the shape.

`early-access-publish` ("Keep it published") opens the early-access page with `want=publish`.

## The rows

`save-rows-excel` and `save-rows-csv` save the selected table's rows from the window (`MeridianApp::save_node_rows`).

- **The rows are the node's whole output, as its last run left it.** They are copied from the last run's database, so a draft filter or sort in the grid is not applied. The file is a hand-over of the table, and a draft is not yet part of the Protocol.
- **Both wait for a run and for trust.** A node that has not run says "Run the Protocol to save its rows." Saving runs a `COPY` in DuckDB over the Protocol's database, so a Protocol nobody has trusted is refused before its database is touched.
- **The header row counts against the sheet.** An Excel sheet holds 1,048,576 rows including the header, so at most 1,048,575 data rows fit (`export::XLSX_MAX_ROWS`, `fits_a_sheet`). A larger table greys the Excel row with a sentence that offers CSV, and `export_table` checks the count again before it loads the extension or touches the file.
- **Excel is written by DuckDB's `excel` extension**, through the one copy path the `export-data` command also uses (`export::export_table`, `DataFormat::Xlsx`, and `--format xlsx` on the command line). The managed edition has the extension compiled in; the full edition installs it on first use. A date arrives as an Excel date and a decimal as a number, not as text; `export_cli.rs` reads a written workbook back to hold that.
- **Where it saves.** The save panel opens in the Protocol's `exports/` folder, with the table's name and the format's extension. A toast says "Saved <name>".

`early-access-schedule` ("Send it on a schedule") opens the early-access page with `want=schedule`.

Parquet stays on the command line, because a spreadsheet user cannot open it. The PDF report stays a Publish command and is not a Share row.

## The Protocol

`share-protocol` ("Save a copy (.zip)…" in the menu) opens a dialog titled "Share <name>". Before anything is written it lists every source, each credentials file, and the last run's results in aligned Item, Size, and Status columns without separator dots, followed by one plain sentence explaining that shared Protocols open in restricted mode until the recipient clicks Trust. `share_protocol.rs` holds the logic (`plan`, `bring_in`, `write_archive`) and `share_dialog.rs` draws it.

The row is not called "Save Protocol" because `save-protocol` is already ⌘S, and two commands of that name would be ambiguous in the palette.

### The travel rule

**A Protocol travels only if it can be faithfully recreated where it lands.** Its steps clean data downstream and never change a source, so reaching the same sources, named the same way, is enough to reproduce it. A Protocol that arrives and runs differently from how it ran for the sender is a failure, and that includes one whose receiver points a missing source at their own copy: Hugh ruled that this is a deviation in the Protocol and bad data practice. So Share refuses a Protocol that cannot travel, says why and what to do instead, and never offers repointing.

`share_protocol::plan` reads every source path the archive opener checks (the manifest's database and dotenv list, step SQL including steps inside blocks, `for_each.file`, `wait.for.file`, inline SQL in `only_if` and `wait.for.query`, `.sources.json`, each `datapackage.json`, and fetch operators) and gives each a `Fate`:

| Source | Fate | What the dialog says |
|---|---|---|
| A URL, an S3 or DuckLake location: anything reached the same way from any Mac | `Reference` | Travels as a reference |
| A file inside the Protocol's folder, up to 10 MB | `Travels` | Travels in the folder |
| A file outside the folder, up to 10 MB | `BringIn` | Outside the folder; bring in to travel |
| A local file over 10 MB, inside the folder or not | `TooLarge` | Over 10 MB, cannot travel |

- **The 10 MB line** (`SEED_LIMIT`) is Hugh's "some data is small and can travel", expressed as a size. A file of exactly 10 MB travels, and one byte more does not. A local database file read as a source is a file under the same rule.
- **Inside means inside once links are followed.** A path reached through an absolute path, `..` or a symlink that leaves the folder counts as outside, so it is never listed as travelling in the folder.
- **Paths the opener would refuse are blockers too:** a `step.sql` outside the folder, a SQL output path or glob outside it, or a local source that is missing.
- **A path written as a pattern is read as the file it names.** DuckDB's file readers take a path as a pattern, so a load step over `data [2024]/a.csv` is written `data [[]2024]/a.csv`, which names that file alone (`brightfield_engine::file_pattern`). Share reads it back to the plain path when that file is there, and writes the rewritten path as a pattern again. A Protocol's rename and move do the same for a source kept in its folder. The lineage column, `.sources.json` and `datapackage.json` hold the plain path. SQLite and DuckDB files are opened by their plain path, since neither is read as a pattern.

### Bringing files in

A Protocol made by opening the analyst's own files reads each file from outside its folder, by absolute path. That path is written in the load step's SQL, `.sources.json` and `datapackage.json`, and it lands in every row, because the load step's `__source_file` lineage column holds it and later steps may sort by it.

A copy made only inside the archive would therefore run differently on arrival, and keeping the path would send the sender's home folder and username with every row. So when every outside file is small, the dialog offers one action on the sender's Mac first, "Bring 2 files into sales_review (3.4 MB)". `share_protocol::bring_in`:

- snapshots every Protocol file it will change into arc's per-file history before it writes, so each can be restored;
- copies each outside file to `data/<name>`, taking `-2`, `-3` and so on when a name is taken;
- rewrites every place that names the file to the relative `data/<name>`, and rewrites any inside source named by an absolute or escaping path to its relative path too, so no absolute path is left.

The window then runs the Protocol again. The sender's Protocol and the archive are then the same Protocol, and no home path travels. The dialog says what changes: the original files stay where they are, and the Protocol reads its own copies from then on, so a later edit to an original no longer reaches it.

### A refusal

A blocker shows as a warning `Callout` in the dialog, titled with the blocker's sentence. Its body says that the recipient's copy could not read the data, and what to do instead (`share_dialog::blocker_body`):

- **A file over 10 MB.** The body names each such file with its size, says it is over the 10 MB limit and stored only on this computer, and gives two ways round it: storage both people can read (https, S3), or a managed dataset.
- **Any other refused path**, such as a dotenv file or a `step.sql` outside the folder, or a missing source, which the opener would refuse. The body names no file and offers moving it inside the Protocol's folder first, then the same two.

The "Managed datasets ↗" link beside the callout performs `early-access-dataset`, which opens the early-access page with `want=dataset`.

### When Save is available

Save gives one reason at a time (`share_dialog::save_unavailable_reason`), in this order:

1. The blocker's sentence, such as "ledger.parquet cannot travel." It comes first because running would not clear it.
2. "Bring the files in first." It comes next because bringing files in runs the Protocol.
3. "Run the Protocol to share it." The last run must match the current steps, with no unsaved work in the window, which also covers a Protocol that has never run. Otherwise the charts on arrival would show results the steps no longer produce.

Save opens the save panel in `exports/` with `<name>.zip`, writes the archive, and a toast says "Saved <name>.zip".

### What the archive holds

`write_archive` writes what Brightfield's opener accepts: a `.zip` whose top level is one folder named after the Protocol, holding `arcform.yaml`. A name with spaces or non-ASCII letters keeps them.

It is built from an allow-list, not from the whole folder minus exclusions, so nothing leaves that the dialog did not list. It holds:

- the authored files: `arcform.yaml` and the SQL files it names (`sql:`, `check:`, and `measure:` steps including those inside blocks, and hooks), `models/`, `charts/`, `dashboards/`, `panels/`, the configured bound report (`arcform.yaml`'s `report:` path, or `report.md` when present), each `packages/*/datapackage.json`, `.sources.json`, the model file and the provenance log;
- the small files that travel;
- `.results/`: the tables read by `panels/`, `charts/`, `dashboards/` (including charts embedded by dashboards), and the bound report (deduplicated from `arc::spec::report_dependencies`), written as Parquet from the last run's database, plus `.results/run-summary.json` written from `arc::spec::run_summary` when a run exists (carrying run metadata, step and asset summaries, measures, and check verdicts, with local host paths scrubbed). Together they allow charts, dashboards, and the bound report preview to render on arrival before the receiver presses Trust without opening a DuckDB database or executing Protocol SQL. The dialog lists their combined size because they hold rows and summaries of the analyst's data. `protocol_panels::load_shipped`, `protocol_panels::load_report_charts`, and `export::prepare_report` read `.results/` when the folder carries no database or runs in confined mode.

It never holds:

- a dotenv file the manifest names, since those hold credentials. The dialog lists each as "stays here: credentials", and the manifest keeps naming it for the receiver to supply their own;
- secret values stored in local Keychain. Declared secret environment-variable names travel in `arcform.yaml`, and the dialog lists each declared secret from `arc::spec::required_secrets` as "stays here: stored in your Keychain (only its name travels, in the Protocol file)";
- the working database, since the results travel as `.results/` and a run rebuilds it;
- the `.profile` folder, `exports/`, hidden files, or any other file nobody reads;
- a link entry: every entry is a regular file, and a symlink under an allow-listed path that points outside the folder is refused.

Before the archive is moved to the chosen path, Share checks it with the opener's own checks (`protocol_archive::check_archive`) and holds it to the opener's entry and size limits (`Limits::ARCHIVE`). A Protocol Share writes is never one Brightfield refuses to open, and a refused archive leaves no file behind.

### On arrival

Nothing new is needed. The archive opens restricted, as every archive does: it shows its spine, steps, SQL, charts, and bound report preview (reading `.results/*.parquet` and `.results/run-summary.json` with zero SQL execution), and runs nothing until the receiver presses Trust. Run then reproduces the sender's results.

The canvas draws one tile per file in `dashboards/`, then `charts/`, then `panels/` (`protocol_panels::load_shipped`), each from the shipped results with DuckDB confined to them.

- **A file in `panels/` that is an exact copy of a chart or dashboard is drawn once.** Archives made for a Brightfield that drew only `panels/` before trust carry their charts in both folders.
- **A chart file, or a chart a dashboard names, that is a link leading outside the Protocol's folder is refused** in its own tile, and the others draw.
- **A Protocol that carries no results and has nothing in `panels/` opens on its graph.** One with `panels/` says it has not run yet.
- **A chart or dashboard added or edited while the Protocol is open restricted is drawn again**, as a panel is.

`early-access-collaborate` ("Hosted protocols") is always in the Protocol section and opens the early-access page with `want=collaborate`. It is the better way for two people to keep working on one Protocol, since a hand-over has no merge.

## The early-access links

`share_door.rs` builds the one URL, `https://meridian.online/early-access?want=<tag>&utm_source=brightfield&utm_medium=share`, and the window opens it in the default browser with `ctx.open_url`.

| Verb | Label | `want` | Where it shows |
|---|---|---|---|
| `early-access-publish` | Keep it published | `publish` | the picture section |
| `early-access-schedule` | Send it on a schedule | `schedule` | the rows section |
| `early-access-collaborate` | Hosted protocols | `collaborate` | the Protocol section |
| `early-access-dataset` | Managed datasets | `dataset` | beside a refusal in the dialog |

A new tag needs the page on meridian.online to take it first, so the sign-up is tagged with what was asked for.

## Rulings

- **A Share button and a Share menu, not more Publish commands or the system share panel.** One place to start, aware of what is selected, with room for the early-access rows and the Protocol's travel list. Commands on the ribbon alone would leave Share no single place and nowhere to show what travels. The system share panel is macOS only, while Brightfield also targets Linux and Windows, and it cannot show the travel list or the early-access rows. It may join the picture section later.
- **The control is the Share button and what it opens is the Share menu.** Hugh set those names in place of a term borrowed from other software.
- **A Protocol runs on arrival exactly as it ran here, or it does not travel.** No repointing a missing source at the receiver's copy.
- **Data and credentials never leave without having been listed.** Hence the allow-list, the results row with its size, and dotenv files that stay.
- **An early-access row is an offer, never an ad.** It is quiet, it shows no price, and it opens a page in the browser.
- **Nothing is uploaded, hosted or sent by Brightfield.**
- **"Hosted protocols"** is the public name Hugh set for managed Protocol runs.
- **Left out on purpose:** SVG, a credit on exported pictures, and live collaboration (a collaborator list or permissions). Live collaboration belongs to Hosted protocols; the title band leaves room beside Share for it.

## Tests

| Target | What it holds |
|---|---|
| `--lib share_menu`, `--test shell share_menu::` | the sections for each selection, the button, the key, Escape, and a row performing its verb |
| `--lib share_door`, `--test shell share_door::` | the URL for each tag, and that a door verb opens the browser and sends nothing |
| `--test shell share_rows::`, `--test shell export_cli::` | whole-output rows, the wait for a run, and a workbook whose dates are dates |
| `--lib share_protocol` | each source's fate, the 10 MB edge, `..` and symlinks, dotenv files, blockers |
| `--test shell share_bring_in::` | relative lineage after bringing in, name clashes, restoring from history |
| `--test shell share_archive::` | charts and bound reports drawing before Trust, the allow-list, configured report paths, `.results/run-summary.json`, a spaced non-ASCII name, the opener's limits |
| `--test gpu --test-threads 1 report_view::` | unpacking a shared `.zip` archive with no `.duckdb` and previewing its bound report before Trust with zero SQL execution |
| `--test shell share_protocol_window::` | the dialog: Save's reasons, the callout, bringing in then saving, the managed-datasets link |

These are `brightfield-shell` test targets, which the pull-request gate leaves to the nightly, so run the ones a change touches before pushing.
