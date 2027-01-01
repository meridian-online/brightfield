# The chrome

The chrome is everything in the window that tells the analyst about the content or carries commands on it, as opposed to being the content: the menu bar, the title band, the ribbon, the spine of the Protocol's steps, the pane headers, the inspector, the console and the status band. The grid, the charts, dashboards and Panels are content and are not covered here.

This doc says what the chrome is for, the regions it is made of as they stand, and the rulings behind them with their reasons. Read it before adding, moving or removing a region, changing what a band or rail is for, adding a command's key, or changing which part of the chrome says what. Each region's detail is in a doc of its own, named where the region is described below.

## What it is for

Hugh's view when the chrome was designed was that Brightfield's modules were the right mix but were not laid out so that an analyst could reach them. The window was a workbench around a pipeline: a title band and a locator band holding a breadcrumb, a spine in the left rail, one view on the canvas, a right rail of three tabs, a bottom band mixing run output, rows, the spec's text and history, and a status band. The menu bar held only Preferences and Quit, there was no toolbar, the commands lived in a palette and a help sheet, and some keys the help listed had no handler.

The chrome's job is context. When the analyst looks away from the content for a moment, the frame hands back three things:

- what was running, or when the Protocol last ran
- where they were up to
- what they can do next

Two further aims shape it:

- **The keyboard is learnable from the screen.** Hugh's reason: the best grid explorer he has used took a long time to learn, because its keys are not shown. Brightfield shows a command's key in each place an analyst goes to look for one: its menu item, its palette row, a hover on its control, the Keys sheet that `?` opens and the ribbon's row. A control on the resting screen draws its name alone, and the status band says where the keys are listed.
- **The window responds to what the analyst does.** The measure Hugh set is how far the window recognises and responds to the analyst's choices and actions. The status band naming a command's key after a mouse use is the plainest case.

## Goals

1. **Context at a glance.** The frame always shows which node of the Protocol is in focus and what is being done to it, what is running or when the Protocol last ran, and what can be done next.
2. **Commands are discoverable.** Every command lives in a visible taxonomy. A command the selection cannot take shows greyed, with a sentence naming what it needs.
3. **The keys are learnable from the screen.** A command's key is shown in its menu item, its palette row, the hover on its control, the Keys sheet (`?`) and the ribbon's row, and beside the window's one filled button. A control at rest draws its name alone, and the status band says `Press ? for keys`. Holding ⌥ puts a key tip on every ribbon tab and command, and a command used with the mouse has its key named in the status band.
4. **Focus is the resting state, and composition comes on request.** One activity fills the canvas. A second pane, and several open places, are there when asked for.
5. **Consistency.** Each part of the chrome is in the same place in every activity, so what is learned once keeps working.
6. **Both kinds of analyst are met.** One arriving from spreadsheets and business-intelligence tools finds a ribbon, which drops from a stage's name and can be left open. One arriving from a code editor leaves it collapsed to a one-row header and works from keys and the palette.
7. **The content is brighter than the frame.** The window is two tones: the frame, and the sheets the content stands on. The step between the two separates the regions, so no line is drawn between them.
8. **The next move is plain.** At most one button on a screen is filled, and it is the next move.

## What would make it a failure

These hold even when everything works, and a change that breaks one is wrong whatever else it gains.

- **A header that grows.** Open, it is two rows: the title band and the command row. Collapsed, it is one.
- **Keys that look live and do nothing.** Every key the chrome shows must act. A keycap or key tip is drawn only for a binding that fires where the keys are now.
- **Chrome that comes and goes unpredictably.** Anything hidden comes back by one reliable key or click, in the same place each time.
- **Rows of tabs that look alike.** The ribbon's tabs, the activity switcher and the open places must not be mistaken for one another. They are three different components: line tabs in the title band, a segmented control in the pane header, and vertical tabs above the spine.
- **A greyed command that does not say why.** Greyed means a missing input and never a missing feature.
- **A frame louder than the content.** A key drawn on every control at rest, a line between two regions or a second filled button each put the chrome ahead of the data it frames.

## What holds it together

- **Four kinds of region:** bands, rails, one canvas and overlays. A band has a fixed height and full width and is never resized. A rail has a default and a minimum extent, resizes, and collapses. The canvas takes what remains. An overlay floats over the canvas. `brightfield_workbench::arrangement` declares each region once, and the draw path and the arithmetic that sizes the window both read that declaration.
- **Two tones, and no line between regions.** The bands and the ground between regions are the frame tone, and content stands on that ground as sheets a gap apart ("The frame and its sheets", below).
- **One command list.** The menu bar, the ribbon, the palette and the keymap all read the key registry (`crates/brightfield-keys`), so the four cannot disagree. A command declares what it needs, and each place greys it with the same sentence. The README's "Commands, menus and keys" says how.
- **Every key is a registry default.** No key is bound outside the registry, so a keymap file can change any of them. The keymap file itself is separate work.
- **The look comes from `meridian-online/design`:** its softened chrome tokens, the frame and sheet tones, its icon set, line tabs, keycaps, the loading cue, bounded motion transitions (instant under reduced motion, zero idle repaints once settled), and `0.5 px` warm surface rings with diffused elevation shadows on overlays only (while grid rows, table cells, and full-width bands stay square). Brightfield draws no stand-in for a component the design system does not have yet, since a stand-in tends to stay. The shell builds no floating layer of its own, and Brightfield's own chrome drawing stays in `crates/brightfield-workbench/src/chrome.rs`.
- **The title band's progress readout, the Downloaded assets sheet's waits, the sheet shown while sources are added and the remote storage browser's listing are drawn with the design system's loading cue** (`meridian_egui::loading`), in place of a stock spinner. Other waits do not draw it yet: a preview being read, charts loading and a join's diagnostic rows say so in words alone. Each cue is named for what is waited for, and it is drawn still while the system's reduced-motion setting is on (`appearance::reduce_motion`). `clippy.toml` refuses egui's own spinner, which does not read that setting.
- **Under reduced motion egui's own animation time is zero** (`apply_animation_time`), so a scroll bar appears at once instead of growing in.
- **The window is never smaller than 960 by 640 points** (`brightfield_workbench::MIN_WINDOW_SIZE`). The window takes no smaller drag, and a saved size, or one a document asks for, is raised to it before the window is made (`at_least_min_window_size`). At that size the title band still draws the mark, the name, every stage tab, Share and Run with none on another, the regions tile the window, the grid shows four columns and the status band's run status and keys hint stand apart; `tests/minimum_size.rs` draws a dropped file and a saved Protocol there.
- **The Protocol is the document,** and its graph is the spine for every view: sources lead to views, then grids and charts, then dashboards, then Panels.
- **macOS is the validated platform.** Linux and Windows have no global menu bar, so the same menus open in the window there, from the mark in the title band.

## The regions as they stand

```
  ● ● ●  ≡  brewtrend   Connect · Shape · Model · Publish │ Grid · ranking                            Share   ▶ Run     title band
 ┌ open places ───────┐ ┌ ranking  19,028 rows         New chart  [Grid] Chart ┐ ┌ Columns · Details ─────┐
 │ ranking · Grid     │ │                                                          │ │ installs_30d   0..41k  │
 │ measures · Chart   │ │            one activity, full attention                  │ │ rating         1..5    │
 ├ spine ─────────────┤ │                                                          │ │                        │
 │ ● fetch ×6         │ │                                                          │ │                        │
 │ ● load             │ │                                                          │ │                        │
 │ ▪ ranking 19,028   │ │                                                          │ │                        │
 └────────────────────┘ └──────────────────────────────────────────────────────────┘ └────────────────────────┘
  19,028 rows   ranking · Grid · column installs_30d    Split · next time, press ⌘\      Ran 23 Oct, 1.9 s   Press ? for keys     status band
```

The drawing is the window at rest: the ribbon collapsed to its tabs and the console put away. The ribbon's command row, when it is open, is a band under the title band, and the console, when it is open, is a sheet the window's width between the rails and the status band.

The shipped arrangement declares seven regions: the title band, the ribbon band, the status band, the console (the ledger rail), the navigator rail, the inspector rail and the canvas. The front door draws the title band alone of the bands: no ribbon and no status band.

### The frame and its sheets

- **The frame is one tone and the content another.** The title band, the status band and the ground between regions are the frame tone (`surfaces.frame`), the darker of the two in light and in dark. Content stands on it as sheets of the raised tone (`surfaces.raised`) with softened panel corners (`radius::PANEL`, 10 points), 6 points apart (`chrome::region_gap`), while grid rows, table cells and full-width bands stay square. The window's clear colour, and a headless capture's, is the frame tone.
- **No line is drawn between two regions at rest, and a sheet has no outline.** The step in tone does the separating. The one exception is the ribbon's command row when the ribbon is left open: it fills its band with the raised tone and draws a rule along the band's foot, so the row reads as part of its tabs. Rules stay inside a sheet: the divider under a pane header or a rail's strip, and a row's hairline. A rail's resize edge still shows a line under the pointer and while it is dragged, which is feedback on an action and no division at rest.
- **A gap is inside a region's own rectangle.** Each rail and the canvas fill their rectangle with the frame tone and inset their sheet by half the gap (3 points) on a side shared with a neighbour, and by the whole gap on a side that is the window's own edge (`chrome::sheet_margin`). So two neighbouring sheets stand 6 points apart, a sheet stands 6 points in from the window's edge, and the declared regions still tile the window (`the_declared_regions_account_for_the_whole_window` in `tests/region_gate.rs`). The two sheets of the canvas's split stand the whole gap apart.
- **A rail's extents count its gaps,** so its sheet keeps the width its rows were laid out for. A side rail is 9 points wider than its sheet and the console 6 points taller than its own (`chrome::side_rail_gaps`, `chrome::bottom_rail_gaps`).
- **The bands read `BAND_HEIGHT`,** 36 points each (`spacing::BAND_HEIGHT`), fitting 28-point (`control::CHROME_MD`) chrome controls cleanly, and the title band's and the status band's rows of chrome are drawn straight on the frame.
- **The thin spine and a collapsed side rail's stub stand straight on the frame.** Neither holds content, so neither is a sheet. The spine's list and graph widths, the open places, the right rail's tabs and the console stand on a sheet.
- **A control on the frame takes the frame's own fills,** since a change of ink alone is faint on the darker tone. The mark and the document's name take the hover fill and, while pressed, the pressed fill (`surfaces.frame_hover`, `surfaces.frame_active`). Share and Run are the design system's buttons drawn for the frame (`Button::on_frame`). The status band's run status and the two marks the thin spine paints itself, a quarantine diamond and a pending cell, take the hover fill alone. An ordinary step mark on the thin spine keeps the design system's hover fill for a row on a sheet, which is faint on the frame.
- **The front door stands on the frame, with its charts on sheets.** It draws no rail: with nothing open there is nothing for one to list, and ⌘B and ⇧⌘B are refused there with their sentence. Its way in (the buttons and the Protocols) is on the frame's own ground at the left, and the large chart and each tile are a sheet at the right, with the frame's gap between them. `the_doors_charts_are_one_large_view_over_one_row_of_tiles` and `the_doors_ways_in_are_on_screen_at_every_size` hold that arrangement at the window's smallest size, its default and 1440 by 909.
- `tests/two_tones.rs` reads part of this off the pixels of one captured window, a dropped data file at rest with the ribbon collapsed and the console put away, in light and in dark: the first row of pixels of the title band and of the status band in the frame tone, the gaps round the canvas's and the right rail's sheets in the frame tone with the frame showing at their corners, and no pixel in a separator's ink along an edge two regions share. It does not read the hover and pressed fills, the front door, the split, the console's sheet or the open ribbon.

### The menu bar

Eight menus built from the command list: Brightfield, File, Edit, View, Protocol, Data, Window and Help. They are native on macOS, and open from the title band's mark on a host with no menu bar. The README's "Commands, menus and keys" has the rules.

### The title band

One band that is also the window's top edge on macOS, where the system's title bar is hidden and the band moves the window when dragged and zooms it on a double click. It is quiet: its controls are drawn straight on the frame, with no key at rest. From left to right it holds:

1. **The window's controls,** on macOS.
2. **The mark,** which leads home to the front door, or opens the menus where there is no menu bar.
3. **The document's name,** in the titles' weight at 14 points. Over a Protocol kept in a folder it is a quiet button: a press on it, or F2, opens the Name and Location fields in the band, left of Share, on a ground of the raised tone. Enter in a field enters it, and Esc or a press elsewhere closes both unchanged. Another document arriving closes them too. Its hover says `Rename or move` with the key, and names the file a chart was composed from.
4. **The ribbon's stage tabs, then the contextual tab** (`docs/ribbon.md`).
5. **Share** (`docs/share.md`), **then Run,** at the band's right end. Each is quiet on the frame and draws no key at rest; its hover names the command and its key. Run is drawn on every Protocol window so that it is always in the same place, and greyed with its sentence where it cannot act. Each is drawn solid, with its key beside it (⌘↩ for Run), only while it is the window's filled button ("Which button is filled", below). A filled Run also says how many steps it is there to run: `Run 1 step`, counting the saved steps that have not run or have changed since they ran.

**Progress stands where Run stands.** While the Protocol's run, or a download that run waits on, is under way, a progress readout is drawn in Run's place and Run is not drawn until it ends. For a run the readout is the loading cue, the step's name when arc's live stream gives one (it gives none today), and how many steps are done of how many, as `3 of 7`. For a download it is the cue, the pack's label, how much has arrived and a Cancel (`docs/downloaded-assets.md`). A click on a run's readout opens the Run log, and on a download's the Downloaded assets sheet. A refused Run key's sentence, "The Protocol is running. Wait for the run to finish.", is shown under the readout. A download that holds no run back, one started from the Downloaded assets sheet with no run waiting on it, leaves Run drawn, and its readout stands left of Run. A Protocol's run has no Cancel: arc offers none, so Cancel is a download's alone. When the run ends Run returns, and the status band's run status says how it went. At rest the band says nothing of the last run.

On a narrow window the name, Share and Run keep their room (`on_a_narrow_window_the_name_share_and_run_stay_and_the_tabs_are_cut`). The contextual tab gives up its node's name first, which the pane header says too, and only then are the last tabs cut (`the_contextual_tab_gives_up_its_nodes_name_before_a_tab_is_cut`). The progress readout is drawn whole only where the tabs are whole beside it. Short of that it gives way in steps, to the cue with the count or share, then to the cue alone, and it is not drawn where even the cue has no room, so it never covers the name or Share. While the Name and Location fields are open the Name field keeps its room and the Location field gives way first.

### Which button is filled

At most one button on a screen is filled, and it is the next move. `window/filled.rs` holds the rule as a pure function over what the window holds (`filled` over `Screen`), the first of these lines that applies:

1. The front door fills Open a file.
2. A filter not yet kept fills the button that keeps it as a step.
3. A step or change the analyst has made and not saved fills Save. The step made by opening a file does not count, so a file just opened fills nothing.
4. A saved step that has not run, or has changed since it ran, fills Run.
5. A run that has finished, while the canvas is headed by what it changed ("What a finished run changed", below), fills Share.
6. Otherwise no button is filled.

A line whose button the window cannot offer now does not apply, and the next line is read. Over the model pane the step states read are those of the spine the pane draws. Every step of the Protocol is read, checks and steps folded away in the graph included, so folding never changes which button is filled or the number on Run.

Open a file, Run, Share and `Keep as a step` (in the Column Explorer filter bar) are drawn filled by this rule. Save is not yet drawn as a filled button in the title band, and the rule is built with every line so that Run and Share never fill while an earlier line applies: a brush not yet kept, or unsaved work, leaves both quiet. A file just opened fills no button. A report's *Run Protocol* button (`docs/bound-reports.md`) gives up its fill and resting key whenever the screen already has a filled move or while it cannot run, so the screen shows at most one filled button and respects the order above.

### The ribbon's command row

A band of its own under the title band, for the selected tab, the only band that can be put away whole. `docs/ribbon.md` says what each tab lists, how a greyed command says why, the key tips while ⌥ is held, and collapse.

### The navigator rail: open places over the spine

- **The spine stays on screen.** It has three widths, which ⇧⌘B (`cycle-spine-width`) cycles:
  - **Thin:** a column of state marks, one per step, with the focused step marked. It is the rail's collapsed extent, so a hidden spine still shows every step's state regardless of stage or plumbing-drawer fold state. A click on a mark focuses its step and routes tabular steps directly to their table's Grid when the Protocol offers views. Each uncommitted exploratory move (an unrecorded grid-footer filter or sort, a kept summary or SQL step, or an uncommitted chart tweak) renders as a dashed pending draft mark beneath its parent table (with matching unsaved draft rows in List width and a compact pending strip in Graph width) until Save (`⌘S`) records it as a solid step, clearing removes it, or `Step back` (`⌥⌘Z`) peels off the latest move without touching the saved Protocol. A fresh (`ok`) failed-rows quarantine step (`<table>__failed` with rows) renders as a warning-ink outlined diamond mark with a centre dot (distinct in shape from a failed step's solid filled diamond); if that step becomes stale, failed, running, or unrun, its real state mark stays visible instead. Raw single-file drops (`Boot::data_file`, `Boot::of_one_source` with no saved chart and no recorded steps) and multi-panel Protocol tile galleries start in Thin width.
  - **List:** on a Protocol of at most eight steps that are not plumbing, a plain list of tables joined by a line, with no headings; past that, uniform left stage headers (`Acquire`, `Shape`, `Join`, `Model`, `Publish`, plus any custom stages) over merged 1:1 `(Step, Asset)` rows, optional group headers, and collapsible outcome-first plumbing drawers, with no redundant `grid` sub-row beneath a table and no bespoke model-first join curves or unjoined heading (`docs/protocol-grouping-and-filtering.md`). Its sheet is 248 pt wide by default and 160 pt at its narrowest (the rail, with the 9 pt of gaps round its sheet, 257 pt and 169 pt). Authored and saved Protocols (saved charts, agent-authored dashboards and charts, single-panel Protocols, and multi-step Protocols) open in List width. Each row carries the five-glyph state mark (not run, running, ok, failed, stale), what it produced (a row count for a table, a table count for a multi-output step), and trailing amber badges for warnings or quarantine rows; step duration and timing appear in row hover, the Step section, and the Run log. On a list with stage headings, the header carries `Compact` and `Expand all` controls alongside the `graph` chip, plus a compact `Filter` toggle chip when the canvas holds a Protocol's Grid, Chart, or Step view (absent in the Model view and in a Grid opened from the Model view). A plain list's header carries `Graph` and a `List options` menu holding `Filter steps`, `Compact`, `Expand all` and `New chart`, each where it can act. Folding shares one `FoldState` across Spine, Graph, and Model view (`SpineOverride`). Clicking a step row picks that step (`Pick::Step`), unfolds the Inspector's Step section, and opens `StepPane` on the canvas (`CanvasHolds::Step`): SQL steps open in the vertical split editor with live DuckDB preview (or read-only with no preview when the Protocol is untrusted), `op:` steps show their parameter values, `check:` steps show pass/fail status, and `measure:` steps show deltas. Over a Protocol of several files it opens over the waiting model pane (`docs/open-places.md`). Clicking a table row opens its Grid directly when the Protocol offers views (and selects it on the graph otherwise). A click on a row of the Steps sheet puts the sheet's cursor on that row and picks the step.
  - **Graph:** the asset graph drawn in the rail, at a wider default, with a compact pending draft strip beneath the DAG while an unrecorded grid-footer filter or sort is active. Clicking a table opens its Grid directly when the Protocol offers views.
- **Picking a node or step in the spine makes it the focus,** and the activity switcher then acts on it; when the Protocol offers table views (including panel-tile Protocols such as the bundled gallery starts), clicking a table node (in Thin, List, or Graph width) or double-clicking a table node on the full-canvas workflow graph opens its standalone Grid directly, clicking a step row in List width opens `StepPane`, pressing `s` (`pick-step`) in the `Protocol` context picks the selected asset's producing step (or earliest reading step for an external input) to highlight its part nodes and edges on the Graph and unfold the Step section, and clicking the SPINE `graph` chip toggles between the workflow graph and the view it left (including an open panel, panel gallery, or `StepPane`). On a panel-tile Protocol, leaving an open panel for a standalone Grid preserves any unsaved edits quietly without blocking, puts the right rail on its Columns tab, which describes that grid's table as it does any grid's (`docs/column-explorer.md`; clicking a grid column header selects that column, untiled columns included, for the Details tab's Column section), and `View -> Chart` (`⌥⌘C`) or `Esc` releases the held table and returns to the panel.
- **New chart has a chip in the spine.** While New chart can act on the table or view in focus, a `+ new chart` chip on its own row under the SPINE caption starts a chart over it; a short Protocol's plain list has it in the menu at the end of its head row instead (`docs/charts-and-dashboards.md`).
- **The open places sit above the spine** as vertical tabs (`docs/open-places.md`).
- **Quick open, ⌘P,** lists every table and view of the Protocol by its DuckDB name, with the step that makes it. Choosing one puts it in focus in the activity the canvas already shows: a grid stays a grid, and a chart stays a chart when a chart the window can draw reads the table, or becomes the table's grid otherwise. Over a panel-tile Protocol's gallery or open panel, choosing a table opens that table's standalone grid directly (and `View -> Chart` or `Esc` returns to the panel). Over the graph or the model pane it moves the selection alone.
- ⌘B moves the keys to the spine and back.
- **The rail holds the places and the spine, and no picker.** A chart shelf cell's list of columns, marks or settings is a card hung from the cell (`docs/charts-and-dashboards.md`), never a section of this rail, so a long spine cannot crowd it and opening one does not move the focus here.

### The canvas and its pane header

- **One pane by default.**
- **The pane header leads with the screen title** (`18` pt SemiBold, no step breadcrumb), followed by the quiet row count and off-screen column count (`14,132 rows, 9 of 22 columns`). Linked back-crumbs remain only where a view can return to a parent surface (Model or Panel gallery).
- **A dashboard's header leads with its author's claim instead,** at `24` pt with the line under it, and grows to hold them; the switcher and `New chart` keep the first row (`docs/charts-and-dashboards.md`, "The dashboard's screen").
- **The activity switcher sits at the header's right end:** Grid, Chart and Model (`relate`). It is a segmented control whose options draw their names alone. A hover on an option names it and its key (⌥⌘G, ⌥⌘C, ⌥⌘M), and an activity the node cannot take is greyed with the sentence its command declares.
  - **Grid and Chart are the activities of a table or view.** Grid shows its rows, and Chart shows or starts a chart that reads it (`docs/charts-and-dashboards.md`). On a chart, Grid shows the rows it reads.
  - **The model step's activity is the model view.**
  - **Dashboards and Panels are nodes, not activities.** They sit later in the graph and open from the spine as places of their own.
  - **The switcher belongs to the node.** Switching keeps the node, the selected column and the grid's cursor, so going from a chart to the grid to find a field and back loses neither.
- **A `<N> values not converted` pill**, **`Step back`**, and **`New chart`** sit right-aligned immediately left of the switcher when they apply. `New chart` and `Step back` use quiet `meridian_egui::button` controls (no raw egui widgets) with their keys on hover; in a grid's header `New chart` yields first when the header narrows, so the title, row count, values pill, and switcher stay clear. In the header of a chart that is not split it keeps its place: a long title steps down a size for it, and it is dropped only where even the smaller title would not fit.
- **The header's controls draw no key at rest.** A key is shown in the menus, the palette, the hover on a control, the ribbon's row when it is dropped or open, and the Keys sheet, and beside the window's filled button. The reason is in "The window's two tones and its quiet frame" under the rulings: a key on every control made the frame louder than the content, and an analyst looks for a key in those places.
- **A chart has a few of its rows beneath it.** The chart's sheet takes the canvas's width, and a second sheet the frame's gap beneath it lists the rows it reads, with no header of its own (`docs/charts-and-dashboards.md`). It is not a pane: it takes no focus and has no edge to drag.
- **The split, ⌘\ (`split-canvas`),** is closed until it is asked for. It puts a chart and the rows it reads side by side, each pane with its own header and switcher. A press in a pane gives it focus, the activity keys act on the pane with focus, and ⌘\ again closes the pane without focus. Where it would change nothing, Split is greyed and says what it needs.
- The panel tiles draw no pane header. The Workflow Graph draws no standard pane header, and instead mounts a bounded quick-chip filter header inside the top band of the Graph canvas (`Find step or table...`, stage chips, contextual kind chips, `Warnings` toggle, and one-click `Upstream` / `Downstream` / `Both` / `Show full Protocol` / `Clear` lineage strip) whenever the Graph itself is visible (hidden while the Steps sheet or an empty-Protocol placeholder is shown). `/` focuses search when the header is visible, `Escape` unwinds search focus then active filters then the Steps sheet then the choice the graph is drawn round before yielding to outer window handlers, and ultra-narrow viewports suppress clipped inputs or chips rather than registering off-screen hit rects (`docs/protocol-grouping-and-filtering.md`).

### What a finished run changed

When a run this window took finishes well, a sheet stands at the top of the canvas, a region's gap above whatever the canvas holds (`run_changes.rs`). It is what the screen is about at that moment, so it leads, and the rows stand under it.

- **Its title is the largest change in a row count,** the first of equals: `1,205 more rows in earthquakes_2024`, or `42 fewer rows in lost`. With none it says `1 new table` or `No row counts changed`.
- **Beside the title it names the run it is compared with, and how the checks fared:** `since the run on 1 December. All 3 checks passed.` A run earlier today is named by its time. The line goes under the title where the two do not fit side by side.
- **The largest change is the first row,** then smaller ones, new tables, and tables whose count stood still.
- **Each table the run made or found current has a row:** its name, a bar, its count before and after, and the difference. A gain is the dark end of the bar and a loss is an outline. A table whose count has not moved reads quietly, as `same count`. One the run before listed without a count, as where a condition left its step out, reads `no earlier count` and not `new table`. Under 480 points of width the bars are left out.
- **The run before is the newest earlier run that finished well,** by its record. A preview Brightfield started itself is not one, and neither is a failed run, whose tables may be half made. Where the record of the run before cannot be read the sheet says so and compares nothing (`a_run_is_compared_with_the_one_before_it`). With no such run the title is `First run` (`First run to finish` after failures alone), and the rows give the counts with no bar and no difference.
- **It does not say which rows are new.** A run's record holds how many rows a table had and not which, so Brightfield cannot tell the new ones apart: the sheet says `more rows` and `same count`, never `new rows` or `no change`, and the grid under it shows the whole table.
- **It takes at most two fifths of the canvas,** and a longer list of tables scrolls inside it. On a short canvas it gives up more, down to its heading and one row, so that what the canvas holds keeps 200 points. Where even that does not fit it is not drawn, and Share is not filled.
- **It stays until it is closed** by its `Close`, the Protocol runs again, Brightfield makes its tables again itself, or another document opens. Making or changing a join, saving the model, adding sources and reloading a Protocol's data all do that through a preview run, and the sheet stands only while no preview of the Protocol has started since its run landed (`making_a_join_after_a_run_puts_the_sheet_away`, `saving_the_model_puts_the_sheet_away`). Reloading a data file with no preview puts it away too (`reloading_the_data_puts_the_sheet_away`). Moving to another table or view keeps it, and so does going by the model pane (`moving_to_another_table_keeps_the_sheet`).
- **The rows under it are the run's.** The open table is read again when the run lands, over one file or several, and so is a table the window moved to (`the_grid_under_the_sheet_holds_the_rows_the_run_made`, `a_models_grid_under_the_sheet_holds_the_rows_the_run_made`, `a_moved_nodes_chart_and_filter_go_over_the_rows_a_run_made`). Its columns' figures are measured again with it, and a saved chart shown over it and a filter from the Columns tab go over the new rows (`a_saved_chart_shown_stays_over_the_rows_the_run_made`, `the_column_explorers_filter_goes_over_the_rows_the_run_made`). A filter on a column the run changed or removed is cleared with a banner, and a chart that cannot be drawn again, that reads another table now, or whose file has gone gives way to the table's own page (`a_chart_that_now_reads_another_table_gives_way_to_the_tables_own_page`, `a_filter_on_a_column_the_run_dropped_is_let_go`, `a_chart_that_cannot_be_drawn_again_gives_way_to_the_tables_own_page`, `a_chart_whose_file_has_gone_gives_way_to_the_tables_own_page`). What a new reading would let go keeps the earlier rows instead, and a banner says what it is and how to see the new ones: unsaved edits, something being made or typed, rows selected on a chart, for the grid or for another plot, a value set on one of the page's controls, though not a menu still at its file's default and until the banner has said so and the Protocol runs again, and the marked rows shown alone (`a_slider_the_reader_moved_keeps_the_earlier_rows`, `a_menu_at_its_default_goes_over_the_rows_the_run_made`, `rows_selected_for_another_plot_keep_the_earlier_rows`, `unsaved_edits_keep_the_earlier_rows_and_a_banner_says_so`, `rows_selected_on_a_chart_keep_the_earlier_rows_and_a_banner_says_so`, `marked_rows_and_a_condition_being_typed_keep_the_earlier_rows`). A run that fails raises no such banner, since it has no new rows to tell of (`a_failed_run_says_nothing_of_new_rows_over_unsaved_work`). Going to another table, or to a saved chart, and back reads the run's rows, since what kept the earlier ones has gone with the page; while a run is under way the way back leaves the database to it (`coming_back_to_a_kept_table_during_a_run_waits_for_it`), and otherwise it reads the rows again where a run or preview landed since they were read, a failed one included (`coming_back_to_a_table_after_a_failed_run_shows_what_it_made`, `coming_back_to_a_table_kept_over_its_earlier_rows_shows_the_runs`, `a_kept_table_of_several_shows_the_runs_rows_on_the_way_back`, `a_kept_table_opened_again_from_a_chart_shows_the_runs_rows`). An open panel keeps its rows until the way back to the gallery, and a banner says so (`a_run_under_an_open_panel_says_its_rows_are_from_before_it`). One rule decides this on every route, `kept_over_old_rows` in `window/node_move.rs`.
- **A failed run draws no sheet.** The banner, the run status and Problems tell of it as before.
- **The log is put away.** Where the console stood open on the Run log only because the Protocol opened with it, a run that finishes well closes it, and the run status opens it again. A console the reader opened, or one on another tab, stays (`a_finished_run_puts_away_a_log_nobody_asked_for`).
- **The model pane does not draw it,** since that screen's layout is being designed separately.

### The right rail

The right rail has two tabs, `Columns (N)` and `Details`, on a sheet 348 pt wide by default and 220 pt at its narrowest (the rail, with the 9 pt of gaps round its sheet, 357 pt and 229 pt). When Grid alone is on the canvas over a table with an auto-generated map or chart, the map/chart preview sits in its own rounded raised sheet above the `Columns (N) · Details` sheet, separated by the 6 pt frame gap (`chrome::region_gap`). `Columns (N)` is the column explorer, one row and an optional card for each column of the table the grid shows (`docs/column-explorer.md`); `Details` is the stacked sections that describe the selection (`docs/inspector.md`). The rail is on Columns over a grid, alone, in the split or beneath a chart, and on Details over anything else and while an operation asks. Raw single-file drops open onto a calm two-surface layout: the compact Data Grid beside the open right rail, with the ribbon collapsed, the spine thin, and the console put away (while keeping the generated auto-chart live for Chart `⌥⌘C` and Split `⌘\`). Authored and saved Protocols open onto their authored dashboard or panel with the ribbon collapsed and the console put away, and the spine in List width. Their right rail opens on Columns over a grid and beside a chart drawn over its rows, and starts collapsed over anything else, such as a dashboard of several charts. ⌘⌥B hides the right rail and brings it back.

### The console

The bottom rail, with five tabs: Run log, Problems, Versions, Editor and Tests. Open, it is a sheet the window's width, 180 pt tall by default and 120 pt at its shortest, with its tabs on a strip at its head and `Close` at the strip's trailing end, whose hover names the console's key. Versions lists the chart's versions or the Protocol's own, by a switch at its head (`docs/protocol-versions.md`). Tests runs `arc test` for the open trusted Protocol (`run-protocol-tests` or **Run tests**), lists each test in `tests.yaml` as passed, failed or not run with the risk it guards and what happened on failure, and opens `tests.yaml` directly in the Editor tab (**Edit tests.yaml**) so the tests stay a plain YAML file edited there. Opening `tests.yaml` preserves any unsaved edits to another file in Versions first (refusing to switch if Versions cannot record them), shows a **Back to chart** or **Back to step SQL** button that saves edited `tests.yaml` text before returning, keeps a dirty `tests.yaml` buffer open across moves within the same Protocol, and drops a clean `tests.yaml` when another Protocol opens. Before running `arc test`, **Run tests** saves dirty step forms, dirty step SQL buffers and any unsaved `tests.yaml` edits, and stops if kept steps have not been saved yet; editing a test's definition in `tests.yaml` invalidates only that test's cached result back to Not run, and changing `arcform.yaml`, a step file, a source data file or a test fixture resets all cached test results to Not run. The README's "The console" has the detail.

- **Put away, it draws nothing.** Its region goes away whole, no rectangle is recorded for it, and the canvas and the side rails reach the status band (`collapsed_the_console_draws_nothing_and_the_canvas_reaches_the_foot`).
- **It comes back from the status band's run status,** from ⌘J, from Console on the Window menu, and from the keys and palette rows that open it on a tab. The arrangement names the run status as the control that reopens the rail (`Collapse::AwayReopenedBy`, `LEDGER_REOPENER`), and `the_collapsed_ledger_draws_nothing_and_reopens_from_the_foot` finds the control by that name.
- **A dropped data file and an authored or saved Protocol's picture open with the console put away,** as does any Protocol of one step, since a list of one row under the data reads as ceremony.

A chart spec opened on its own stays a chart with no Protocol behind it: it is no place, and Save writes the chart's own file. So the navigator, the Run log and Problems do not speak of a Protocol's missing tables or runs. They name the chart's file, the navigator lists the data sources it reads, and each says that opening a data file or a Protocol is what fills it (`crates/brightfield-shell/src/protocol/bare_chart.rs`). It has no run to tell of, so the status band's entry there reads `Console` and opens the console on the tab it last showed (`the_status_bands_console_entry_reopens_a_bare_charts_console`).

### The status band

The window's foot: a band that is always drawn over an open document.

- **The left end** leads with the count for what the canvas holds (`19,028 rows`, or `12 of 19,028 rows` under a selection), then names the focused node, the activity and the selected column. While the engine works the count says so (`19,028 rows · working`); an engine at rest is not said. A chart with no row count says, when it is sampled, how many rows it drew of those its query returns under the current filter and zoom (`500 of 19,028 rows sampled`, the first sampled plot's on a dashboard), and otherwise its marks (`3 marks`), counting only the plots drawn: a dashboard tile the page skipped is left out.
- **The centre** teaches. After a command is chosen with the pointer, from the ribbon, a menu, the activity switcher, an open place or the inspector, it shows the command's name and "next time, press" with its key for four seconds, the length of the window's toasts. A command run from its key or from the palette teaches nothing, and neither does one that was refused. At rest it is empty: the graph's keys are listed in the Keys sheet.
- **The right end** is the run status, then `Press ? for keys` against the window's edge.
  - **The run status says how the Protocol's last run went:** `Not run yet`, `Ran just now, 1.9 s` inside the run's first minute, `Ran 23 Oct, 1.9 s` after it, or `Failed 23 Oct`, and `Running` while a run is under way, when how far it has got is the title band's to say. A failed run and a stale one carry their state's mark before the words. The duration is the sum of the durations the run's record holds for its steps, and is left out where no record holds one and for a failed run, whose steps' times are not a run's length.
  - **It is a control.** A click opens the console on the Run log, and its hover says `Open the run log` (`a_click_on_the_run_status_opens_the_console_on_the_run_log`). Over a chart spec opened on its own it reads `Console` and opens or closes the console.
  - **It is drawn only where it can act:** not over the model pane or a Protocol with no sources, where the window draws no console, and not while the command its click runs cannot act.
  - **`Press ? for keys` is drawn only where `?` opens the Keys sheet.** It is not drawn while a text field has the keyboard, since `?` types there, or while an overlay is open (`the_keys_hint_is_not_drawn_while_a_field_or_an_overlay_takes_the_keys`).
- **When the left end is wider than its room**, the right end keeps its whole width and the widest left-end line gives way first, cut short with an ellipsis (no shorter than a word), then the next widest. A brush's condition is the usual long line, so it is shortened before the selected count and `Keep as a step` after it are pushed out of the band, and no left-end line runs into the right end. The whole line is the cut line's hover text.

### The palette

Space still opens every command. On an empty query its rows read under the ribbon's stage headings, in the ribbon's order, and a greyed row is drawn greyed with its sentence. `docs/palette-search.md` covers its matching and ranking. The palette is the fallback for whatever a collapsed ribbon hides.

### The Keys sheet

`?` opens a sheet titled `Keys` that lists every built command with its keys and its help line, grouped by where each applies, with a filter. A row names its command by its label, the words a menu and the palette use, and the filter also finds a command by its long name (`the_keys_sheet_is_titled_keys_and_names_commands_by_their_labels`).

## The rulings, and why

### Hugh's, from the design

- **The chrome's job is context:** what ran, where you are, what you can do.
- **The modules stay and are laid out better.** The mix was right, and the reach was not.
- **Focus is the resting state.** Side by side and several open places come on request.
- **The activities are bound to the graph,** not floating free of it, because the Protocol's graph is the spine for every view.
- **Unavailable options are visible and say what they need,** because a command that vanishes cannot be discovered and a greyed one that does not say why is a dead end.
- **The spine stays on screen,** in a compact form and two expanded ones.
- **There is a console and an inspector.**
- **The ribbon is a taxonomy of commands,** in a current look.
- **The keyboard is learnable from visual indicators.**
- **A single-line ribbon across the window,** over two other shapes that were weighed:

  | | Where the commands live | Header | Strength | Weakness |
  |---|---|---|---|---|
  | A single-line ribbon across the window (chosen) | A row of stage tabs over one row of commands, each with its key | two rows open, one collapsed | The whole taxonomy in one place that never moves | Reopens an earlier ruling against a toolbar strip |
  | A command strip in each pane | The focused pane's strip, with the stages as menus beside it | one row per pane | Commands where the eye is | The taxonomy sits behind clicks, and two panes carry two strips |
  | Keys first, the ribbon on demand | A slim bar of suggested next moves, everything else summoned over the canvas | one row | Fewest pixels, fastest for the fluent | The most for a newcomer to discover |

  Hugh's reason: "the consistency would reinforce the learning". Earlier he had turned down a toolbar strip above each pane for the height each would cost. The ribbon is one row for the whole window and not one per pane, and he reopened the question himself.
- **The ribbon's commands are backed by an interaction for each of arcform's operations,** built in stages (`docs/operation-forms.md`).
- **The first stage tab is Connect.** The stages read arcform's operation stages as the reasons an analyst reaches for an operator. Connect was chosen because Brightfield reads data where it lives: Import suggests a copy, Load reads as the far end of an extract-and-load pipeline, and Add competes with the add commands inside the other stages.

### Hugh's, on what the build raised

Three things changed what the analyst sees enough that Hugh was asked, and he accepted each on 2026-11-22.

- **The console holds four tabs, with Editor the fourth.** The design named three. Leaving the chart file's text editor out would have removed the only way to edit a chart file by hand, and making it an activity would have reopened "Grid and Chart are the activities".
- **The bottom band no longer holds the rows, and ⌘J changes job.** Grid is an activity, and the split shows the grid beside its chart, so ⌘J stopped moving the grid and opens and closes the console. The grid therefore has two homes: beside a chart in the split, and alone as the Grid activity. With the split closed, a chart lists a few of its rows beneath it, as part of its own screen ("The canvas" above).
- **The graph's key hints left the band under the canvas,** which the chrome's design did not mention, for the status band, and later left that for the Keys sheet, since a resting screen draws no keys.

### Made on Hugh's behalf in the design

He agreed these looked right, and each can be changed without undoing the rest.

- The ribbon collapses to its tabs.
- The stage tabs sit in the title band.
- Open places are a vertical list above the spine.
- The status band teaches a command's key after a mouse use.
- The menu bar's eight menu names.
- Each command declares its own availability.
- Grid and Chart are the activities, with dashboards and Panels as nodes, and the model view is the model step's activity.
- Key tips show the registry's keys. They are not a second layer of bindings: a tab has a registry key like any command.
- Stale keeps the meaning it had: a step's definition, or one upstream of it, changed since it ran. The chrome adds no detection of age or of changed sources.
- Brightfield holds the mapping of commands to stages, since arcform's operations carry none. Joining sits under Model. If arcform declares stages later, the ribbon reads them.

### Made in the build

- **The locator band went.** With the title band and the command row it would have made the open header three rows. Its contents moved: the Protocol's name and place to the title band, the title and row count to the pane header's leading end, and the source file's name to a hover on the title band's name.
- **The right rail's three tabs became one inspector of stacked sections,** most specific first, because the Details tab describes the selection and a stack of titled sections says more of it at once than three tabs, one of which had to be guessed. The rail has two tabs again since the Columns tab below joined it: the table's columns are a list of their own, not a section of the selection's details.
- **The table's columns moved into the right rail as its Columns tab,** beside the Details tab. The grid's list and charts layouts, the column list beside the rows on a wide pane, the column list under the spine and the inspector's Fields and Encoding sections drew the same columns five ways; the grid draws rows alone and the Columns tab is the one view of a table's columns.
- **The bottom band's tabs became the console's:** Log is Run log, Quality is Problems (it drew only a run header), Rows was retired, and Editor and Versions stayed.
- **Tests joined as the console's fifth tab,** running `arc test` and listing each test's outcome and risk while opening `tests.yaml` in the Editor tab so tests stay a plain YAML file rather than a separate form.
- **Run moved to the title band,** and the ledger strip's Run was removed. Two Run controls would be two places to learn one thing.
- **The ribbon opens on Shape and stays where the analyst puts it.** Moving the canvas changes only the contextual tab's name and commands, because a tab that jumped by itself would be chrome coming and going. The one exception is opening a Protocol of several tables, which opens onto the model: the ribbon selects Model there, since Shape's commands need a grid the model view does not have and would all be greyed. A reload of that Protocol keeps the tab where it was.
- **The bare G and C the first drawings showed for Grid and Chart became ⌥⌘G and ⌥⌘C,** since a bare C is the chart grammar's. No modified digit is bound.
- **A step's timings come from arc's run record,** its `duration_sec` and `start_sec`. The live stream carries no line for a step starting, so nothing could be folded from it. The timeline's span is the latest step end, because the run's own start and finish are whole seconds. A record written before arc measured the start keeps the duration and draws no bar, the spine draws no timeline column at all before a run, and after a run table and file rows never reserve an empty timeline column, so their names read in full.
- **The inspector's "upper quantile" is the upper quartile,** 0.75.
- **The teaching message lasts four seconds,** the toast's length, so the window has one meaning of "a few seconds".
- **Only the ribbon's collapsed state is kept between sessions.** The design asked only for that. The spine's width, the open places and whether the split is open are not saved. The split's divider is saved as before.
- **What the canvas shows before a node is focused did not change:** the graph, when the Protocol has no chart.

### The window's two tones and its quiet frame

The parts were right, but the window read as a workbench: panels of equal weight on one near-white ground, with small headings, lines between them and a key on every control. Hugh's words for what was wanted were "more simple and compelling".

Hugh's, from the design of the look:

- **The frame is darker than the content, and tone replaces the lines between regions.** The data should be brighter than what surrounds it, and the step between two tones separates two regions without a line.
- **At most one button on a screen is filled, and it is the next move,** so the next move is plain. A screen with no obvious next move fills none.
- **Detail arrives when asked for, and keys leave the resting screen.** Hugh: "I often find keys in software through a menu bar or command palette, long hover tooltip and pressing `?` for a help modal." So a key is shown in the menus, the palette, a hover, the Keys sheet and the ribbon's row, and beside the filled button, and no other control on a resting screen draws one. The status band says `Press ? for keys`, holding ⌥ still shows key tips, and the status band still names a command's key after a mouse use. This narrows the earlier rule that every visible command shows its key. The aim behind that rule stands: the keyboard is learnable from the screen, from the places an analyst looks for a key and not from a key on every control.
- **Waiting is drawn with the design system's loading cue,** in place of a stock spinner.

Made on Hugh's behalf in that design, each of which can be changed without undoing the rest:

- **The order that decides which button is filled:** Open a file on the front door, then keeping a filter, then Save, then Run, then Share, the first that applies, so there is never more than one.
- **Where each control went.** The console opens from the run status in the status band. A run's progress stands where Run was, and the status band takes over when the run ends. The name stays in the title band and opens both of its fields when pressed. The ribbon is collapsed at rest and drops from a stage's name.
- **The window has a smallest size, 960 by 640 points,** the size every screen is held to.
- **Dark follows the same rules,** with its values chosen in the design system.

Made on Hugh's behalf in the build, each of which can be changed without undoing the rest:

- **The bands keep their height.** The macOS window controls keep their inset, and the window's size arithmetic changes only by the gaps.
- **A gap is inside a region's own rectangle,** half to each neighbour, so the declared regions still tile the window and the draw path and the size arithmetic go on reading one declaration.
- **A rail's extents count its gaps.** The rows were fitted to the sheet's width: nine points under 248, a measure step's row with unsaved work drops the word that says it is unsaved.
- **A sheet has no outline,** for the reason no line is drawn between regions: the step in tone does the separating.
- **The thin spine is drawn on the frame,** as the design's pictures show it. It holds marks and no content, so it is no sheet.
- **A resize edge still shows a line under the pointer and while dragged.** That line is feedback on an action and not a division at rest.
- **The console stays the window's width when open.** The design's picture draws it under the canvas alone and its text does not say. The narrower shape would change the arrangement's order for every rail.
- **The console's region goes away whole.** The arrangement's audit allowed that for a band only, since a band's reopening control is drawn elsewhere. The status band's run status is now that control for the console, so the audit allows it for a rail that names the control that brings it back, and refuses one that names none (`the_audit_refuses_a_rail_that_goes_away_and_names_no_control`).
- **The count stands first in the status band, and the band does not say "idle".** An engine at rest is not a thing to be told. "working" still is.
- **The run status's duration is the sum of its steps' recorded durations,** left out where no record holds one. arc's record times each step and gives the run's own start and finish in whole seconds only.
- **A document with no Protocol to run still has the control.** Over a chart spec opened on its own the entry reads `Console`, since `Not run yet` would promise a run that document cannot have. Every document with a console so has a drawn control that reopens it.
- **The run status is drawn only where its click can act,** and `Press ? for keys` only where `?` opens the sheet. A key or a control the chrome shows must act.
- **Run's progress replaces Run for the length of the run.** Run cannot act while its run is under way, so its place is free to say how far the run has got. A download that holds no run back leaves Run drawn, so that Run can still be taken.
- **The readout gives way before the name and Share do,** so a narrow band never draws it over a control. The cue alone still says that something is under way.
- **The contextual tab gives up its node's name before any tab is cut,** since the pane header says the name too and a tab cut away cannot be chosen.
- **The Name and Location fields stand on a ground of the raised tone.** A field's outline is too faint against the frame to be found there.
- **The `?` sheet is titled "Keys" and names each command by its label,** not its long name, since the label is the name the menus and the palette have taught. Its grouping and filter stay.
- **The system's reduced-motion setting is read on macOS alone, once a second at most.** The cue asks on every frame it is drawn. No other platform's setting is read, and there the cue moves.
- **The front door shows one real dataset, drawn live, then the analyst's own Protocols.** The large chart is a year of earthquakes on a map centred on the Pacific, composed on a worker when the door is drawn from the file the binary carries (`door_map.rs`), and a click on it opens those earthquakes. Its place is empty until the first map lands, and where one cannot be drawn its committed picture stands there. The tiles show each start's first chart alone, or the graph of the one start that has no chart, not a picture of the window.
- **The door says one line about files, and no slogan.** The line under its heading names the files it takes. A tile says something of its own only where a click will read the network.
- **A Protocol's row says how it stands in grey words, and its small spine carries the colour.** A short Protocol has a mark for each step. Past six steps each mark stands for neighbouring steps and shows the one that most needs attention, and a Protocol whose steps cannot be read has one mark for the whole of it. The name has all the width the words leave, and wraps rather than being cut.
- **Of the door's controls only Open a file shows its key,** since it is the filled one. New Protocol and Keys name theirs on hover.

Left to later pieces of the same look, and unchanged here: the chart shelf's cell keys and the Details tab's command list still draw their keys; Save is not yet drawn filled in the title band.

### The first screen on a dropped file

A single data file opens onto two surfaces: its rows in the grid, and its columns in the right rail's Columns tab (with the auto-generated map or chart in its own raised sheet above it). The spine is thin, the ribbon is collapsed and the console is put away. These are the choices behind that screen, with what each was chosen over.

Hugh's:

- **The grid and the Columns tab are what a dropped file shows first.** The screen has failed if a 14-column file at 1440 by 900 leaves fewer than four grid columns readable, or opens the Details tab, the full spine, the open ribbon or the open console by default.
- **The generated chart is a collapsible card in its own sheet above the Columns tab.** A card floating over the grid's bottom corner showed every column and the map at once but covered cells until dismissed, and no shipped region floats over content. A thumbnail chip in the pane header covered nothing but was too small to show an outlier, such as one point at the North Pole, which is what the picture is for.
- **The grid's header band is the compact one, 64 points,** stacking each column's shared mark (with an amber dot at rest when values are missing or invalid), bar histogram or category bars, and range or summary row, while FineType labels and valid shares show on hover. A two-line header about 36 points tall showed more rows and columns but took the distributions off the rows they describe. The full 127-point band is kept for when the right rail is shut.
- **A kept filter or sort shows on the thin spine at once as a pending mark, and Save makes it a step.** Writing the step to the Protocol the moment the filter is kept would give the same feedback, but would take away the one place where the analyst decides what the Protocol records.
- **Columns are shaded in layers:** text ink by storage type, a faint resting wash by type family, and a stronger wash for a column an operation reads, a filter names or a preview adds. Ink alone left a wide table hard to scan by column; washes alone left a number stored as text looking like its neighbours; and without resting washes the role washes had nothing to stand out from.
- **The values a table's step could not convert are never hidden by a thin spine.** They show as a mark on it and as a count beside the activity switcher.
- **An encoding is edited on the chart's own shelf cell,** in a card hung from it (`docs/charts-and-dashboards.md`). A click on the chart itself, on a mark, an axis, the legend, the title or empty space, opens the Details tab's Change section instead (`docs/inspector.md`), since what a part could become needs pictures and room the card does not have. The screen has failed if a click on `mark`, `x`, `y` or `colour` moves the focus across the window or opens a list with no visible row.

Made on Hugh's behalf, each of which can be changed without undoing the rest:

- **The Columns tab is painted from the column profile,** not by moving the dashboard's tiles into the rail. One painter serves every table (the opened file, a ran step, a failed-rows table, an unrun step's preview and a filtered profile), and the rail does not compete with the canvas for the frame's one hero plot in the split.
- **The card hides while the chart itself is on the canvas,** in the split or the Chart activity, so one picture is never drawn twice.
- **A saved or authored Protocol still opens on its authored picture, with the spine as a list,** so a reader following a curated workflow sees its steps. It takes the same collapsed ribbon and its console is put away too.
- **A filter over a source too large to profile on the preview connection keeps the whole table's figures and says so,** since figures that silently described other rows would be wrong (`docs/column-explorer.md`).

## Left out on purpose

- **The contents of the canvas:** the grid, chart design, dashboards, Panels and their actions.
- **A platform shell around the app,** a sidebar of apps and files. Brightfield is one application, and an outer level would have nothing to switch between. Nothing here depends on it, and Hugh may reopen it.
- **Navigation by object,** the business noun a Protocol's data describes. Quick open leaves room for it.
- **The keymap file.** The chrome only keeps every key in the registry.
- **Colour, type, density and icons,** which the design system settles.
