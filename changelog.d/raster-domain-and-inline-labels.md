### Added

- Marks can now carry inline row arrays directly under their own `data:` key, and `text` marks support `frameAnchor` to position labels against the plot frame when `x` or `y` is absent.

### Fixed

- Raster, heatmap, contour, and density marks now bin numeric axes within the plot's explicit `xDomain` and `yDomain` and exclude out-of-domain rows rather than spreading over the full table extent.
