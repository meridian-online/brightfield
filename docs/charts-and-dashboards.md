# Charts, dashboards and the suggestion four-square

A chart is a node of the Protocol graph with a file of its own, and a dashboard is a node that arranges charts by name. This doc covers where those files live, what Chart does over a table or view, how a column changed on the shelf is drawn, and how a new chart starts from the suggestion four-square and becomes a file. Read it before changing chart or dashboard nodes, the `charts/` or `dashboards/` folders, the Chart activity or the Which chart sheet, New chart, drafts, Save of a chart, Rename chart, or the preview run that gives a node its rows.

## What a chart and a dashboard are

- **A chart** is a Mosaic spec holding one plot, saved as `charts/<name>.yaml` in the Protocol's folder. Its node id is `chart.<protocol>.<slug>`. It is a spine row under each table or view its `data:` block reads. The graph has one edge from each such table, since a plot's marks may each read a different table.
- **A dashboard** arranges charts by name, and may also hold plots written into its own file. It is saved as `dashboards/<name>.yaml`, with node id `dashboard.<protocol>.<slug>`. Its edges run from each chart it names, and from each table that one of its own plots reads.
- **Why chart and dashboard nodes.** Hugh's reason, when he approved the design: "Yes, that matches how I see analysts working". A chart is something an explorer makes about one result. A dashboard is where several such charts are put together.
- **The folders.** Hugh's view of the split: "Yes, that split makes sense". `panels/` is kept free for the Panel, which is a dashboard that ends in an action.
- **Reading back.** When a Protocol opens, Brightfield reads `charts/` and `dashboards/` itself and adds a node for each file, without waiting on arc. On a trusted hand-written or agent-authored Protocol whose last run has produced the tables a `dashboards/` file (or, when there are no dashboards, a `charts/` file) reads, `Boot::open` composes and opens that dashboard directly beside its primary table's rows without writing into the Protocol's folder, falling back to the Protocol graph when no run has produced those tables yet.
- **Older Protocols.** A Protocol whose `panels/` holds an agent's files still opens in the panel-tile window, and Brightfield never moves those files. A `panels/<name>.yaml` that Brightfield saved before this change is still read as that Protocol's dashboard, so it does not open in tile mode.
- **Tables by name.** A saved chart reads the Protocol's tables by name, as agent panels read the run's tables, never by an absolute path to a copy. That keeps the file portable and lets it survive a rerun, and it is something arc can check. When Save writes a chart, it strips the rows entry the window added to draw it. Tables read only inside a SQL `data:` entry count as read too (`protocol_panels::query_tables`). The scan skips string literals, comments, a `FROM` inside a function call such as `EXTRACT(year FROM d)`, and names the query defines with `WITH`. Every consumer also ignores any name that is not a table or view the Protocol holds.
- **The generated dashboard.** It exists only for the table the file opened as. A raw single-file drop opens on that table's compact Data Grid while keeping the generated dashboard live behind it for Chart (`⌥⌘C`) and Split (`⌘\`); a saved chart or authored Protocol opens on its dashboard. Saving the generated dashboard writes `dashboards/<table>.yaml`, whose id is the same as the generated one, so it comes back as the same node on reopen. Its tables and joins copies go to `dashboards/tables/` and `dashboards/joins/`. Moving to another node adds no generated dashboard there.
- **What the generated dashboard leaves out.** Each column gets one tile or one reason for having none, and the reasons are written into the spec as comments. A column with no values, one value, an identifying label, internal staging lineage metadata (`__source_file`, `__source_part`, `__source_row`, which `chart_kinds::fields_of` also excludes from `New chart` suggestions), or text too wide to rank has no tile. Nor does an integer column that numbers the rows: whole numbers in an unbroken run, one to a row, as a row id is. Its histogram is a flat block, and as the file's first column it would take the largest pane. The test reads the column's profile: an integer type, a run from minimum to maximum exactly as long as the rows that hold a value, and a distinct count within a tenth of that. An id with gaps is not caught, because a profile cannot tell it from a measure that never repeats.
- **What the window composes.** Only the dashboard generated behind an opened table composes its hero alone, since no surface draws its other tiles: the table's columns are described in the right rail's Columns tab (`docs/column-explorer.md`). A version of it on show composes its hero alone too, since it is drawn in the same hero pane. The tiles stay in the spec, and in the file Save writes. The window opens at the size a generated dashboard has always asked for, the hero with the grid pane beside it. Every other dashboard composes its whole page, hero and tiles: an authored dashboard, a saved dashboard opened from its file over its table's rows and a version of it on show, and a dashboard draft picked from the suggestions, which draws the page its saved file will (`ChartDoc::supports_plot_placements`, false for a page with no tile columns).
- **A true/false column** is ranked like any other category. Its two values are a band on a positional axis, so a bar over a `BOOLEAN` column draws, in a generated dashboard and in a written spec alike.

## How a dashboard names a chart

Mosaic has no include, so Brightfield's composer does the work.

- A layout entry `chart: <name>` may stand anywhere a component may, including inside `hconcat:` or `vconcat:`.
- Before parsing, `dashboard_file::resolve` replaces each such entry with the named chart's root component, and merges the chart's `data:` and `params:` into the dashboard's. On a clash, the dashboard's own entries win.
- A missing chart draws as a one-mark text plot that reads *No chart named <name> in charts/.*
- Plots that come from named charts draw and cross-filter, but take no shelf edits. The shelf reads an inline plot only.
- What resolve drops: a named chart's `config` and `plotDefaults`. A relative `file:` in a named chart is resolved against the dashboard's folder.

## Chart over any table or view

The Chart activity works over any table or view node:

| What reads the node | What Chart does |
|---|---|
| Nothing | Opens a new draft on the suggestion four-square. |
| One chart or dashboard | Opens it, as before. |
| Several | Raises the Which chart sheet, listing each reader by name and kind. The generated dashboard's row reads `<table> · dashboard`, and *New chart* is always the last row. |

- `ProtocolModel::charts_reading` lists both chart and dashboard nodes, whether they read the table directly or through a chart. Its order is the graph's edge order.
- Opening a saved chart or dashboard reads it through `dashboard_file::DrawnOver`. That resolves its `chart:` entries, points the held table's name at the held rows, and reads any other table from the last run. The same binding serves the file watcher's re-read after an outside edit and the Versions panel's view of an older version, so the three cannot drift apart. The re-read happens only while the chart holds no unsaved work.
- An opened saved chart draws beside its rows in the split, and its edits save into its own file.
- **Split** (`split-canvas`, `⌘\`) pairs a chart with the rows it reads, so it is greyed with *Split needs a table and the chart that reads it on the canvas.* wherever it would change nothing: over the graph, the model pane, panel tiles, a table no chart reads, or a still standalone chart. Its need is the condition `CanvasSplits`, which the window works out from the same logic the split runs (`canvas_splits`), so the palette, the menus and the key say the same sentence and a listed live row always acts.
- Chart and New chart are greyed with a sentence when they can do nothing. New chart is greyed over the model pane, over panel tiles, and over another node of a Protocol that has no folder yet (*Save the Protocol to chart this node.*). Chart is greyed over the model pane, over the panel gallery or an open panel tile, over a Report or an unselected workflow graph (no table in focus; use the Report's Back button or Esc), and over another node of an unsaved Protocol; when a panel-tile Protocol is showing a standalone table Grid or a workflow graph with a table selected, Chart returns to the panel that was open (or the All Panels gallery) after checking for unsaved table edits.
- **New chart** (`new-chart`, ⌥⌘N, global) opens the editor and the suggestion four-square over the table or view in focus, whether or not anything reads it. Its scores are 3/4/3 for frequency, mnemonic and convention. ⌥⌘N needs a check on a real keyboard, since a dead-key layout could take the chord first.

## The window moves to the node in focus

The window holds one table and one chart document at a time.

- When Chart or Grid is used over a node the window does not hold, that node becomes the held one. Its rows come from the Protocol's last run, and going back reloads the earlier node from its file. Hugh chose this over holding several nodes live: it is the smallest change to a window built around one table and one chart, and the other approach can be built on top of it later.
- Every route goes through one door: the canvas latch starts `follow_the_canvas`, which moves to another table via `move_to_node` for a grid, or opens any chart or dashboard via `open_chart_node` (moving to its table first when needed, including holding a table from the last run on a trusted hand-written Protocol directly from the Protocol graph without opening Grid first). Places, ⌘P, spine rows (including saved charts and dashboards), the graph chip and the activity keys all pass through it. So does the leave question below.

## The preview run and the sample

When no run has reached the node, Brightfield runs the Protocol on its own as a preview run (`run::mark_preview`). It runs the whole Protocol, because `arc run` takes no target. While it runs, the pane reads *Running the Protocol to show <label>…*.

Hugh asked for one exception, for a step that would fetch from the network: "fetch 1,000 rows instead of showing nothing? That's what we'd do with a grid view". A preview never fetches a whole source unasked.

- **A needed fetch.** When a step the node needs would fetch from the network and its output is not on disk, Brightfield works on a scratch copy of the Protocol. There it writes the first 1,000 rows of that source, read through DuckDB with `LIMIT 1000` and chosen by extension (CSV, Parquet or JSON). It drops the fetch steps, runs arc in the copy, and reads the node's rows from it. The pane says the rows are a sample, and its *Run in full* control starts the explorer's own whole run.
- **A source that cannot be sampled.** A source in another format, a zip for example, is offered *Run in full*, with the sentence *<source> is not rows Brightfield can sample; a full run fetches it.*
- **Other fetches.** When the Protocol has network steps the node does not need, the preview runs in a scratch copy with those steps removed, so they are not fetched either. A Protocol that fetches nothing is previewed in place.
- **Writes stay in the scratch copy.** A sample whose `db:` or `out:` points outside the folder is refused. The copy leaves out `.git`, databases and fetched files, and does not follow symlinks.
- **Closing waits for an in-flight preview.** Quitting, or closing the window on the front door while a node preview run is in flight (plain or sampled), waits for it to finish cleanly under the same waiting banner as a full run (`MeridianApp::work_outstanding`) so a plain preview writes and marks its run record and a sample cleans up its scratch copy. A second close or quit closes immediately, and no new preview or deferred run starts while the window is waiting to close.

## The suggestion four-square

A new chart opens the chart editor with a live shelf above, and the four-square in the empty chart area below. Hugh's direction was that "the starter dashboard is useful but it does assume a lot". The four-square shows "any time someone wants to create a new chart - regardless of if one already exists".

- **The cells.** Cells 1 to 3 are the first three chart kinds from `chart_kinds::registry()` that apply to the node's columns, in the registry's order of preference. Each is bound as the first-look chooser would bind it. Cell 4 is the dashboard generated for the node: picking it loads the full generated dashboard over every plottable column, while its preview draws a compact layout (`Dashboard::to_preview_spec`) of the hero beside at most three stacked column tiles with a compact gutter and no rotated y-axis titles, composed at a legible minimum box (`480x380` logical points) and fit-scaled into the cell so wide tables stay legible without squashing tiles or colliding vertical text.
- **How the cells draw.** Each cell draws live on the canvas through `present_keyed`. Cell compositions run off the UI thread on a single-slot latest-request-wins worker (`FourSquareWorker`), materialising small local file sources once per cell and streaming each finished picture back to the canvas as it lands (showing *Drawing…* on first load and keeping prior rasters across settled resizes and theme changes). Picking a cell or leaving the draft cancels any in-flight preview batch between cells and clears the `EngineQuery` activity cleanly. `capture_window` waits for `MeridianApp::four_square_pending()` alongside `regions_pending()` so headless captures photograph finished previews deterministically.
- **The choropleth's cell.** A table with a column of countries is offered the choropleth in its place in that order. Its cell draws no picture until it is picked, and says what picking it writes into the Protocol. `docs/maps.md` says how the pick works and what a Save or an unsaved draft does with what it wrote.
- **A cell with no kind.** When fewer than three kinds apply, an unfilled cell takes the next kind in order that does not apply, and reads *<description>: <bind error>*. A cell is never blank.
- **Binding.** Each cell's spec is bound to the node's table by name (`chart_kinds::rebind_source`). A derived suggestion's SQL entry is named `<table>_derived` and reads `FROM "<table>"`, so no suggestion reads the opened file's name.
- **The shelf works from the start.** It is usable before any cell is picked, so an explorer can build from columns without picking. No suggestion needs typing before it shows.

## Drafts

- **Making a draft.** Picking a chart cell makes a draft chart: its plot goes on the shelf and the four-square gives way. The dashboard cell makes a draft dashboard, which draws its whole page, hero and tiles, in the chart pane as its saved file will. A draft is a place, with the tab `<draft name> · Chart` and the dirty dot once something is picked.
- **The draft's name.** It is `<node label>_<kind id>`, or `<node label>_dashboard`, slugged. `_2`, `_3` and so on are added until no file in the folder has the name and, for a dashboard, no table or view label matches it, ignoring case. One helper works out the file a draft's Save would write. The leave question names that file, and a draft kept as a version is filed under it.
- **When a draft is unsaved.** A draft with no cell picked and no column put is not unsaved work, and leaves without asking. Once a cell is picked or a column lands, the pane reads Edited until Cmd+S.
- **Saving.** Cmd+S writes `charts/<name>.yaml` or `dashboards/<name>.yaml` in the Protocol's folder, saving the Protocol first when it has no folder. It then adds the node to the graph and the spine, and the node holds the canvas. Save never writes to `panels/`. In the App Store edition with no Protocols folder granted, a draft's Save waits on that folder's panel.
- **Leaving asks first.** Leaving includes moving to another node, opening another chart, closing the draft's place and closing the window. Each goes through the close question whenever the window holds any unsaved work: draft edits, edits to the held dashboard, typed statements, an unrecorded grid view or removed steps. Keep editing puts back what the canvas held. A draft whose node disappears on a relayout is kept as a version, and a toast says so.

## A column changed on the shelf loads its page on a worker

A column put on a channel from the shelf (the cursor moved onto it in a cell's list, or a column kept by `Enter`, a click or the Outline's `z`) and a typed settings row are drawn from a page loaded again: `LiveDashboard::load` opens a DuckDB session over the chart's data and `present` runs every mark. On a 14,132-row earthquakes file each colour changed on the dashboard's map showed the wait cursor, since every column the list's cursor passed held the window's thread for that load.

- **The load runs on a worker** (`ChartDoc::install_shelf_preview` hands it to `begin_shelf_load`). The window draws the page it has, the activity area shows an engine query, and the page is drawn on the frame it lands (`ChartDoc::poll_shelf_load`, at the head of each frame). `main` turns it on (`MeridianApp::loading_shelf_pages_on_a_worker`); it is off by default so a suite that previews a column in one call reads the page in the next.
- **One load at a time, and the last page asked for wins.** A load cannot be stopped once it runs, so the shelf's pages load on one thread (`ShelfWorker`): a request made while a load runs waits in a single slot, and a newer one replaces it there. A cursor held down on a list, or a title typed into a row, runs at most the load under way and the newest one. A column moved onto while another's page loads drops that load, and a request still waiting is taken back. Every edit to the kept page (a scale switch, a settings row, an undo), a version drawn and a document replaced either lets a kept load land first or drops a preview's, so a page that lands is drawn at the viewport and ink the window has then, and no spec is compared.
- **A keep that lands rebinds the shelf.** A column kept while its page loads is kept when the page lands, and the band and any open list may have read the page before it: a list opened in between shows the old column. The keep lands either on the frame head's `poll_shelf_load` or inside `settle_shelf_keep`, which a Save, an undo, a settings row or a new preview calls first. Both record it, and the next frame head (`ChartDoc::take_shelf_keep_landed`) rebinds the band and the list to the channels the kept page binds. The rebind reads the kept page (`ChartDoc::shelf_kept_page`), not the page drawn, since a preview asked for over the keep may have landed first. A list whose cursor rested on the column it held moves to the column kept; one whose cursor the reader moved keeps it there (`ColumnList::rehold`). A preview's page landing on its own rebinds nothing, and a document replaced clears a keep its page settled.
- **A row's preview loads on the worker; keeping or stepping a row does not.** `Enter` on a typed row, a click on a row's value, and `h` `l` on a row write through `ChartDoc::set_axis_row`, which still loads the page on the window's thread.
- **A column kept while its page loads is kept when it lands.** A load carrying a keep is an edit made, not a preview, so backing out of a preview (which the window does on every frame the hero's pane is not focused) leaves it. The window reads as unsaved from the keep. Save, `u`, the close question's keep, and anything that edits the kept page (another column, a scale switch, a settings row) wait for that page first. A request for the column already loading returns at once.
- `tests/shelf_page_worker.rs` holds it on a 14,132-row point map: frames go by while the colour's page loads, the longest of them is under the whole change, a keep or a Save while it loads keeps and writes the column, and a list opened while a kept page loads reads the column once it lands, after a Save and under a preview too.

## The mark cell's list

Clicking the shelf's mark cell, pressing `m` while the shelf holds the keys, or stepping left from `x` with `h` opens the list of Mosaic marks in the Outline (or as a floating card under the active cell when the navigator rail is shut or too short to host the picker).

While any shelf cell's list (columns, marks, or settings) is open in the navigator rail's `List` width, `OutlinePane` caps the spine in its own `auto_shrink([false, true])` scroll area and gives the active picker its own scroll area below it (targeting 62% of the rail body and at least `SHELF_LIST_MIN_HEIGHT` = 240 px, so a short one-step spine stays at its natural height while a multi-step spine never pushes the picker off screen). When the rail body below open places cannot fit both the spine and `SHELF_LIST_FALLBACK_FLOOR` (160 px) for the picker, the Outline skips drawing the list and `MeridianApp::shelf_card` anchors the floating card beneath the active shelf cell instead. Opening the picker from a shelf pill requests a repaint, and a floating card opened from another region suppresses same-frame outside-click dismissal so the opening click does not immediately close it.

- **Every Mosaic mark is listed.** Marks the shelf's current columns, types and projection can draw lead the list, with the plot's current mark tagged `now`. Marks that cannot draw on the plot as it stands (because of a map projection, binned or aggregated axes, missing channels, incompatible column types, an explicit continuous scale on a band axis, or because Brightfield does not draw that Mosaic mark yet) follow below a subtle divider in muted ink with a plain reason.
- **Preview, keep, undo and save.** Moving the cursor onto an available mark previews it through `ChartDoc::preview_shelf_mark` without marking the window unsaved; moving onto a greyed-out mark drops any standing preview and prints its reason in the foot, and `Enter` or a click on a greyed-out mark does nothing. Keeping an available mark applies `ChartEdit::ChangeMarkType` across every non-backdrop layer carrying the plot's primary mark kind (`shelf_edit::put_mark`), records the change for `u` undo, and rewrites the `mark:` line in place on Save (`brightfield_protocol::chart_text::write_chart_edit`) while preserving surrounding comments.

## Rename chart

Rename chart (`rename-chart`, ⇧F2, File menu) renames a draft, or a saved chart or dashboard file other than the opened table's own. It needs `Condition::ChartToRename`: *Rename chart needs a new or saved chart on the canvas.*

The plain Protocol rename path renames only the Protocol's folder, which is why this verb exists. A rename does four things:

- It moves the file.
- It moves the file's version history (its local snapshots in the history store and its matching entries in the Protocol's version log) to the new path, adopting any unadopted snapshots from an earlier Protocol folder move first.
- It rewrites each `chart: <old>` entry in `dashboards/`, including one with a trailing comment.
- It updates the held node and refreshes the Versions panel against the new path.

A dashboard it cannot rewrite is named in a warning, and a version history move that fails warns in a toast while the window still follows the moved file. That covers a flow entry like `{chart: a}`, an unreadable file, a failed write, or a blocked history directory. A rename that changes only letter case goes ahead on a case-insensitive disk, moves the history to the new-case path, and never overwrites a separate file that differs only in case.

egui's key match would let a Shift through, so F2's handler refuses a shifted press, which leaves ⇧F2 to Rename chart. Check this on a real keyboard as well.

## Standalone chart files (no Protocol behind them)

A bare Mosaic `.yaml` spec opened directly (such as `examples/scatter.yaml` or `examples/dashboard.yaml` via the command line or `open_protocol_path`) holds no Protocol, no spine rows, and no table node (`CanvasHolds::Chart`). Hugh ruled on 2026-12-01 that live standalone charts still get their rows on the canvas on demand through Split (`⌘\`) because peeking at the data behind a chart is a much better first-hour experience than refusing it, and because `LiveDashboard` already holds the spec's tables live in DuckDB without synthesising a Protocol on open.

- **On open:** A standalone chart opens as one chart pane (`split_open = false`, `canvas_panes().panes` empty), keeping authored specs and baselines unchanged. Protocol windows (including multi-step Protocols that open on the graph) still start with `split_open = true`.
- **On Split (`⌘\`, menus, command palette, or the grid pane's toggle):** When the standalone chart holds a live query session (`charts.doc.is_live()`), Split opens two panes with the same draggable divider (`canvas_pane_rects` / `drag_canvas_split`): the chart pane unchanged on the left (`draw_canvas_chart_pane`, preserving multi-plot specs with no shelf band), and the live `Data` grid on the right (`draw_canvas_standalone_split` at compact density, with brush cross-filtering, column resize, off-screen column readout, and the `where` / `order by` foot row).
- **Closing the split:** Pressing Split again from either pane closes the grid back to the chart alone, moves `Workspace` focus off `DATA` back to `CHART`, and cancels any open foot-row prompt, since a standalone chart has no table node or Chart switcher to return from a lone grid.
- **Boundaries kept:** Non-live (one-shot / still) standalone charts continue to refuse Split with `SPLIT_NEEDS`. No Protocol or spine nodes are synthesised on open, multi-table specs tabulate `LiveDashboard::rows_mark`, and Protocol-only commands (`Grid` `⌘⌥G`, `Save`, `Run`, `arc` operations) stay unavailable.

## Not done here

- Adding a saved chart to a dashboard is its own command.
- Holding several nodes live at once.
- arc's side of the folders.
- Moving an existing `panels/` folder.
- A layer from another table on one chart.
- The Panel.
