### Added

- Charts written by hand can set more of how a mark is painted: `fillOpacity`, `strokeOpacity`, `strokeWidth`, `strokeDasharray` and the other line options, `mixBlendMode`, `paintOrder`, `dx` and `dy` now work on every mark Brightfield draws except `text`, where the mark has a fill or a line for them to act on.
- A number column on `stroke` colours the outline of each bar, area, cell, rect, rule, hexagon and shape on the plot's colour scheme, as it does a dot and a line.
- Lines and areas take a `curve`, such as `step` or `catmull-rom`, and can be split into series by `z`. Lines take a `marker` on their points.
- An area split by a column of names is stacked, one series on another.
- A contour's `thresholds` sets how many lines it draws, and a hexgrid's `binWidth` sets the size of its hexagons.

### Changed

- A dot, bar, cell or rect that sets a `stroke` and no `fill` is drawn as an outline, as Mosaic draws it.
- A chart that sets an option its mark does not draw yet, such as `bandwidth`, or `y1` and `y2` on an area, is told so.
- A chart that sets something only a web page can use, such as `ariaLabel` or `href`, has a note that says so.

### Fixed

- A `regressionY` with a colour for its `stroke`, such as `black`, draws. It was read as the name of a column and failed.
- `colorDomain: Fixed` holds the ends of a number column on `stroke` as well as on `fill`.
