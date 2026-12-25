# Interactions, inputs and legends a chart's file declares

Each interaction, input and legend a Mosaic file can declare publishes the selection Mosaic publishes for the same action, and every view bound to that selection follows.

The reference is `uwdata/mosaic` at `17bdd86` (vgplot spec 0.36.0): `packages/vgplot/plot/src/interactors`, `packages/vgplot/plot/src/legends`, `packages/vgplot/inputs/src` and `packages/mosaic/core/src/Selection.ts`.

## Goals

- **Interactions.** `nearest`, `nearestX`, `nearestY`, `region`, `toggle`, `toggleColor`, `toggleZ`, `pan`, `panX`, `panY`, `panZoom`, `panZoomX`, `panZoomY`, with every option each takes.
- **Inputs.** `search` and `table`; every option of `menu` and `slider`.
- **Legends.** `opacity` and `symbol`, and `as` on all three legends.
- **What is marked as working, works.** Five gaps found while reading the code are in scope, because the goals above stand on them:
  - the window never draws `input: menu`;
  - a colour legend with `as` cannot be clicked;
  - a plot keeps only its first brush or click, though published files declare two;
  - `toggleZ` and `toggleColor` are refused as unknown names;
  - a view filtered by a selection the file does not declare is never filtered (`overview-detail`, `weather`).

Done when, for each name above, a test performs the action in a window over a live session and checks both the clause published and the rows of a second view bound to it.

## Non-goals

- The selection options `empty`, `cross` and `include`, and interactions over a computed channel. Separate work, being built now.
- Drawing marks, their options (`symbol`, `z`, `channels`) and the opacity and symbol scale settings. Separate work, being built now. This work reads them.
- Offering any of this on the chart shelf, the ribbon or the palette. How an explorer adds one in the window waits on the design of the creation flow.
- Drawing inputs in an exported PNG. The space stays empty there, as it does today.
- Small multiples. A split plot takes no pointer interaction today and says so; that recorded limit stays.

## Design

### Who published a clause, and who it spares

Mosaic keeps two facts apart: which interactor a clause came from, and which views it does not filter. Brightfield uses the plot's path for both, so two interactors in one plot overwrite each other, and a legend or `peers: false` cannot be expressed.

- The contributor becomes the interactor's own component path (`root/hconcat[0]/plot[3]`), which no other interactor shares.
- The contributor's name also says what it spares: its plot (brushes, `peers: true`), its mark (nearest, `peers: false`) or nothing (inputs and legends). `compile_selection` and pre-aggregation ask one function, `spares(contributor, subscriber)`, in place of comparing paths themselves. A name with no such mark is a plot's path and spares that plot, as today, so no signature changes.
- `PlotHandle.gesture: Option<_>` becomes `gestures: Vec<_>`, in file order.

### Selections a file does not declare

In Mosaic, naming a selection creates it, whether an interaction, an input, a legend or a `filterBy` names it, and it resolves as `intersect`. Brightfield does the same. One lookup answers for a declared and an undeclared name, and filtering, highlighting, pre-aggregation and the selection readout all ask it. The default changes from `single`, which a highlight and the readout both read today, so the readout still matches the SQL. A `filterBy` on a name nothing publishes to opens and filters nothing, where today the file is refused; a `filterBy` on a plain value is still refused.

The grid's `where` and the Columns tab's condition reach an undeclared selection that a `filterBy` reads, as they reach a declared `intersect`. One that only a highlight reads is left alone, since those conditions would grey a chart instead of filtering it. A declared selection keeps its own resolution. The warning about an interaction's name (`InteractorBindingMissing`) stays for one that nothing declares or reads; the legend's (`LegendBindingMissing`) goes in the change that makes it work.

### Clauses

`Predicate` gains `PointSet` (one or several fields against a list of tuples, null-safe), `Match` (`contains`, `prefix`, `suffix`, `regexp`, case-insensitive) and `ListContains` (`any`, `all`). Existing `Point` clauses keep their SQL, so pre-aggregation and the golden queries do not move.

What an empty choice means follows the pinned revision, where the three differ:

| Choice | Clause |
|---|---|
| A region drawn over no mark | An empty point set, which matches no row (`clausePoints` gives `FALSE`) |
| A toggle whose last value is taken away, or a click on empty space | The clause is cleared |
| A list match with nothing chosen | The clause is cleared (`clauseList` gives no predicate) |

### Picking what is under the pointer

`nearest`, `region` and `toggle` act on the marks as drawn, as Mosaic's do, so no query runs to find them.

- `brightfield-render/src/pick.rs` answers three questions over a mark's drawn batch: the element at a point, the elements a rectangle touches, and the row nearest a pointer. It uses the renderer's own geometry for circles, lines, areas, rectangles and paths.
- Nearest uses Mosaic's distance: `nearestX` weights y by 0.01, `nearestY` weights x by 0.01, `maxRadius` is 40 pixels, and the last of equal rows wins.
- The fields published are the channel's column, or the `channels:` entry of that name. An interaction reads the columns a mark's rows already hold. A mark whose rows are grouped holds only the columns it is grouped by, and an interaction on any other passes over it.
- An interactor belongs to the nearest mark before it in the file, not the plot's first.
- Shift or Command adds and removes. A click on the only selected value, or on empty space, clears.

### When a query runs

The three existing rules hold. A drag (region, a continuous legend, a slider, typing in a search) coalesces to the newest value. A hover (nearest, a table row) publishes once the pointer is still, and only when the row changed. Pan and zoom publish when the gesture settles.

### Pan and zoom

- A plot that declares one takes exactly the axes and gestures it names, by plain drag and wheel. A plot that declares none keeps Brightfield's own navigation.
- Each axis publishes an interval on `x` or `y` (or `xfield`, `yfield`). A plot follows the selections it names, so plots that share `$xs` move together. **Reset view** clears them.
- Where a plot declares a brush and a pan, plain drag brushes and secondary drag pans.

### Inputs

- `input` is read before `select`, so `input: slider, select: interval` is an input in the tree and `select: point` is no longer refused.
- `brightfield-model` holds one framework-free model for each input. `brightfield-shell/src/inputs/` draws them on the page, at the place the file gives. The sliders in the rail stay and share the model.
- Option lists and data ranges come from DuckDB, honour `filterBy`, and are read again when it changes.
- `menu` has an **All** entry when its options come from data, takes `{ value, label }`, `null` and list values, and `listMatch`.
- `slider` takes its range from the data when none is given, with a step of a 500th of it.
- `table` reads rows in batches as it scrolls, sorts on a header click, and publishes the row under the pointer.

### Legends

- A legend with `as` publishes to any selection, not only a crossfilter, and spares nothing, so its own plot follows it.
- A legend of names acts as a toggle; unselected entries dim to 0.2. A continuous ramp takes a brush. Stepped ramps take neither, as in Mosaic.
- A legend that filters its own plot must not lose the entries it has not chosen. Under `colorDomain: Fixed` the names are pinned from the plot's first composition, on whichever of fill and stroke carries the colour scale. That takes the category-names case out of the recorded difference on pinned colours; the other case it holds, a number column on `stroke`, stays recorded. With an explicit list the list stands. With neither, the legend lists the names now drawn, as Mosaic's does.
- `opacity` draws a ramp and `symbol` draws each shape. Both work with `for`, with `label`, `columns`, `width`, `height`, `tickSize` and margins, and alone in a plot that sets only a domain.

## Proposed exceptions, for Hugh to confirm

Each is recorded in `deviations.yaml` by the pull request that makes it so. The first (DEV-0022, for a nearest row) and the second (DEV-0023) are recorded; the pan and zoom ones are not yet.

| What differs | Why |
|---|---|
| A nearest row or a table row is published once the pointer rests, not at each row it crosses | The ruling on hover: a sweep across a chart is not a request to query every mark. |
| A click on an earlier mark that draws the same columns, such as the whole bar behind its filtered part, chooses its value, where Mosaic clears | The part of the bar that shows is where a reader clicks. |
| Linked plots follow a pan or zoom when it settles, not during it | The ruling on navigation. The plot under the pointer moves with it. |
| A plot that declares no pan or zoom can still be panned and zoomed | Brightfield offers this on every chart today. It publishes nothing. |

## Calls made on Hugh's behalf

1. **Size.** Suggested as a small change and run as a project: thirteen interactions, four inputs and three legends, and the parent issue asks for a spec and a plan.
2. **The five gaps above** are fixed here, since a menu nobody can see cannot publish.
3. **Inputs are drawn on the page**, following the standing rule that what a reader of a chart needs comes from its file. The rail keeps its sliders.
4. **The exceptions above** are proposed, not settled.

## Testing

- Unit tests for each clause run its SQL in DuckDB, nulls and empty lists included.
- Picking is tested against each mark's drawn geometry, with a case that must miss.
- One window test for each interaction, input and legend: act, read the clause, read a second view's rows, clear, read them again.
- A test walks every published file in `crates/brightfield-spec/vendor/mosaic-specs/yaml` and fails on any warning that says one of these interactions, inputs or legends does nothing: `Unimplemented`, the interactor and legend binding warnings, and an incomplete slider. The limits this spec keeps are allowed by name (`BrushOnSplitPlot`), as are notes about marks and options outside this work.
