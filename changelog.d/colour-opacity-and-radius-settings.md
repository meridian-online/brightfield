### Added

- Charts written by hand can shape their colour scale: `colorScale` takes `pow`, `sqrt`, `symlog` and the diverging form of each, with `colorExponent`, `colorConstant` and `colorBase`, and `colorNice`, `colorZero`, `colorSymmetric`, `colorClamp` and `colorInterpolate` set its ends and how its colours mix. `colorPercent` and `colorTickFormat` set how its legend writes values.
- The `opacity` form of these shapes the opacity scale, with `opacityReverse`, and `opacityLabel` names its legend. `rScale`, `rNice`, `rZero`, `rClamp`, `rPercent`, `rExponent`, `rConstant` and `rBase` shape the sizes of dots.
- `symbolScale: identity` draws the shapes a column names.
- `projectionInset` and its four sides keep room between a map and the edge of its chart. `projectionDomain` fits a map to an area written as GeoJSON, and `projectionParallels` sets the two parallels of a conic one.
- A chart that sets one of these where it cannot act is told so.
