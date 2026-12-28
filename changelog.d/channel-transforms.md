### Added

- Any channel of a chart file can hold a SQL expression, such as
  `x: { sql: '"category"."name"' }`, or a transform from the Mosaic spec: every
  aggregate, moving averages and ranks, date parts, centroids and bins by month,
  day or hour. Brushing, hovering and filtering work over them.
- The first chart that uses a sketch transform, such as `hllSketch`, downloads
  DuckDB's `datasketches` extension from its publisher, Query.Farm. The Mac App
  Store edition cannot, and says so.
- A raster or hexbin can colour its cells by a measure of a column, such as
  `fill: { avg: price }`, as well as by a count of rows.
- A selection's `empty`, `cross` and `include` settings are used.

### Changed

- A chart that uses a transform Brightfield left blank before is now drawn.
- A histogram split by any channel, such as `stroke`, stacks its segments instead
  of drawing them over one another, as one split by `fill` already did.
