### Fixed

- A regression line with a named colour, such as `stroke: steelblue`, is drawn. It was left out with an error about a missing column.
- A colour legend filters by its plot's colour column when the plot's first mark is a frame or another mark in one written colour.
- A chart that reads its table through a parameter, as `data: { from: $data }`, draws that table, and draws the other one when the parameter changes.
- A raster, heatmap or contour over a date or time column is drawn, on a time axis.
