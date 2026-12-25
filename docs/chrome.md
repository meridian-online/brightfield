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

- **The keyboard is learnable from the screen.** Hugh's reason: the best grid explorer he has used took a long time to learn, because its keys are not shown. Brightfield shows every key where its command is.
- **The window responds to what the analyst does.** The measure Hugh set is how far the window recognises and responds to the analyst's choices and actions. The status band naming a command's key after a mouse use is the plainest case.

## Goals

1. **Context at a glance.** The frame always shows which node of the Protocol is in focus and what is being done to it, what is running or when the Protocol last ran, and what can be done next.
2. **Commands are discoverable.** Every command lives in a visible taxonomy. A command the selection cannot take shows greyed, with a sentence naming what it needs.
3. **The keys are learnable from the screen.** Every visible command shows its key, holding ⌥ puts a key tip on every ribbon tab and command, and a command used with the mouse has its key named in the status band.
4. **Focus is the resting state, and composition comes on request.** One activity fills the canvas. A second pane, and several open places, are there when asked for.
5. **Consistency.** Each part of the chrome is in the same place in every activity, so what is learned once keeps working.
6. **Both kinds of analyst are met.** One arriving from spreadsheets and business-intelligence tools finds a ribbon. One arriving from a code editor can collapse it to a one-row header and work from keys and the palette.

## What would make it a failure

These hold even when everything works, and a change that breaks one is wrong whatever else it gains.

- **A header that grows.** Open, it is two rows: the title band and the command row. Collapsed, it is one.
- **Keys that look live and do nothing.** Every key the chrome shows must act. A keycap or key tip is drawn only for a binding that fires where the keys are now.
- **Chrome that comes and goes unpredictably.** Anything hidden comes back by one reliable key or click, in the same place each time.
- **Rows of tabs that look alike.** The ribbon's tabs, the activity switcher and the open places must not be mistaken for one another. They are three different components: line tabs in the title band, a segmented control in the pane header, and vertical tabs above the spine.
- **A greyed command that does not say why.** Greyed means a missing input and never a missing feature.

## What holds it together

- **Four kinds of region:** bands, rails, one canvas and overlays. A band has a fixed height and full width and is never resized. A rail has a default and a minimum extent, resizes, and collapses. The canvas takes what remains. An overlay floats over the canvas. `brightfield_workbench::arrangement` declares each region once, and the draw path and the arithmetic that sizes the window both read that declaration.
- **One command list.** The menu bar, the ribbon, the palette and the keymap all read the key registry (`crates/brightfield-keys`), so the four cannot disagree. A command declares what it needs, and each place greys it with the same sentence. The README's "Commands, menus and keys" says how.
- **Every key is a registry default.** No key is bound outside the registry, so a keymap file can change any of them. The keymap file itself is separate work.
- **The look comes from `meridian-online/design`:** its tokens, square chrome, its icon set, line tabs, keycaps, and hard shadows on overlays only. Brightfield draws no stand-in for a component the design system does not have yet, since a stand-in tends to stay. The shell builds no floating layer of its own, and Brightfield's own chrome drawing stays in `crates/brightfield-workbench/src/chrome.rs`.
- **The Protocol is the document,** and its graph is the spine for every view: sources lead to views, then grids and charts, then dashboards, then Panels.
- **macOS is the validated platform.** Linux and Windows have no global menu bar, so the same menus open in the window there, from the mark in the title band.

## The regions as they stand

```
┌ ● ● ●  ≡ brewtrend   Connect · Shape · Model · Publish │ Grid · ranking    ◐ ran 23 Oct · 29 days ago    ▶ Run ⌘↩ ┐  title band
│ [command key] [command key] [command key] │ [command key] [command key]                                    │  command row
├ open places ───────┬ rank › ranking   [Grid ⌥⌘G] Chart ⌥⌘C        table · 19,028 rows ┬ Columns · Inspector ───┤
│ ranking · Grid     │                                                                 │ installs_30d   0..41k  │
│ measures · Chart   │            one activity, full attention                         │ rating         1..5    │
├ spine ─────────────┤                                                                 │                        │
│ ● fetch ×6   2.3s  │                                                                 │                        │
│ ● load      1.4s   │                                                                 │                        │
│ ▪ ranking 19,028   │                                                                 │                        │
├────────────────────┴ Run log · Problems · Versions · Editor ─ rank · ok · 1.2s ──────┴──────────── ⌘J ────────┤  console
└ ranking · Grid · column installs_30d    Split · next time, press ⌘\          19,028 rows · idle ───────────────┘  status band
```

The shipped arrangement declares seven regions: the title band, the ribbon band, the status band, the console (the ledger rail), the navigator rail, the inspector rail and the canvas. The front door draws the title band alone of the bands: no ribbon and no status band.

### The menu bar

Eight menus built from the command list: Brightfield, File, Edit, View, Protocol, Data, Window and Help. They are native on macOS, and open from the title band's mark on a host with no menu bar. The README's "Commands, menus and keys" has the rules.

### The title band

One band that is also the window's top edge on macOS, where the system's title bar is hidden and the band moves the window when dragged and zooms it on a double click. From left to right it holds:

1. **The window's controls,** on macOS.
2. **The mark,** which leads home to the front door, or opens the menus where there is no menu bar.
3. **The document's name.** The file a chart was composed from is a hover on it.
4. **The ribbon's stage tabs, then the contextual tab** (`docs/ribbon.md`).
5. **The activity area.** During a run it says the step running, how many steps are done of how many, and draws a progress bar, read from arc's live stream. Otherwise it says when the Protocol last ran and how long ago, with a fresh, stale or failed mark, or "Not run yet". A click opens the Run log.
6. **Where the Protocol is kept,** as Name and Location fields, with rename on F2.
7. **Share** (`docs/share.md`), **then Run with its key ⌘↩** at the band's right end. Run is drawn on every Protocol window so that it is always in the same place, and greyed with its sentence where it cannot act: "The Protocol is running. Wait for the run to finish." during a run.

On a narrow window Run and the name field keep their room. The Location field and the activity area give way first, and the last tabs are cut before the name field goes.

### The ribbon's command row

A band of its own under the title band, for the selected tab, the only band that can be put away whole. `docs/ribbon.md` says what each tab lists, how a greyed command says why, the key tips while ⌥ is held, and collapse.

### The navigator rail: open places over the spine

- **The spine stays on screen.** It has three widths, which ⇧⌘B (`cycle-spine-width`) cycles:
  - **Thin:** a column of state marks, one per step, with the focused step marked. It is the rail's collapsed extent, so a hidden spine still shows every step's state regardless of stage or plumbing-drawer fold state. A click on a mark focuses its step and routes tabular steps directly to their table's Grid when the Protocol offers views. Each uncommitted exploratory move (an unrecorded grid-footer filter or sort, a kept summary or SQL step, or an uncommitted chart tweak) renders as a dashed pending draft mark beneath its parent table (with matching unsaved draft rows in List width and a compact pending strip in Graph width) until Save (`⌘S`) records it as a solid step, clearing removes it, or `Step back` (`⌥⌘Z`) peels off the latest move without touching the saved Protocol. A fresh (`ok`) failed-rows quarantine step (`<table>__failed` with rows) renders as a warning-ink outlined diamond mark with a centre dot (distinct in shape from a failed step's solid filled diamond); if that step becomes stale, failed, running, or unrun, its real state mark stays visible instead. Raw single-file drops (`Boot::data_file`, `Boot::of_one_source` with no saved chart and no recorded steps) and multi-panel Protocol tile galleries start in Thin width.
  - **List:** uniform left stage headers (`Acquire`, `Shape`, `Join`, `Model`, `Publish`, plus any custom stages) over merged 1:1 `(Step, Asset)` rows, optional group headers, and collapsible outcome-first plumbing drawers, with no redundant `grid` sub-row beneath a table and no bespoke model-first join curves or unjoined heading (`docs/protocol-grouping-and-filtering.md`). Defaults to 248 pt wide (minimum 160 pt). Authored and saved Protocols (saved charts, agent-authored dashboards and charts, single-panel Protocols, and multi-step Protocols) open in List width. Each row carries the five-glyph state mark (not run, running, ok, failed, stale), what it produced (a row count for a table, a table count for a multi-output step), and trailing amber badges for warnings or quarantine rows; step duration and timing appear in row hover, the Step pane header, and the Run log. The Spine header carries `Compact` and `Expand all` controls alongside the `graph` chip, plus a compact `Filter` toggle chip when the canvas holds a Protocol's Grid, Chart, or Step view (absent in the Model view and in a Grid opened from the Model view). Folding shares one `FoldState` across Spine, Graph, and Model view (`SpineOverride`). Clicking a step row picks that step (`Pick::Step`), unfolds the Inspector's Step section, and opens `StepPane` on the canvas (`CanvasHolds::Step`): SQL steps open in the vertical split editor with live DuckDB preview (or read-only with no preview when the Protocol is untrusted), `op:` steps show their parameter values, `check:` steps show pass/fail status, and `measure:` steps show deltas. Over a Protocol of several files it opens over the waiting model pane (`docs/open-places.md`). Clicking a table row opens its Grid directly when the Protocol offers views (and selects it on the graph otherwise). A click on a row of the Steps sheet puts the sheet's cursor on that row and picks the step.
  - **Graph:** the asset graph drawn in the rail, at a wider default, with a compact pending draft strip beneath the DAG while an unrecorded grid-footer filter or sort is active. Clicking a table opens its Grid directly when the Protocol offers views.
- **Picking a node or step in the spine makes it the focus,** and the activity switcher then acts on it; when the Protocol offers table views (including panel-tile Protocols such as the bundled gallery starts), clicking a table node (in Thin, List, or Graph width) or double-clicking a table node on the full-canvas workflow graph opens its standalone Grid directly, clicking a step row in List width opens `StepPane`, pressing `s` (`pick-step`) in the `Protocol` context picks the selected asset's producing step (or earliest reading step for an external input) to highlight its part nodes and edges on the Graph and unfold the Step section, and clicking the SPINE `graph` chip toggles between the workflow graph and the view it left (including an open panel, panel gallery, or `StepPane`). On a panel-tile Protocol, leaving an open panel for a standalone Grid preserves any unsaved edits quietly without blocking, puts the right rail on its Columns tab, which describes that grid's table as it does any grid's (`docs/column-explorer.md`; clicking a grid column header selects that column, untiled columns included, for the Inspector tab's Column section), and `View -> Chart` (`⌥⌘C`) or `Esc` releases the held table and returns to the panel.
- **New chart has a chip in the spine.** While New chart can act on the table or view in focus, a `+ new chart` chip on its own row under the SPINE caption starts a chart over it (`docs/charts-and-dashboards.md`).
- **The open places sit above the spine** as vertical tabs (`docs/open-places.md`).
- **Quick open, ⌘P,** lists every table and view of the Protocol by its DuckDB name, with the step that makes it. Choosing one puts it in focus in the activity the canvas already shows: a grid stays a grid, and a chart stays a chart when a chart the window can draw reads the table, or becomes the table's grid otherwise. Over a panel-tile Protocol's gallery or open panel, choosing a table opens that table's standalone grid directly (and `View -> Chart` or `Esc` returns to the panel). Over the graph or the model pane it moves the selection alone.
- ⌘B moves the keys to the spine and back.
- **The rail holds the places and the spine, and no picker.** A chart shelf cell's list of columns, marks or settings is a card hung from the cell (`docs/charts-and-dashboards.md`), never a section of this rail, so a long spine cannot crowd it and opening one does not move the focus here.

### The canvas and its pane header

- **One pane by default.**
- **The pane header names the node and the step that made it,** as `rank › ranking`. A dashboard has no step, so its crumbs are the table it reads and then itself. On a narrow header the general crumbs give way before the last one.
- **The activity switcher follows the crumbs,** each activity with its key: Grid (⌥⌘G), Chart (⌥⌘C) and Model (⌥⌘M, `relate`). It is a segmented control, and an activity the node cannot take is greyed with the sentence its command declares. When a table in Grid view has a companion failed-rows quarantine table with rows, a clickable `<N> failed rows` warning pill sits beside the switcher and switches directly to that table (where a `← Back to <table>` link returns to the parent table). While at least one uncommitted exploratory move (a pending filter, sort, kept summary/step, or chart tweak) sits on the exploration stack, a visible `Step back` button with its keycap (`⌥⌘Z`, `step-back`, also in the Edit menu, palette, and Grid/Chart contextual ribbon tabs) sits beside the switcher and peels off the latest exploratory move without modifying the saved Protocol. Whenever New chart can act on the table or view in focus and the suggestion four-square is not on the canvas, a `+ New chart` button with its keycap (`⌥⌘N`) stands beside the switcher, before any `Step back`, in the room the header leaves it: only `Step back`'s width is held back from the title, so on a narrow header New chart drops its keycap and then itself, after the title, `Step back` and the grid's column note (`docs/charts-and-dashboards.md`). This in-memory `Step back` is distinct from `step-back-to-version` inside the console's Versions panel, which restores an earlier saved chart version as an unsaved edit.
  - **Grid and Chart are the activities of a table or view.** Grid shows its rows, and Chart shows or starts a chart that reads it (`docs/charts-and-dashboards.md`). On a chart, Grid shows the rows it reads.
  - **The model step's activity is the model view.**
  - **Dashboards and Panels are nodes, not activities.** They sit later in the graph and open from the spine as places of their own.
  - **The switcher belongs to the node.** Switching keeps the node, the selected column and the grid's cursor, so going from a chart to the grid to find a field and back loses neither.
- **The header's right end** carries the node's kind and size, such as `table · 19,028 rows`, and is dropped before it would crowd the switcher.
- **The split, ⌘\ (`split-canvas`),** puts a chart and the rows it reads side by side, each pane with its own header and switcher. A press in a pane gives it focus, the activity keys act on the pane with focus, and ⌘\ again closes the pane without focus. Where it would change nothing, Split is greyed and says what it needs.
- The panel tiles draw no pane header. The Workflow Graph draws no standard pane header, and instead mounts a bounded quick-chip filter header inside the top band of the Graph canvas (`Find step or table...`, stage chips, contextual kind chips, `Warnings` toggle, and one-click `Upstream` / `Downstream` / `Both` / `Show all` / `Clear` lineage strip) whenever the Graph itself is visible (hidden while the Steps sheet or an empty-Protocol placeholder is shown). `/` focuses search when the header is visible, `Escape` unwinds search focus then active filters then the Steps sheet before yielding to outer window handlers, and ultra-narrow viewports suppress clipped inputs or chips rather than registering off-screen hit rects (`docs/protocol-grouping-and-filtering.md`).

### The right rail

The right rail has two tabs, defaulting to 348 pt wide (minimum 220 pt). `Columns (N)` is the column explorer, one row and an optional card for each column of the table the grid shows (`docs/column-explorer.md`); `Inspector` is the stacked sections that describe the selection (`docs/inspector.md`). The rail is on Columns over a grid, alone or in the split, and on Inspector over anything else and while an operation asks. Raw single-file drops open onto a calm two-surface layout: the compact Data Grid beside the open right rail, with the ribbon collapsed, the spine thin, and the console collapsed (while keeping the generated auto-chart live for Chart `⌥⌘C` and Split `⌘\`). Authored and saved Protocols open onto their authored dashboard or panel with the ribbon and console collapsed, the spine in List width, and the right rail collapsed on non-Grid views. ⌘⌥B hides the right rail and brings it back.

### The console

The bottom rail, with four tabs: Run log, Problems, Versions and Editor. Collapsed, it is one line showing the latest entry. ⌘J opens and closes it. The README's "The console" has the detail.

A chart spec opened on its own stays a chart with no Protocol behind it: it is no place, and Save writes the chart's own file. So the navigator, the Run log and Problems do not speak of a Protocol's missing tables or runs. They name the chart's file, the navigator lists the data sources it reads, and each says that opening a data file or a Protocol is what fills it (`crates/brightfield-shell/src/protocol/bare_chart.rs`).

### The status band

A band that is always drawn over an open document.

- **The left end** names the focused node, the activity and the selected column.
- **The centre** teaches. After a command is chosen with the pointer, from the ribbon, a menu, the activity switcher, an open place or the inspector, it shows the command's name and "next time, press" with its key for four seconds, the length of the window's toasts. A command run from its key or from the palette teaches nothing, and neither does one that was refused. While the graph holds the canvas, the centre carries the graph's key grammar (including `s step` for `pick-step`), and a teaching message takes its place for its four seconds.
- **The right end** carries the count for what the canvas holds (`19,028 rows`, or `12 of 19,028 rows` under a selection) and whether the engine is idle or working. A chart with no row count says, when it is sampled, how many rows it drew of those its query returns under the current filter and zoom (`500 of 19028 rows sampled`, the first sampled plot's on a dashboard), and otherwise its marks (`3 marks`), counting only the plots drawn: a dashboard tile the page skipped is left out.
- **When the left end is wider than its room**, the right end keeps its whole width and the widest left-end line gives way first, cut short with an ellipsis (no shorter than a word), then the next widest. A brush's condition is the usual long line, so it is shortened before the selected count and `Keep as filter` after it are pushed out of the band, and no left-end line runs into the row count. The whole line is the cut line's hover text.

### The palette

Space still opens every command. On an empty query its rows read under the ribbon's stage headings, in the ribbon's order, and a greyed row is drawn greyed with its sentence. `docs/palette-search.md` covers its matching and ranking. The palette is the fallback for whatever a collapsed ribbon hides.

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
- **The bottom band no longer holds the rows, and ⌘J changes job.** Grid is an activity, and the split shows the grid beside its chart, so ⌘J stopped moving the grid and opens and closes the console. The grid therefore has two homes: beside a chart in the split, and alone as the Grid activity.
- **The graph's key hints moved into the status band.** They had a band of their own under the canvas, which the chrome's design did not mention, and one more band was one more row.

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

- **The locator band went.** With the title band and the command row it would have made the open header three rows. Its contents moved: the Protocol's name and place to the title band, the crumbs to the pane header, the counts to the pane header's right end, and the source file's name to a hover on the title band's name.
- **The right rail's three tabs became one inspector of stacked sections,** most specific first, because the inspector describes the selection and a stack of titled sections says more of it at once than three tabs, one of which had to be guessed. The rail has two tabs again since the Columns tab below joined it: the table's columns are a list of their own, not a section of the selection's details.
- **The table's columns moved into the right rail as its Columns tab,** beside the Inspector tab. The grid's list and charts layouts, the column list beside the rows on a wide pane, the column list under the spine and the inspector's Fields and Encoding sections drew the same columns five ways; the grid draws rows alone and the Columns tab is the one view of a table's columns.
- **The bottom band's tabs became the console's:** Log is Run log, Quality is Problems (it drew only a run header), Rows was retired, and Editor and Versions stayed.
- **Run moved to the title band,** and the ledger strip's Run was removed. Two Run controls would be two places to learn one thing.
- **The ribbon opens on Shape and stays where the analyst puts it.** Moving the canvas changes only the contextual tab's name and commands, because a tab that jumped by itself would be chrome coming and going. The one exception is opening a Protocol of several tables, which opens onto the model: the ribbon selects Model there, since Shape's commands need a grid the model view does not have and would all be greyed. A reload of that Protocol keeps the tab where it was.
- **The bare G and C the first drawings showed for Grid and Chart became ⌥⌘G and ⌥⌘C,** since a bare C is the chart grammar's. No modified digit is bound.
- **A step's timings come from arc's run record,** its `duration_sec` and `start_sec`. The live stream carries no line for a step starting, so nothing could be folded from it. The timeline's span is the latest step end, because the run's own start and finish are whole seconds. A record written before arc measured the start keeps the duration and draws no bar, the spine draws no timeline column at all before a run, and after a run table and file rows never reserve an empty timeline column, so their names read in full.
- **The inspector's "upper quantile" is the upper quartile,** 0.75.
- **The teaching message lasts four seconds,** the toast's length, so the window has one meaning of "a few seconds".
- **Only the ribbon's collapsed state is kept between sessions.** The design asked only for that. The spine's width, the open places and whether the split is open are not saved. The split's divider is saved as before.
- **What the canvas shows before a node is focused did not change:** the graph, when the Protocol has no chart.

### The first screen on a dropped file

A single data file opens onto two surfaces: its rows in the grid, and its columns in the right rail's Columns tab. The spine is thin, and the ribbon and the console are collapsed. These are the choices behind that screen, with what each was chosen over.

Hugh's:

- **The grid and the Columns tab are what a dropped file shows first.** The screen has failed if a 14-column file at 1440 by 900 leaves fewer than four grid columns readable, or opens the Inspector tab, the full spine, the open ribbon or the open console by default.
- **The generated chart is a collapsible card at the top of the Columns tab.** A card floating over the grid's bottom corner showed every column and the map at once but covered cells until dismissed, and no shipped region floats over content. A thumbnail chip in the pane header covered nothing but was too small to show an outlier, such as one point at the North Pole, which is what the picture is for.
- **The grid's header band is the compact one, about 83 points,** with its valid share, each column's type named by its title, small histogram or top-value bar and range. A two-line header about 36 points tall showed more rows and columns but took the distributions off the rows they describe. The full 127-point band took too much of a first screen.
- **A kept filter or sort shows on the thin spine at once as a pending mark, and Save makes it a step.** Writing the step to the Protocol the moment the filter is kept would give the same feedback, but would take away the one place where the analyst decides what the Protocol records.
- **Columns are shaded in layers:** text ink by storage type, a faint resting wash by type family, and a stronger wash for a column an operation reads, a filter names or a preview adds. Ink alone left a wide table hard to scan by column; washes alone left a number stored as text looking like its neighbours; and without resting washes the role washes had nothing to stand out from.
- **A table's failed rows are never hidden by a thin spine.** They show as a mark on it and as a count beside the activity switcher.
- **An encoding is edited on the chart's own shelf cell,** in a card hung from it (`docs/charts-and-dashboards.md`). A click on the chart itself, on a mark, an axis, the legend, the title or empty space, opens the Inspector's Change section instead (`docs/inspector.md`), since what a part could become needs pictures and room the card does not have. The screen has failed if a click on `mark`, `x`, `y` or `colour` moves the focus across the window or opens a list with no visible row.

Made on Hugh's behalf, each of which can be changed without undoing the rest:

- **The Columns tab is painted from the column profile,** not by moving the dashboard's tiles into the rail. One painter serves every table (the opened file, a ran step, a failed-rows table, an unrun step's preview and a filtered profile), and the rail does not compete with the canvas for the frame's one hero plot in the split.
- **The card hides while the chart itself is on the canvas,** in the split or the Chart activity, so one picture is never drawn twice.
- **A saved or authored Protocol still opens on its authored picture, with the spine as a list,** so a reader following a curated workflow sees its steps. It takes the same collapsed ribbon and console.
- **A filter over a source too large to profile on the preview connection keeps the whole table's figures and says so,** since figures that silently described other rows would be wrong (`docs/column-explorer.md`).

## Left out on purpose

- **The contents of the canvas:** the grid, chart design, dashboards, Panels and their actions.
- **A platform shell around the app,** a sidebar of apps and files. Brightfield is one application, and an outer level would have nothing to switch between. Nothing here depends on it, and Hugh may reopen it.
- **Navigation by object,** the business noun a Protocol's data describes. Quick open leaves room for it.
- **The keymap file.** The chrome only keeps every key in the registry.
- **Colour, type, density and icons,** which the design system settles.
