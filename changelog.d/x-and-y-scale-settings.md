### Added

- Charts written by hand can set more of their x and y axes: `xScale: pow` and `xScale: sqrt` with `xExponent`, a log axis's `xBase`, a symlog axis's `xConstant`, `xPercent`, `xRange`, `xClamp` and `xRound`, and the `y` form of each. On an axis in percent, a list of ticks or an axis mark's `interval` is in percent too.
- The gaps between bars follow `xPadding`, `xPaddingInner`, `xPaddingOuter` and `xAlign`, the `y` form of each, and `padding` and `align` for the whole chart.
- Charts written by hand can place their x and y axes: `xAxis` puts one at the top, the bottom, both sides or nowhere, `xTickSize`, `xTickPadding`, `xTickRotate` and `xTickSpacing` set its ticks, `xLine` its line, and `xLabelAnchor`, `xLabelArrow` and `xLabelOffset` its label, with the `y` form of each and `axis` for both. `xTicks` also takes a list of values.
- `aspectRatio` draws a unit of x and a unit of y to scale, `margins` sets the four margins in one place, `clip` says whether marks are held inside the frame or a globe's outline, and `xyDomain: Fixed` holds both axes still as a chart is filtered.
- Small charts can be placed and named by hand: `fxDomain` lists the columns or, as `Fixed`, keeps them as a chart is filtered, `fxReverse` turns them round, `fxPadding`, `fxAlign`, `fxRange` and `fxInset` space them, `fxAxis`, `fxTickRotate`, `fxLabel` and the other `fx` axis settings set their names, with the `fy` form of each, and `facetMargin`, `facetGrid` and `facetLabel` for both.
- `facetAnchor` chooses which small charts a mark is drawn in, `fx` and `fy` split a regression with a fit for each, and on a `frame` they name the small chart it goes round.
- Axis and grid marks over a table keep the rows `filter` and `select` ask for, take their ticks' words from `text`, and can be split by `fx` and `fy`. With no table, `interval` puts a tick at each step, and a grid's lines take markers. Over a table, the rows are the ticks whatever `ticks` or `tickSpacing` say.
- A chart that sets one of these where it cannot act, such as `xBase` on a linear axis, is told so.

### Fixed

- `xAxis: null` and `yAxis: null` hide the axis, and `axis: null` the names of small charts too.
- On a log axis whose low end a chart file sets, smaller values are placed past the end. Before, they were drawn on it.
- In small charts, the series of a stack written with `order` or `offset` keep one order in all of them. Before, each small chart worked out its own, and a stream could run past its axis.
- Panning and zooming move a log or symlog axis, and keep the value under the pointer in place.
