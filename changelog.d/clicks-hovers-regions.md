### Added

- A chart file can pick rows by hover: `nearest`, `nearestX` and `nearestY` choose the row nearest a resting pointer, and let it go when the pointer leaves the plot.
- A chart file can pick rows by dragging a rectangle over the marks with `region`. Drag the rectangle to move it, and click off it to clear.
- `toggle`, `toggleColor` and `toggleZ` choose the clicked mark's own values. Hold Shift or Command to add another or take one away.
- A plot answers every click, brush and hover its file declares, and not only the first.

### Changed

- A click chooses the bar, dot or shape under the pointer. A click on empty space beside a bar now clears the choice, where it used to choose the bar's row.

### Fixed

- A chart filtered by a selection its file never declares under `params` now follows it.
