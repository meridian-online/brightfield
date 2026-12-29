### Added

- Charts written in Mosaic files can now draw `tickX`, `tickY`, `link`, `arrow`, `frame`, `cellX` and `cellY` marks.
- Bars, rects, cells, frames, ticks, rules and arrows accept per-side insets (`insetTop`, `insetRight`, `insetBottom`, `insetLeft`, and `insetStart`/`insetEnd` on arrows).
- Bars, rects, cells and frames accept rounded corner radii (`rx` and `ry`).
- `frame` accepts `anchor` (`top`, `right`, `bottom`, `left`) to draw a single edge of the plot frame, and draws outside the plot clip so its line is not cut in half.
- `arrow` accepts `bend`, `sweep`, `headAngle` and `headLength`; `link` accepts `curve`, `tension` and markers.
