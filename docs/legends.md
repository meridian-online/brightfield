# Legends: colour, opacity and symbol

A chart's file puts a legend on a plot with `legend: color`, `legend: opacity` or `legend: symbol`. Each is drawn outside the plot's data area from the scale the plot's marks are drawn through, and one that names a selection with `as:` can be clicked or brushed to filter every view that reads the selection, its own plot included.

This note records what each legend draws and from what, where a plot's legends stand and which options each place reads, which plot a legend belongs to, what a click and a brush publish, how the names of a colour are kept under a filter, how marks and the opacity legend share one scale, the warnings a legend can raise, where this differs from Mosaic, and the rulings behind each choice. Read it before changing `crates/brightfield-shell/src/legend.rs`, `legend/channels.rs` or `legend/act.rs`, the legend bindings in `crates/brightfield-spec/src/analysis.rs`, the legend parts of `crates/brightfield-spec/src/layout.rs` and `layout/placed.rs`, `crates/brightfield-render/src/opacity.rs`, `symbol.rs` or the colour pin in `scale/pin.rs`, or how `chart_item.rs` answers a press on a legend.

## What each legend draws

| In the file | What is drawn | Read from |
|---|---|---|
| `legend: color` | A swatch and a label for each name of a colour that paints names. A ramp with its two ends for a colour that paints numbers, with a label at each power of ten on a `log` scale and the pivot at the middle of a diverging one. A ramp a setting bends (see "The colour scale's settings") is drawn along its own curve. A block for each step of a `quantize` or `quantile` scale, with the value at each edge. | The plot's colour scale: its fill, or its stroke when nothing is filled, as a line is coloured. |
| `legend: opacity` | A ramp of the legend's own ink, from the opacity the low end is drawn at to the opacity the high end is drawn at. `opacityScale: log` labels the powers of ten and `opacityScale: quantize` draws steps. | The plot's opacity scale, over `opacityDomain` or, without one, the two values its first opacity column is clear and solid at. |
| `legend: symbol` | A row for each name, with the shape that name takes and its label. | `symbolDomain`, or without one the different values of the plot's symbol column: text in the order a colour scale lists it, dates oldest first, numbers lowest first. |

- **A legend is drawn from the scale the marks wear.** The swatches are the palette the marks were painted with and the labels are the scale's own categories, so a legend cannot say something the chart does not draw. `LegendSpec` holds what a legend says with no drawing type in it, so a unit test can assert it.
- **The "Other" row.** Brightfield's own palette has eight colours and is never started again. A colour with more names than that keeps the first seven and folds the rest into one last row named "Other", or "Other (2)" beside a real name "Other" (DEV-0004). The row stands for several names, so a click on it chooses nothing. A palette the plot writes as `colorRange` cycles, with a row for every name.
- **A symbol legend's shapes.** The shapes are the plot's `symbolRange` when each of its entries names one. Otherwise they are taken in turn from seven filled shapes (circle, cross, diamond, square, star, triangle, wye) when the first mark that sets `symbol:` is drawn filled in, and from seven outlined ones (circle, plus, times, triangle2, asterisk, square2, diamond2) when it is drawn as a ring or the plot has no such mark, starting again when the names outnumber them. The renderer that draws the mark says which (`mark_is_filled`): a dot is filled in unless it names a stroke and no fill. A row wears its name's colour when the column that picks the shape picks the colour too, and the legend's ink otherwise. `brightfield-render/src/symbol.rs` holds the fourteen outlines, each with the area of a circle of the same radius, or close to it for the ones made of lines.
- **Marks and the symbol legend share one scale.** `DotRenderer` draws each dot (`dot`, `dotX`, `dotY`) using the shape from the plot's `Scale::Symbol`, so the legend and the marks share `symbolDomain`, `symbolRange` and the filled or outlined choice (`mark_is_filled`).
- **A legend's name.** Its `label:` when it writes one, and no name for `label: null` or an empty one. Without a `label:`, a colour legend takes the plot's `colorLabel`, then the column's name, then `count` or `density` for a colour a transform made. An opacity legend takes the name of the opacity column, and a symbol legend the name of the symbol column.

## A plot with no marks

A plot that holds one legend or more and no mark is written to show a scale it sets the domain of. It draws no data area, so its own `width:` and `height:` size nothing: it is as wide as its widest legend and as tall as its legends stacked.

- **What its legends show is read from the plot's own keys, with no rows read.** A colour legend reads `colorDomain` on the scale `colorScale` names, in `colorScheme` or `colorRange`: a list of names is a list of swatches, and two numbers are the ends of a ramp, a diverging ramp, a `log` ramp or steps. A `colorRange` gives the steps of a `quantile` scale their colours, sampled at as many as there are steps. An opacity legend reads `opacityDomain`, `opacityRange` and `opacityScale`. A symbol legend reads `symbolDomain` and `symbolRange`.
- **A legend whose plot sets no domain for its channel shows nothing** and is left out.
- **Its name is its `label:`**, and for a colour legend without one the plot's `colorLabel`. There is no column to name it after.
- **A standalone legend whose `for:` names such a plot is drawn the same way**, where it stands in the layout, wherever the plot and the legend are in the file.

## Where a plot's legends stand

A legend never sits inside the plot's data area, and a plot draws each of its legends in one place only. There are three places.

| Place | When | How it is laid out |
|---|---|---|
| The band at the plot's right | A legend in the plot's own list, or a standalone one that reads the plot, unless the file puts it under the plot | The plot gives the band up out of its own box, so nothing else on the page moves. Its legends stack down the band: colour, then opacity, then symbol. |
| A band under the plot | A standalone `legend: color` that comes after its plot in the same `vconcat` and names it by `for:` | The layout gives the legend a band 44 points high and as wide as the plot, and lays the plot out in the height above it. The ramp runs left to right with its values under it, or the swatches stand in a row. |
| A box of its own | A legend of a plot with no marks, or a standalone legend `for:` one | Its `width:` by its `height:`, or 480 by 44 points for the one it does not write. It is drawn as a legend under a plot is. |

- **At the right, each legend is offered an even share of the room left in the band**, and one that takes less leaves the rest to those under it. Each is cut at the foot of its share, and one the band has no room for is not drawn. On a titled plot the band starts under the title's row, and beside a map it starts level with the map's top (`docs/maps.md`).
- **The band's width.** A legend that writes no `width:`, `tickSize:` or side margin takes the width of what it holds: at least a swatch and a 96-point label column for a list, the ramp and its widest value for a number legend, and either up to 192 points for a wider name. A band grows and does not shrink while its legend names the same column, so a brush that moves a ramp's ends does not move the plot.
- **A plot with one colour legend and no options is laid out as it was** before the other two legends were drawn.

### Which options each place reads

Every place reads `label:` and `columns:`, which lays a list of swatches or shapes out in that many columns, filled one after the other. Under a plot and in a box of its own, the rows of each column are centred on the box's height, and start at its top when they are taller than it, so the rows cut away are the last. A value that is no number, a negative one and a `$param` are read as not written.

| Option | At the plot's right | Under the plot | In a box of its own |
|---|---|---|---|
| `width:` | The width of the block and of the band the plot gives up | The legend's box in the band, no wider than the band; a ramp runs the box's width and not the usual 240 points | The width of the box the layout gives it |
| `height:` | How far down its share of the band the block reaches; a ramp or steps run that far | The legend's box, no taller than the band | The height of the box the layout gives it |
| `tickSize:` | A line that long from the ramp or the steps to each value, which stands that much further off | A line that long from the foot of the ramp or the steps down to each value | The same as under a plot |
| `marginLeft:`, `marginRight:`, `marginTop:`, `marginBottom:` | Taken off the box's sides; the side margins widen the band when no `width:` is written | Taken off the box's sides | Taken off the box's sides |

The band under a plot keeps its 44 points and the plot's width whatever the legend writes. A list draws no tick.

## Which plot a legend belongs to

- **A legend in a plot's own list** belongs to that plot.
- **A standalone legend with `for:`** belongs to the plot of that name. A `for:` that is a `$param` names no plot.
- **Two plots of one name.** A plot's name is meant to be its own. Where two plots with marks share a name, a legend `for:` it is drawn at each of them, and its selection reads one: the later plot that draws a plain column on the legend's channel, or failing one the later plot. A click on the legend drawn at the other does nothing. Where two plots with no marks share a name, the legend shows the later one.
- **A standalone legend with no `for:`** is matched among the plots that have marks. It belongs to the file's one such plot that has something to show on its channel: a colour scale, an opacity column or `opacityDomain`, a symbol column or `symbolDomain`. With several such plots it belongs to none and is not drawn. A legend meant for a plot with no marks has to name it by `for:`.
- **A plot's legend on one channel is one legend.** A colour legend under the plot comes first, then one in the plot's own list, then a standalone one that names the plot, then an unnamed standalone one.
- **The plot's rows are read for an opacity or a symbol legend only when the file holds a legend on that channel that could be the plot's**, so a page without one reads nothing for it on each composition.

## A legend that names a selection

A legend with `as: $name` publishes to that selection, whether it stands alone or sits in a plot's list, on any of the three channels. The name can be a selection of any kind that `params:` declares, or one it does not declare, which the legend makes by naming it as an interaction does (`docs/chart-interactions.md`).

- **The column.** The clause compares the column the legend's plot draws on the legend's channel: the first mark's plain column on `fill` or `stroke` for colour, on `opacity`, `fillOpacity` or `strokeOpacity` for opacity, and on `symbol` for symbol. A value written out (`stroke: '#ccc'`, `symbol: star`, a number), one bound to a `$param`, and one worked out in SQL or by an aggregate are not columns, so a mark with nothing else, such as a frame drawn first, is passed over.
- **Under whose name.** The clause is held under the legend's own path in the file (`contributor.rs`), and that name spares nothing. So every mark that filters by the selection follows the legend, a mark of the legend's own plot included, under a crossfilter as under any other kind. A plot whose marks do not filter by the selection stays whole, as the left plot of `examples/legend-select.yaml` does. What a legend holds is drawn on the legend alone: where the plot shows the legend's column on an axis too, the clause draws no band there, and the plot's own brush on that axis keeps its band.
- **A click on a row** of a list of colours or of shapes chooses that name alone. Shift or Command adds a name or takes one away. A plain click on the one name chosen clears the clause. A click on the legend's name, or between its rows, does nothing.
- **A drag along a ramp** publishes the range between the values under its two ends, read back through the ramp's own scale, logarithmic and diverging included. It publishes on release, as a brush on a plot does. Until then the span is drawn over the ramp in the ink of a brush on a plot, and it stays drawn while the selection holds the range. A click on the ramp off the range clears it. A click on the range, or on a ramp with no range, does nothing.
- **A range that leaves a plot no rows leaves its legends where they were.** A plot its selection leaves with no rows is drawn from its rows without the selection (`docs/charts-and-dashboards.md`), and its opacity and symbol legends are read from those rows too, with the names they had. So a brush between two values on the ramp of a plot whose every layer it filters keeps the ramp, with the span on it to click off. A plot with a layer that still has rows is drawn from that layer, its legends included: an opacity legend whose column is on the emptied layer alone, on a plot with no `opacityDomain`, is left out until the selection is cleared, by **Clear selection** or from another view, and a symbol legend lists the values its column has in the rows of the first layer still drawn that holds it.
- **A stepped legend takes neither a click nor a brush**, as in Mosaic.
- **The rows not chosen dim** to a fifth of their ink (`UNCHOSEN_OPACITY`) while the selection holds names. Nothing dims with nothing held, or with a range held.
- **What is chosen is read from the clause, not kept by the legend.** Each time the page is composed, the legend reads what its selection holds of its column (`LegendHeld::of`): its own clause, or under `select: single` whichever clause stands. So whatever clears the clause, the legend, **Clear selection** or another view, also undims the rows and takes the range off the ramp. Every surface that draws the legend reads the same record (`Composed::legend_acts`).
- **How a value is written.** A name is published as text, which DuckDB reads as the column's own type, so a symbol legend over a column of numbers matches by the label its row wears. A legend over a column of dates or times is drawn in microseconds and publishes times. The legend learns which from the type a mark of its plot returns for the column, once for each legend, and again each time the file is loaded again in place, since the legend at the same place may then read another column or another table.
- **A range reaches the ramp's ends.** Each end of a brushed range is cut outward to a digit the ramp can tell apart, the low end down and the high end up, and a range that reaches an end of the ramp is no tighter than the ramp's own end there. So a drag over the whole ramp keeps the rows at both ends. A ramp that a pane or a band shows part of is still read along its whole length. A drag whose two ends stand at one place covers no range and publishes nothing.
- **Only the chart pane takes the pointer.** It records the legends it drew, each cut at what the pane shows, and reads a press against that record, so a row the pane hides takes no click. A click on a legend is no click on its plot: what the plot's own interactions hold is left as it was. Where the window draws the shelf band, a click in the band a chart's colour legend stands in opens the Inspector's Change section for that legend (`docs/inspector.md`), wherever in the band it lands, so over an opacity or a symbol legend stacked under it too; a press on a row or a ramp of a legend that names a selection is the selection's and opens nothing, and a click on the rest of such a legend, its name or the room between its rows, opens the section as on any other legend.

### A plot with no marks: the placeholder column

A legend in a plot with no marks has no column to compare. When the plot sets the domain the legend shows, the legend publishes on the column name `value` (`LEGEND_PLACEHOLDER_COLUMN`), with no warning: a click on `foo` publishes `"value" IN ('foo')`, which is the clause Mosaic publishes for the same file. Such a legend is left out of the check that a filtered mark's table holds the column, since no table is asked to hold a placeholder. A plot with no marks that sets no domain for the channel binds nothing and says nothing.

## Names pinned under `colorDomain: Fixed`

A legend that filters its own plot would otherwise lose the rows it has not chosen, because a colour of names is read from the rows on screen.

- **`colorDomain: Fixed`** holds the names and their order from the plot's first composition, on whichever of fill and stroke carries the colour scale. A later scale of names on that channel lists them all again in that order, so each keeps its colour and its row while a filter takes its rows away. A name the first composition did not hold follows the pinned ones when rows bring it.
- **An explicit `colorDomain` list** stands as written.
- **With neither**, the legend lists the names now drawn, as Mosaic's does, so a plot filtered by its own legend is left with the one name it chose.
- **When the pin clears.** It is kept and dropped with the pin on a colour's ends: a pan or a zoom leaves it, and a rebuilt dashboard starts without it. Setting `fixed` on the chart shelf's domain row rebuilds the dashboard, which drops any held selection, so the pin is taken from the unfiltered rows.
- **A number column's two ends are pinned beside the names**, on the fill and on the stroke, each of which has a scale of its own (DEV-0016).

## The colour scale's settings

A plot's `color` settings are read by `read_ramp_settings` (`brightfield-spec/src/layout/ramp_settings.rs`) and put on the plot's one colour scale by `apply_ramp_settings` (`brightfield-render/src/scale/ramp.rs`), after the marks have built it, so the marks and the legend always move together. A plot that writes none of them keeps the plain scale it had. They are applied in Observable Plot's order: reversed, carried to zero or made even about the pivot, then rounded.

- **`colorScale: pow`, `sqrt` and `symlog`**, and `diverging-pow`, `diverging-sqrt`, `diverging-log` and `diverging-symlog`, bend the ramp. `colorExponent`, `colorConstant` and `colorBase` set the curve, and each is noted on a scale of another kind.
- **A logarithm has no place for zero or below.** A `colorPivot` or `colorDomain` that reaches it on `log` or `diverging-log` is noted and the rows' own numbers stand in, and so is the scale itself over a column with no value above zero. `rDomain` and `opacityScale: log` are noted in the same way. A `colorBase` below one is its inverse, as on an axis, and a base so close to one that it has more than ten powers between the ends has a few of them named.
- **`colorZero` and `colorNice`** move the scale's ends. `colorNice` takes `true` or a count of steps. On a diverging scale `true` asks for one step, as it does in Mosaic, which often leaves the ends alone; a count such as `10` rounds them as on any other scale.
- **`colorSymmetric: true`** makes the ends of a diverging scale even about its pivot, also when `colorDomain` wrote them. Without it a written domain is drawn as written (DEV-0010), and `false` leaves the rows' own ends.
- **`colorInterpolate`** is the space (`rgb`, `hsl`, `hcl` or `lab`) the colours of a `colorRange` are mixed in.
- **`colorClamp: false`** lets a value past the ends of a `colorRange` go on past its colours. Without it each value past an end wears that end's colour (DEV-0036).
- **`colorPercent`** writes the legend's values times a hundred, with a percent sign in its title, and reads `colorDomain`, `colorPivot` and `colorConstant` as percentages. The chart shelf's pivot and domain rows show and write percentages with it.
- **`colorTickFormat`** writes the legend's values.
- **A setting with nothing to act on is noted** (`pipeline/ramp_notes.rs`): on a colour of names, on steps, on a chart with no colour column, and on a cell, a raster or a heatmap, which draw a straight ramp of their own.

## The opacity scale

Marks and the opacity legend read one scale, built in `brightfield-render/src/opacity.rs` as a ramp of one ink whose alpha is the opacity. A value on the legend's ramp is as solid as a mark drawn at that value.

- **`opacityDomain`** is two numbers, low first: the values a mark is clear and solid at. A plot that writes it can be drawn from a sample of its rows, since no row's opacity then depends on which rows are drawn; without it a column of opacities refuses a sample. Without it each mark reads the two ends of a column of opacities from its own rows: 0 and 1 when every value lies between them, and otherwise 0, or its least value when that is below zero, and its largest.
- **`opacityRange`** is two numbers or more: the opacities the scale runs between. Without it they run from 0 to 1.
- **`opacityScale: log`** runs along the logarithm. With no `opacityDomain` the ends are the smallest value above zero and the largest, since zero has no logarithm. A `log` scale whose low end is not above zero, or whose two ends are one value, is drawn straight.
- **`opacityScale: quantize`** runs in steps: one for each opacity `opacityRange` lists when it lists more than two, and five spread between its ends otherwise.
- **A plot that writes none of these settings is drawn as before.**
- **`opacityScale: pow`, `sqrt` and `symlog`** bend the scale by `opacityExponent` and `opacityConstant`. Any other name is drawn straight.
- **`opacityZero`, `opacityNice`, `opacityReverse`, `opacityClamp`, `opacityBase` and `opacityPercent`** do to the opacity scale what the `color` form does to the colour scale, and `opacityLabel` and `opacityTickFormat` write its legend's title and values.
- **Three options, one scale.** A column on a mark's `opacity:`, `fillOpacity:` or `strokeOpacity:` is drawn through the one scale, as the three share one opacity scale in Mosaic, and a number written there is the opacity itself. The legend shows the first of the three that holds a column on the first mark that has one.

## Warnings

| When | What the file is told |
|---|---|
| `as:` names a plain value and not a selection (`LegendBindingNonSelection`) | The legend references the value, so clicking it will not filter the chart. |
| The legend's plot has marks and none sets the channel to a plain column, as a colour worked out in SQL (`LegendChannelMissing`) | Clicking the colour, opacity or symbol legend selects nothing, because no mark of its chart sets that channel to a column. |
| A colour has more names than the palette has colours (`ColoursRepeat`) | The last names are grouped as "Other". Not raised when the plot writes its own `colorRange`. |

A legend with `as:` and no `for:`, in a file where no plot draws a plain column on its channel, reads the file's one plot that has marks and gets the second warning, as the same legend with `for:` or inside the plot does. With several such plots it says nothing.

`crates/brightfield-spec/tests/interactions_corpus.rs` walks every published Mosaic example and fails on a warning that says an interaction, an input or a legend does nothing, unless the warning is on its short list. The legend entry there is the wind map, whose colour is worked out in SQL.

## Where it differs from Mosaic

- **A legend over a channel that is no plain column selects nothing** and says so. Mosaic's published wind map has such a legend, and there it selects.
- **"Other".** Names past the palette's seventh share one row that takes no click (DEV-0004).
- **Where a legend stands.** A plot's legend is drawn in the band at the plot's right or under the plot, never over the data area. A standalone legend for a plot with marks is drawn there too, and not in the box the layout keeps where it is written.

`DEVIATIONS.md` holds the numbered one, and DEV-0016 says what `colorDomain: Fixed` pins. The comparison with Mosaic's own output (`docs/mosaic-side-by-side.md`) clicks and brushes each published legend and compares the rows every view is left with. It cannot compare the scale of a plot with no marks, because Brightfield draws such a plot's legends from its keys and makes no scale.

## Design rulings

- **A legend stays outside the data area.** One drawn in a corner of the plot sits on whatever marks are there. The plot gives up a band of its own box, so "no legend overlaps data" holds by construction and a test can hold it over every example.
- **A legend spares nothing.** A click on a legend's row is a request to see that name, and the plot the legend describes is the first place a reader looks for it. It is also what Mosaic publishes, so the same file filters the same views.
- **Any selection, declared or not.** Naming a selection makes it, for a legend as for an interaction, and a legend is not held to a crossfilter. A published file that never declares its selection, or declares it `single`, works as written.
- **What is chosen lives in the selection.** A legend that kept its own list of chosen names would disagree with the chart whenever something else cleared the clause. Reading the clause on each composition leaves one record.
- **The names are pinned only when the file asks.** Pinning always would differ from Mosaic for every filtered legend. `colorDomain: Fixed` is the file's own way of saying the colour does not follow the rows, and a legend that filters its own plot is the case that needs it.
- **Marks and the opacity legend share one scale.** A legend built from the plot's keys beside marks that ignored them showed a value as solid where its mark was faint. One scale, built in one place, cannot disagree with itself.
- **The placeholder column is Mosaic's.** A plot with no marks has no column, and publishing the clause Mosaic publishes keeps a file that filters by it portable.
- **The "Other" row takes no click.** It stands for several names and so names no one value to publish.
- **A stepped legend takes no click and no brush**, because Mosaic's takes neither.
- **Rows are read for a legend only when one could be drawn.** Listing a column's different values on every composition, for a page with no symbol legend, was work thrown away.
- **Marks and the symbol legend share one scale.** Both read `symbolDomain`, `symbolRange` and the filled or outlined choice (`mark_is_filled`), so the legend and the marks cannot disagree on which shape a name wears.
- **Not offered in the window.** The chart shelf, the ribbon and the palette offer no opacity or symbol legend and no `as:`. A file declares them, as it declares an interaction (`docs/chart-interactions.md`).
