### Added

- `raster`, `heatmap`, `contour` and `density` marks now follow the cell size, smoothing and interpolation your chart file writes (`pixelSize`, `width`, `height`, `pad`, `bandwidth` and `interpolate`), and can be split by a column on `fill`.
- A heatmap can be one colour or show a sum or average of a column. A raster and a hexbin can be one colour, and `fill: density` draws a contour as filled bands.
- `densityX` and `densityY` curves take `bandwidth`, `normalize`, `stack`, `offset` and `type`, and draw one curve for each value of a column on `fill` or `stroke`.
- `type` draws a `density` mark as circles, hexagons or cells, and a hexbin as circles.

- A note now names an option of a density mark whose value Brightfield does not take, such as `interpolate: cubic`, and says when a mark is split by more values than it can draw apart.

### Changed

- The cells of a `denseLine`, `rasterTile` or `hexagon` mark, and of a raster sized in pixels, are now worked out inside the margins your chart file writes.
