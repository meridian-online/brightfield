### Changed

- `densityY` and `densityX` curves now run the way Mosaic draws them: `densityY` takes its values from `x` and its curve rises up the chart, and `densityX` takes them from `y` and rises to the right. They ran the other way round before, so a chart file of yours that writes `densityX` with only `x` is refused until you rename the mark to `densityY`, and the same the other way round.
