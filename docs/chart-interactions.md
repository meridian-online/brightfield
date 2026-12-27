# Clicks, hovers and regions

How the interactions a chart's file declares choose rows, what each publishes, and why. Read this before changing `contributor.rs`, `clause.rs`, `pick.rs` (in `brightfield-render` or `brightfield-shell`), `mark/drawn.rs`, or how `chart_item.rs` answers a press, a drag or a resting pointer.

## What each one does

| In the file | The hand | What it publishes |
|---|---|---|
| `intervalX`, `intervalY`, `intervalXY` | Drag | The range swept on each axis |
| `toggle`, `toggleX`, `toggleY`, `toggleColor`, `toggleZ` | Click a drawn mark | The mark's values on the named channels |
| `nearest`, `nearestX`, `nearestY` | Rest the pointer | The values of the row nearest it |
| `region` | Drag | The values of the marks the rectangle touches, each once |

- **Which channels.** `channels:` names them. Without it `toggleX` and `nearestX` read `x`, `toggleY` and `nearestY` read `y`, `nearest` reads both, `toggleColor` reads the fill or stroke and `toggleZ` reads `z`. `toggle` and `region` have to name them. A channel that no mark it can pick from draws a column on is named in a note.
- **Which mark.** The nearest one before the interaction in the file that has those channels, not the plot's first. A click and a region pass over a mark that draws a summary of its rows, such as a hexbin, a density or a regression, because none of its shapes stands for a row. A mark whose rows are grouped before it is drawn, such as a histogram or a bar of sums, has only the columns it is grouped by, so an interaction on any other passes over it, and the file gets a note when no mark is left.
- **A computed channel.** An expression or a transform with a value for each row is read from the column its mark returns it in, and the clause compares the expression, with its params still named so the choice follows them. A value of a group of rows or of a window, and a bin, publish nothing, and the file gets the same note.
- **Every interaction of a plot answers**, in file order. A click is each toggle's and a drag is the brush's.
- **Off a map's keyed countries**, a toggle on a `geo` plot is a click on a shape; `docs/maps.md` says how it publishes.

## Picking from what is drawn

No query runs to find what is under the pointer. `PlotHandle.gestures` carries a `Pick` holding the rows its mark was drawn from. `brightfield-render` places those rows with the scales on screen and answers three questions: the element at a point, the elements a rectangle touches, and the row nearest a pointer. The values are read off the row, and `value_at` gives each a form DuckDB compares with the column's own type.

- **Nearest.** `nearestX` counts the distance along y at a hundredth, and `nearestY` the distance along x. `maxRadius` is 40 pixels unless the file sets it. The last of several equally near rows wins.
- **Occlusion is ignored.** A click tries the interaction's own mark, whatever is painted over it.

## Clauses

- One value on one field, or several, makes a `Point`, the clause a click on a bar has always made, so what is served from a pre-aggregated table still is. Several fields, or a null among the values, make a `PointSet`.
- **A region over no mark keeps no row.** One drawn wholly in the margin publishes nothing. A toggle with nothing left chosen clears its clause.
- **Who published it, and who it spares.** A clause is held under the interaction's own path (`contributor.rs`), so two in one plot do not overwrite each other. The same name says what a crossfilter spares: the plot for a brush, a region or a toggle, and the mark alone for a nearest pick or `peers: false`.
- **Under `select: single`** one clause stands. A new one replaces it whoever made it, and clearing removes whichever stands. So where one click both clears and chooses, the clears are applied first. Shift adds to it even when another plot chose it.
- **A selection the file does not declare** is made by being named, and combines its clauses as `intersect`. A `filterBy` on one nothing publishes to filters nothing.
- **A nearest pick on a plain value** sets it to the row's value, or to a list when several channels are named. Leaving the plot keeps the value and clears a selection.

## When it publishes

- **A drag publishes on release.** Until then only the rectangle is drawn.
- **A hover publishes once the pointer is still**, and only when the row has changed.
- **A region that touches the same marks as before publishes nothing.** Its rectangle stays for as long as its clause is held, drawn in the style `brush:` gives, or as a dotted line. The rectangle is kept as axis values, so it follows the marks through a zoom. On an axis of categories it is kept as a share of the axis, and is not drawn once the categories change.

## Where it differs from Mosaic

- **A nearest row is published once the pointer rests**, not at each row it crosses. A pointer on its way across a chart is not a request to query every view.
- **A click on an earlier mark that draws the same columns chooses its value**, where Mosaic clears. A bar drawn behind its own filtered part is one bar to a reader, and the part that shows is where they click.

Both are in `DEVIATIONS.md`.

## Not offered in the window

The chart shelf, the ribbon and the palette offer none of this yet: a file declares it. How an explorer adds one waits on the design of making a chart by hand.

A plot split into panels takes none of them and says so (`docs/small-multiples.md`).
