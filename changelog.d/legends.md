### Added

- A chart's file can show an opacity legend (`legend: opacity`) and a symbol legend (`legend: symbol`) beside the colour legend. A plot's legends stack in the band at its right, and a plot written with legends and no marks shows the scales it sets the domains of.
- A legend that names a selection with `as:` can be clicked and brushed. A click on a row chooses that name, Shift or Command adds one or takes it away, and the rows not chosen dim. A drag along a ramp chooses the range under it. Every chart that filters by the selection follows, the legend's own chart included.
- Under `colorDomain: Fixed` a colour legend keeps listing every name while a filter hides some of them, each in its own colour.

### Changed

- A plot's `opacityDomain`, `opacityRange` and `opacityScale` now set how solid its marks are drawn, and the opacity legend shows the same scale.
- A legend honours its own `label`, `columns`, `width`, `height`, `tickSize` and margins.
