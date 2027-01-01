# Density marks

How `raster`, `heatmap`, `contour`, `density`, `densityX`, `densityY` and `hexbin` count their rows, and what their options do.

## Two grids

A `raster`, `heatmap`, `contour` or `density` whose file says nothing of its cells counts its rows into a hundred cells across and up, and a smoothed one picks its own bandwidth from the spread of the rows. That is a good picture at any size, and its query can be answered from a pre-computed summary.

A file that writes any of `bandwidth`, `pixelSize`, `pad`, `width`, `height` or `interpolate`, or that splits the mark by a column on `fill` or `stroke`, or that sums a column on a heatmap's `fill`, gets Mosaic's grid. `density_in_pixels` in `crates/brightfield-spec/src/layout/density.rs` decides, and both the query and the renderer ask it or read its result, so a mark is never counted one way and drawn the other. What the file leaves out takes Mosaic's default for that mark:

| Mark | `bandwidth` | `pixelSize` | `pad` | `interpolate` |
|---|---|---|---|---|
| `raster` | 0 | 1 | 1 | `none` |
| `heatmap`, `contour` | 20 | 2 | 1 | `linear` |
| `density` | 20 | 2 | 0 | `linear` |

- **`bandwidth`** is the spread of the smoothing in pixels of the plot. 0 is none.
- **`width` and `height`** are numbers of cells, and take the place of `pixelSize` on their axis. No side has more than 4,096.
- **`interpolate`** is `none`, `linear` (each row shared among the four nearest cells), or `nearest`, `barycentric` and `random-walk`, which fill the cells that hold no rows from the ones that do. `random-walk` is seeded, so a chart draws the same each time.

`crates/brightfield-engine/tests/pixel_grid.rs` holds the cells to those Mosaic's own SQL returns. The grid is the query of `denseLine` and `rasterTile` (`docs/specialist-marks.md`), counted from the low end of each axis. The cells are sized over the plot inside its written margins (`marginLeft` and the like), or the default ones.

## Colours

- **One colour** on a raster's or a heatmap's `fill` is as solid as its cell is full. On a hexbin each hexagon has it. On a contour it is the colour of the lines.
- **A column** gives each of its values a grid of its own, in the colour the plot's scale gives it. One picture is drawn over another. A number takes its colour along the plot's ramp. Past a hundred values the later ones share the last one's grid, so a column of measurements loses no row. `colorDomain` and `colorRange` give a split by names its colours, and a split by a number on `stroke` its ramp. A number on `fill` keeps the plot's `colorScheme` over the column's own ends, as the `fill` ramp of every raster and heatmap does.
- **A summary**, such as `{ sum: v }`, colours each cell of a raster, a heatmap or a hexbin by its own rows. A name, such as the one `{ mode: kind }` picks, gives a raster's cell that category's colour. Names cannot be smoothed or worked out between two others, so `bandwidth` and `interpolate` do nothing to them.
- **`fill: density` on a contour** draws bands, each over the one below it and coloured along the ramp from nothing to the highest level. `stroke: density` colours the lines the same way. A band is closed along the plot's edge, and a line is not.
- **A contour's levels** on the pixel grid are even steps from nothing to the greatest density, one fewer than `thresholds`, as in Mosaic.

## Curves

`densityY` takes its values from `x` and rises along y. `densityX` takes them from `y` and rises along x. With no options the curve fills the plot, whatever it holds. Writing `bandwidth`, `normalize`, `stack`, `offset`, `type` or one of the shape options below, or splitting it by a column, draws Mosaic's curve (`mark/density_curve.rs`):

- **The rows are counted into 1,024 cells** (or the `bins` written), even on the axis as it is drawn, and smoothed by `bandwidth` pixels, 20 by default.
- **The height** is rows for each unit of the axis, a share of the curve's own rows with `normalize: sum` or `true`, or a share of its own peak with `normalize: max`.
- **The curves of a split** each stand on the axis, and stand on one another with `stack: true`. `offset` acts on a stack alone.
- **On a log axis** each place is drawn where its rows are. Mosaic spaces the smoothed places evenly in the data, which moves the peak of a curve on a log axis.

## Shapes

The curve is split by what its `fill`, its `stroke` and its `z` name, and a `z` adds no colour. It takes the options of the shape its `type` names: `curve` and `tension` on an area or a line, `marker` and its three places on a line, `symbol`, `r` and `rotate` on dots, each one value for them all, and `order` on areas that stack, by a column that splits them. One the shape passes over is named in a note (`idle_curve_options`).

`type` is `dot`, `circle`, `hexagon` or `cell` on a `density`, `dot`, `circle` or `hexagon` on a `hexbin`, and an area, a line or dots on a `densityX` or `densityY`. Mosaic also takes `text` there. No label is drawn for it here, and the file's author is told the option was not used.

## Not done

- The hexagons of a `hexbin` are laid out over the default margins, whatever margins the plot writes.
- A plot drawn with room for axis titles is a little narrower than the one the cells are counted for, so a cell can be a little under a pixel.
- None of these marks is split by `fx` or `fy` (`docs/small-multiples.md`).
