### Added

- Charts written by hand can set more of their x and y axes: `xScale: pow` and `xScale: sqrt` with `xExponent`, a log axis's `xBase`, a symlog axis's `xConstant`, `xPercent`, `xRange`, `xClamp` and `xRound`, and the `y` form of each.
- The gaps between bars follow `xPadding`, `xPaddingInner`, `xPaddingOuter` and `xAlign`, the `y` form of each, and `padding` and `align` for the whole chart.
- Charts written by hand can place their x and y axes: `xAxis` puts one at the top, the bottom, both sides or nowhere, `xTickSize`, `xTickPadding`, `xTickRotate` and `xTickSpacing` set its ticks, `xLine` its line, and `xLabelAnchor`, `xLabelArrow` and `xLabelOffset` its label, with the `y` form of each and `axis` for both. `xTicks` also takes a list of values.
- `aspectRatio` draws a unit of x and a unit of y to scale, `margins` sets the four margins in one place, `clip` says whether marks are held inside the frame or a globe's outline, and `xyDomain: Fixed` holds both axes still as a chart is filtered.
- A chart that sets one of these where it cannot act, such as `xBase` on a linear axis, is told so.

### Fixed

- `xAxis: null` and `yAxis: null` hide the axis.
- Panning and zooming move a log or symlog axis, and keep the value under the pointer in place.
