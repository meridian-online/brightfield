### Added

- A chart file can declare pan and zoom on its plots with `pan`, `panX`, `panY`, `panZoom`, `panZoomX` and `panZoomY`, naming axis selections (`x`, `y`) and column overrides (`xfield`, `yfield`).
- Plots that share an axis selection move together when a pan or zoom settles, and views filtered by that selection narrow to the visible range.
- **Reset view** clears pan and zoom axis selections and returns every linked plot to full extent.

### Changed

- On a plot that declares pan or zoom without a brush, a plain drag pans it; beside a brush, plain drag brushes and secondary drag pans.
- A plot that declares pan without zoom ignores wheel scroll, and a single-axis pan or zoom moves only that axis while holding the other axis steady.
