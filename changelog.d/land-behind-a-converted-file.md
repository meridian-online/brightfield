### Fixed

- A file of places with a column Brightfield tries to convert as it opens, such as numbers with `\N` for a missing value, now opens with the land drawn behind its points instead of a "Could not load data for this chart" notice.
- If the land cannot be loaded when you open a file of places, the points are drawn without it and no notice covers the chart.
