### Added

- Charts written by hand can set more of their x and y axes: `xScale: pow` and `xScale: sqrt` with `xExponent`, a log axis's `xBase`, a symlog axis's `xConstant`, `xPercent`, `xRange`, `xClamp` and `xRound`, and the `y` form of each.
- The gaps between bars follow `xPadding`, `xPaddingInner`, `xPaddingOuter` and `xAlign`, the `y` form of each, and `padding` and `align` for the whole chart.
- A chart that sets one of these where it cannot act, such as `xBase` on a linear axis, is told so.

### Fixed

- Panning and zooming move a log or symlog axis, and keep the value under the pointer in place.
