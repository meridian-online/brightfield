# Chart interactions: clicks, hovers, regions, brushes, and pan and zoom

How the interactions a chart's file declares choose rows or navigate views, what each publishes, and why. Read this before changing `contributor.rs`, `clause.rs`, `pick.rs` (in `brightfield-render` or `brightfield-shell`), `mark/drawn.rs`, `navigation.rs`, `app/navigation.rs`, or how `chart_item.rs` answers a press, a drag, a wheel turn or a resting pointer.

## What each one does

| In the file | The hand | What it publishes |
|---|---|---|
| `intervalX`, `intervalY`, `intervalXY` | Drag | The range swept on each axis |
| `toggle`, `toggleX`, `toggleY`, `toggleColor`, `toggleZ` | Click a drawn mark | The mark's values on the named channels |
| `nearest`, `nearestX`, `nearestY` | Rest the pointer | The values of the row nearest it |
| `region` | Drag | The values of the marks the rectangle touches, each once |
| `pan`, `panX`, `panY` | Plain drag (secondary drag beside a brush) | The visible range on the named axis selections (`x`, `y`) |
| `panZoom`, `panZoomX`, `panZoomY` | Plain drag and wheel (secondary drag beside a brush) | The visible range on the named axis selections (`x`, `y`) |

- **Which channels.** `channels:` names them. Without it `toggleX` and `nearestX` read `x`, `toggleY` and `nearestY` read `y`, `nearest` reads both, `toggleColor` reads the fill or stroke and `toggleZ` reads `z`. `toggle` and `region` have to name them. A channel that no mark it can pick from draws a column on is named in a note.
- **Which mark.** The nearest one before the interaction in the file that has those channels, not the plot's first. A click and a region pass over a mark that draws a summary of its rows, such as a hexbin, a density or a regression, because none of its shapes stands for a row, and over a raster tile, a sphere and a graticule for the same reason. A hull or a mesh is one shape for its group and is picked as a line is, by the group's first row. A picture is picked by its box once it has been read. A hover passes over a regression and a hexgrid whichever channel it reads, because their rows hold no row's position. A mark whose rows are grouped before it is drawn, such as a histogram or a bar of sums, has only the columns it is grouped by, so an interaction on any other passes over it, and the file gets a note when no mark is left.
- **A computed channel.** An expression or a transform with a value for each row is read from the column its mark returns it in, and the clause compares the expression, with its params still named so the choice follows them. A value of a group of rows or of a window, and a bin, publish nothing, and the file gets the same note.
- **Every interaction of a plot answers**, in file order. A click is each toggle's and a drag is the brush's.
- **Shift or Command adds and removes.** A plain click chooses the value clicked alone. With Shift or Command held it adds that value or takes it away and leaves the rest. A click on the only value chosen, or on empty space, clears.
- **Off a map's keyed countries**, a toggle on a `geo` plot is a click on a shape; `docs/maps.md` says how it publishes.

## Pan and zoom

- **Declared axes and gestures.** A plot that declares `pan`, `panX`, `panY`, `panZoom`, `panZoomX` or `panZoomY` accepts only the axes and gestures its file names: `pan*` accepts drag only (ignoring wheel scroll), `panZoom*` accepts drag and wheel, `*X` moves only x, and `*Y` moves only y. A single-axis pan or zoom holds the other axis at its unnavigated baseline domain rather than rescaling it to the rows surviving the moved axis's query.
- **Plain drag vs secondary drag.** On a plot with declared pan or zoom and no brush (`interval*` or `region`), a plain primary drag pans. Where a plot declares both a brush and a pan, plain drag brushes and secondary drag pans. If a plot declares both a click (`toggle*`) and a pan, a click within slop toggles and a drag past slop pans.
- **Published selections and linked plots.** `x:` and `y:` bind each active axis to a selection (declared or implicit `intersect`); `xfield:` and `yfield:` override the column named in the published interval clause (`x`/`y` channel of the nearest prior mark otherwise). A computed channel is published as its expression. Any plot whose pan or zoom interactor names the same selection follows that selection's interval on settle, and any mark with `filterBy:` on that selection narrows to it. Publishing from one linked plot retracts any sibling pan or zoom contributor's stale clause on that selection so linked views replace the shared viewport instead of intersecting stale ones.
- **Reset view vs Clear selection.** **Reset view** (`0`) clears all navigation extents and all pan or zoom selection clauses, restoring every linked view without clearing brushes. **Clear selection** (`Escape`) clears brushes and clicks without resetting panned or zoomed views.
- **No brush wash.** Pan and zoom clauses represent the active viewport rather than a selected sub-region, so `ink_committed_selections` draws no brush band for them.
- **The scale decides what a pixel is worth.** A pan or zoom reads its new ends back through the axis's own scale, so a pan on a log axis multiplies both ends by one ratio, and the value under the pointer stays under it on a log, symlog or power axis as it does on a linear one. A clamped axis (`xClamp: true`) moves past its ends as any other does, because the clamp holds values and not the view. A brush or a hover on a clamped axis stops at the axis's ends.
- **Undeclared plots.** A plot that declares no pan or zoom interactor keeps Brightfield's built-in navigation (secondary drag, wheel zoom, keyboard pan/zoom under the view's axis lock) and publishes nothing.

## Picking from what is drawn

No query runs to find what is under the pointer. `PlotHandle.gestures` carries a `Pick` holding the rows its mark was drawn from. `brightfield-render` places those rows with the scales on screen and answers three questions: the element at a point, the elements a rectangle touches, and the row nearest a pointer. The values are read off the row, and `value_at` gives each a form DuckDB compares with the column's own type.

- **Nearest.** `nearestX` counts the distance along y at a hundredth, and `nearestY` the distance along x. `maxRadius` is 40 pixels unless the file sets it. The last of several equally near rows wins. The distance is to where the axes put the row, as Mosaic measures it, so a mark moved by `dx` or `dy` is still hovered at its data. The exception is a label placed by `frameAnchor` or at a number written in the file: the distance is to the middle of the label as it is printed. A click and a region follow the shape as it is drawn.
- **Occlusion is ignored.** A click tries the interaction's own mark, whatever is painted over it.

## What a resting pointer reads out

Most charts have a readout with nothing written for it. A mark's `title`, `tip` and `channels` say what it holds, and are read for every mark but the specialist ones, a `raster` and a `heatmap`. `spec/src/layout/tip.rs` reads them, `render/src/mark/tip_rows.rs` keeps the rows and places a mark drew, and `shell/src/pipeline/tips.rs` finds the row and words its lines. No query runs.

- **`tip`** reads out the row nearest the pointer, within 40 pixels or the tip's own `maxRadius`. `x` and `y` count the other direction at a hundredth. A rule, a tick, a bar and an area take the direction Observable Plot gives them when `tip: true` is written. An area is measured to the middle of its band and a bar to the middle of its box. Of several marks with tips, the nearest row's is shown. `tip: false` turns a mark's own readout off.
- **`title`** is shown by itself, with no other line. With a `tip` it is the nearest row's. Without one it is that of the shape the pointer is over, and a line or an area is one shape, named by its first row. It names a column, except on a `frame`, where it is the words themselves. A frame's tip is at its middle.
- **`channels`** adds a line for each name and column. On a mark with no readout and no `tip`, they bring up a tip of their own, since a name written for the readout is a request for one. Plot shows nothing there. Mosaic's format takes a map written on the mark, so one held by a `$param` is not read and a note says so.
- **The order of the lines** is the channels the tip's `format` names, then `channels`, then the mark's own. `format` takes `null` or `false` to leave a channel out, or a number or date format. A radius goes by the plot's `rLabel`.
- **A mark drawn from groups** has only the columns it is grouped by, so a `title` or a `channels` column becomes one of them (`sql/src/readout_keys.rs`), as in Mosaic: a bar of a sum is split into a piece for each title.
- **A density, a contour and a fitted line** have no rows, so the tip reads the place on the curve, the cell or the line, its density where it has one, and the columns of its group. A title can name only those columns, and `channels` is named in a note.
- **The names of small charts** are marks too. An `axisFx` or `axisFy` reads out at its labels and a `gridFx` or `gridFy` along its lines, from the last row of the panel named. Written with no `data` they have no rows, and a note says so.
- **Named when it cannot act.** A note names a readout option on any other mark of a chart split into small charts, one for a column the mark's rows do not hold, an `rLabel` no tip shows, and the parts of `tip` that only place its box.

## Clauses

- One value on one field, or several, makes a `Point`, the clause a click on a bar has always made, so what is served from a pre-aggregated table still is. Several fields, or a null among the values, make a `PointSet`.
- **A region over no mark keeps no row.** One drawn wholly in the margin publishes nothing. A toggle with nothing left chosen clears its clause.
- **Who published it, and who it spares.** A clause is held under the interaction's own path (`contributor.rs`), so two in one plot do not overwrite each other. The same name says what a crossfilter spares: the plot for a brush, a region, a toggle or a pan/zoom, the mark alone for a nearest pick or `peers: false`, and nothing for a legend, whose own plot follows it (`docs/legends.md`). Filtering and the pre-computed summaries ask one function, `spares`, and compare no paths themselves.
- **Under `select: single`** one clause stands. A new one replaces it whoever made it, and clearing removes whichever stands. So where one click both clears and chooses, the clears are applied first. Shift adds to it even when another plot chose it.
- **A selection the file does not declare** is made by being named, whether an interaction, an input, a legend or a `filterBy` names it, and combines its clauses as `intersect`, as in Mosaic. One lookup (`selection_node`) answers for a declared and an undeclared name, and filtering, highlighting, the pre-computed summaries and the selection readout all ask it, so the readout says what the SQL does. A `filterBy` on one nothing publishes to filters nothing, and a `filterBy` on a plain value is still refused. An interaction whose name nothing declares, filters by or highlights on gets a note.
- **The grid's `where` and the Columns tab's condition** reach an undeclared selection that a `filterBy` reads, as they reach a declared `crossfilter` or `intersect`. One that only a highlight reads is left alone, since those conditions would grey a chart instead of filtering it.
- **A highlight dims rows, and keeps them.** `select: highlight` draws the rows its selection leaves out in the style it writes, or at a fifth of their opacity (`pipeline/highlight.rs`). It acts on a mark that draws one shape for each row, whatever order `sort` puts them in, and a bar that counts or adds up its rows shows the selected part instead.
- **A nearest pick on a plain value** sets it to the row's value, or to a list when several channels are named. Leaving the plot keeps the value and clears a selection.

## When it publishes

- **A drag publishes on release.** Until then only the rectangle is drawn.
- **A hover publishes once the pointer is still**, and only when the row has changed.
- **A pan or zoom publishes when it settles** (button release or the first frame with no wheel travel). Until then only the plot under the pointer moves.
- **A region that touches the same marks as before publishes nothing.** Its rectangle stays for as long as its clause is held, drawn in the style `brush:` gives, or as a dotted line. The rectangle is kept as axis values, so it follows the marks through a zoom. On an axis of categories it is kept as a share of the axis, and is not drawn once the categories change.

## Where it differs from Mosaic

- **A nearest row is published once the pointer rests**, not at each row it crosses (DEV-0022). A pointer on its way across a chart is not a request to query every view.
- **A click on an earlier mark that draws the same columns chooses its value**, where Mosaic clears (DEV-0023). A bar drawn behind its own filtered part is one bar to a reader, and the part that shows is where they click.
- **Linked plots follow a pan or zoom when it settles**, not during it (DEV-0024). The plot under the pointer moves with every step while DuckDB queries once at settle.
- **A plot that declares no pan or zoom can still be panned and zoomed** (DEV-0025). Brightfield offers local view navigation on every continuous chart and publishes nothing for it.
- **A brush starts anywhere inside the plot's frame** (DEV-0033), where Mosaic keeps it to the ranges the file writes (`xRange`, `yRange`). A side past the end of the axis reads the value the scale gives that pixel, so the brush keeps the rows drawn there. On a clamped axis it reads the end's value, and rows past the end are left out.

All five are in `DEVIATIONS.md`.

The selection options `empty`, `cross` and `include` are not applied yet when a selection's clauses are combined. That is work still to do and not a ruling, and the recorded differences cite it as a gap (`docs/mosaic-side-by-side.md`).

## Not offered in the window

The chart shelf, the ribbon and the palette offer none of this yet: a file declares it. How an explorer adds one waits on the design of making a chart by hand.

A plot split into panels takes none of them and says so (`docs/small-multiples.md`).

## What holds it

Each interaction has a window test that performs it over a live session and reads both the clause published and the rows of a second view bound to it, then clears and reads them again. `crates/brightfield-spec/tests/interactions_corpus.rs` walks every published Mosaic example and fails on a warning that says an interaction, an input or a legend does nothing. The limits that stay are allowed there by name and by file, and an allowance no file needs fails the walk, so none outlives its cause.
