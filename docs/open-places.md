# The open places

The navigator rail lists the places the reader has been, above the spine, the way a browser lists its tabs down the side. A place is one node in one activity: a table's grid, the chart a dashboard draws, or the Protocol's graph; while the window holds the model, the model pane or the rows it opened in the grid. Read this before changing what counts as a place, when one is added or closed, or the place keys.

## What a place is

`crate::spine::Place` is read off the canvas's latch, `CanvasHolds`, so a click on a place puts back exactly what the canvas held:

- `Place::Graph` is the asset graph. It names no one node, so its tab reads `Protocol · Graph`.
- `Place::Grid(node)` is a table or view listed as rows, `<node> · Grid`.
- `Place::Chart { node, table }` is a chart or dashboard drawn over `table`, `<node> · Chart`. Its tab carries the unsaved-draft dot while the chart document holds unsaved work for that chart over that table (and no draft is open). Clicking, walking, or closing onto a chart place whose chart or table is not yet held opens it through `follow_the_canvas` -> `open_chart_node`, keeping evicted unsaved edits in Versions and moving at once (refusing with the `Could not keep unsaved edits in Versions` banner if Versions cannot record them).
- `Place::Step(step)` is a picked step opened in `StepPane` (`CanvasHolds::Step`), labelled `<step>`. Its tab carries the unsaved-draft dot while that step's in-memory SQL buffer (`StepSqlBuffer`) is dirty. Closing a step place with `⌘W` removes the tab without discarding its dirty SQL buffer, so reopening the step from the spine or Steps sheet restores the unsaved edits; document swaps to a different Protocol or the front door clear all buffers, and closing or leaving the Protocol asks before discarding dirty step SQL.
- `Place::Draft { table }` is a draft chart that no file holds yet, over the table it reads.
- `Place::Report(node)` is a bound Markdown report's preview.

A bare chart opened with no Protocol behind it, and the Protocol's panel gallery or open panel view, are no place, since neither is a node of the Protocol that a click could put back. When a panel-tile Protocol leaves the panel view for its workflow graph, a standalone table Grid, or a Report preview, open places appear above the spine for those views. `MeridianApp::places_shown` is the one test for these: the list is drawn, places are opened and the place keys are offered exactly when it holds.

## The model's places

The model swaps the window's documents to open a table's rows in the grid: the grid it opens is another document's, so what the canvas held over it cannot be put back through the latch. So the model keeps a list of its own, `ModelDoc::places`, of `crate::spine::ModelPlace`s, drawn above the model's spine in the same place and the same way, beside the pane and beside the grid:

- `ModelPlace::Model` is the model pane, `Protocol · Model`. Its tab carries the unsaved-draft dot while the pane holds a draft no run has followed.
- `ModelPlace::Table(name)` is a model table's rows in the grid, `<table> · Grid`.
- `ModelPlace::Join(name)` is a join's joined rows in the grid, `<join> · Grid`.
- `ModelPlace::Step(name)` is a step of the model's Protocol in `StepPane`, `<step> · Step`. Its tab carries the unsaved-draft dot while that step's SQL buffer is dirty.

A step opens from the spine's List width, beside the pane or beside a table's rows (`MeridianApp::open_model_step`): from its own row, from its row in a plumbing drawer, or, when it shares a row with the table it makes, from the mark leading that row, whose name opens the rows. A model table's whole row opens its rows, since the step that writes it has a row in the drawer beneath. A mark in the Thin width opens the step's table instead, and the step itself when it makes none, as on any Protocol's spine. The step pane reads the Protocol's steps from the grid's document, so from the pane a table's rows are opened behind the step first: a table the step makes, else one it reads, else any the Protocol has, so a check, a step whose run failed, or one whose table the grid cannot draw opens too. With rows already in the grid the canvas moves alone, and unsaved chart edits there stay where they are: going back to that table, by its row, its place or closing the step, moves the canvas alone too, back to the grid or the chart it held, and its tab keeps its unsaved dot meanwhile. After a run the table is opened again instead, for its new rows, unless it holds edits made since the run: those stay, over the rows from before the run, and a banner says so. The step header's Grid opens the step's own table the same way, raw and failed-rows tables included, as a place of its own when another table is behind the step (`MeridianApp::settle_canvas_behind_step`). A Protocol whose database holds no table yet cannot show a step, and a banner says to run it.

The way back to the pane and on to another table's rows passes through a window that holds no document. The steps' unsaved SQL is kept across both (`MeridianApp::keeping_step_sql`), ⌘S from the pane writes it, and Run from the pane saves it first. A reload asks about unsaved SQL first, as it does about any unsaved edit, and then opens the Protocol afresh with the step still on the canvas.

The silver and failed-value steps (`silver_<table>`, `failed_<table>`) open read-only there, with a line above the SQL saying the model writes them: every run and every save of the model writes their files afresh, so a saved edit would be lost at the next run. The load steps and every step added since are written once, and take edits.

Rows opened from the model land on their Grid, under the Grid and Chart switcher, whatever the size or shape of the table: the place and the status band call them Grid, and the operations that start from the grid (Join tables on a key among them) need its rows. The rows' generated chart is a press of Chart away. A chart saved for those rows is what the analyst last made of them, so it opens instead.

The rows are one place whichever of their own activities the grid's document shows: a click on their spine row, the rows' chart and the grid's graph are still that table's rows over the model. A click on a model place goes the model's own ways, as a click on its spine does: back to the pane (`MeridianApp::back_to_model`), then on to the rows it names (`MeridianApp::open_model_in_grid`). Unsaved edits in the grid's dashboard are kept in Versions on the way back so a click on another place, or ⌘W on the rows, moves at once; if Versions cannot record them, the way back raises the `Could not keep unsaved edits in Versions` banner and leaves the canvas and the list as they were, and the rows' tab carries the dot while they remain unsaved.

The list goes with the model, when another document is opened over it. A place whose table, join or step the model no longer has is closed. The Protocol's own list is not opened while the window holds the model.

## When places are added and closed

`MeridianApp::sync_places` runs at the head of each frame, straight after the canvas's latch is reconciled. It closes a place whose node the documents no longer have, then opens the place the canvas shows: a new place goes at the bottom of the list, and one already open becomes current again. So however the canvas moved (a spine row, an activity key, the graph chip, quick open), the place appears once.

Leaving the Protocol closes every place, whether for the front door or for another document opened over it (`MeridianApp::documents_changed`). The places are not kept between sessions.

Closing the current place makes the one above it current, or the one below when it was the top, and puts that place on the canvas. For `Place::Step`, closing the place preserves its dirty SQL buffer in memory across in-place reloads so reopening the step never loses unsaved edits. The last place is never closed, because the canvas always shows something: ⌘W on it leaves it, and the window stays.

## How they are drawn

The navigator's pane draws the places above the spine only when more than one place is open, in their own scroll area, so a single open view stays uncluttered and the places stay put while the spine scrolls. The places take at most a third of the pane (`PLACES_MAX_SHARE`) and scroll in their own area past that, so however many tables the reader has visited, the spine keeps two thirds of the pane. When the current place changes, its tab is scrolled into view; it is not held there on every frame, which would undo the reader's own scroll. Each is the design system's `meridian_egui::vertical_tab`: the current place is the cell joined to the canvas, and its close control shows on the current place and under the pointer, except when it is the only place: the last place is never closed, so its tab draws no close control and exposes no Close button. The pane reports a click or a close as `PlaceAsk`, and the window, which owns what the canvas holds, acts on it, as it does a click on a spine row.

## Their keys

All three are global and sit in the Window menu. They need an open Protocol with its places drawn, which is the `PlacesShown` condition: while the panel gallery or an open panel holds the canvas the list is not shown, so the menu greys the three, and a key says why rather than walk or close a list the reader cannot see. Once the canvas holds the Protocol's workflow graph, a standalone table Grid, or a Report over panel tiles, the list appears and the three keys act on it. Over the model they walk and close the model's list.

| Verb | Key | Does |
|---|---|---|
| `next-place` | ⇧⌘] | the place below, the top after the bottom |
| `prev-place` | ⇧⌘[ | the place above, the bottom before the top |
| `close-place` | ⌘W | closes the current place, never the last |

A US layout's Shift turns a bracket into a brace, and egui reports the logical key, so the window takes either spelling for the bracket chords.
