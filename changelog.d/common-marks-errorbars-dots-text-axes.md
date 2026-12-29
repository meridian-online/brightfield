### Added

- Charts written in Mosaic files can now draw `area`, `dotX`, `dotY`, `circle`, `textX`, `textY`, `errorbarX`, `errorbarY`, `axisX`, `axisY`, `axisFx`, `axisFy`, `gridX`, `gridY`, `gridFx` and `gridFy` marks.
- Areas, rects and rules accept explicit interval bounds (`x1`/`x2` and `y1`/`y2`); areas, bars and rects accept stacking controls (`z`, `order`, `offset`, `reverse`); areas and lines accept `sort`; bars, rects and rules accept `interval`; and `ruleX`/`ruleY` accept markers and draw dataless and inline-array reference lines.
- Dots accept `symbol` (constant shapes and column-mapped symbol scales), `rotate`, `frameAnchor` and `interval`; text marks accept `lineAnchor`, `textAnchor`, `lineHeight`, `lineWidth`, `textOverflow`, `monospace`, `fontWeight`, `fontStyle`, `rotate`, glyph strokes and paint options, as well as dataless and inline-array labels.
- Row-level marks accept row-picking `select` (`first`, `last`, `minX`, `maxX`, `minY`, `maxY`), and regression marks accept `ci`, `precision` and `z` grouping.
