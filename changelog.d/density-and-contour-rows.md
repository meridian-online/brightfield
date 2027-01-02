### Added

- `filter`, `sort`, `reverse` and `select` now work on `density`, `densityX`, `densityY` and `contour` marks, and `r`, `rotate` and `symbol` size, turn and shape the dots of a `density` and a `hexbin`. `r: density` sizes each dot by how dense its place is.
- `fillOpacity` beside a `fill` on a line or a link fills the shape the line makes.
- A `geo` mark draws points as well as shapes, as large as its `r`.
- The names of small charts, and the lines along them, can have a `title`, a `tip` and `channels`.

### Fixed

- `fill: none` on a line, or another mark drawn as lines, no longer hides it.
- A note now says when a `fill` on a line is not used: beside a `stroke`, or naming a column, with no `fillOpacity`.
