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
- **`width` and `height`** are numbers of cells, and take the place of `pixelSize` on their axis. No side has more than 4,096. `pixelSize` beside both of them does nothing, and neither do `bins` and `thresholds` on a grid sized in pixels (a contour's `thresholds` still counts its levels). A note says so of each.
- **`interpolate`** is `none`, `linear` (each row shared among the four nearest cells), or `nearest`, `barycentric` and `random-walk`, which fill the cells that hold no rows from the ones that do. `random-walk` is seeded, so a chart draws the same each time. Each cell that holds rows stands at its middle, where Mosaic places it at its corner.

An option with a value it does not take (`interpolate: cubic`, `pixelSize: '3'`, a negative `bandwidth`) is named in a note and read as if it were not written, whether the file writes the value or a `$param` holds it. An `interpolate` of `null` keeps the mark's own way, with no note, and still asks for the grid sized in pixels as any of these options does. `density_option_takes` in `layout/density_option.rs` is the one judge: the parser, the query and the renderer all ask it. `denseLine` and `rasterTile` are older than it and read odd values as they always have: a `pixelSize`, `width` or `height` of 0 or less is one cell, a negative `pad` is used, `normalize: 0` is off, and each end of a `rasterTile`'s `origin` is read on its own (`tests/tiled_odd_values.rs` in `brightfield-engine`). No note says they are not used. Two readings of a `$param` have changed. An `origin` whose ends are all infinite or NaN is read as 0, where it once left the chart blank. A value that is no number or switch, such as a word or a list, leaves the mark's default for the other options here, where it once failed the chart. A `$param` `origin` that holds a number beside a word, an infinity or a NaN, such as `[5, x]` or `[3, .inf]`, is named in a note, and still fails the chart, since DuckDB makes no such list. An option that the others leave with nothing to do is named too (`idle_density_options`).

`crates/brightfield-engine/tests/pixel_grid.rs` holds the cells to those Mosaic's own SQL returns. The grid is the query of `denseLine` and `rasterTile` (`docs/specialist-marks.md`), counted from the low end of each axis. On a log axis the ends are those of the rows above zero, ends written at zero or below are left and named in a note, as the axis leaves them, and a brushed range that starts there starts at the least value above zero. Over dates the cells are even in time whatever scale the plot names, as the axis is. `denseLine` and `rasterTile` are older than both rules: an end at zero or below leaves them with nothing to draw, and they cut dates on the curve of the scale. The cells are sized over the plot inside its written margins (`marginLeft` and the like), or the default ones.

## Colours

- **One colour** on a raster's or a heatmap's `fill` is as solid as its cell is full. On a hexbin each hexagon has it. On a contour it is the colour of the lines.
- **A column** gives each of its values a grid of its own, in the colour the plot's scale gives it. One picture is drawn over another. The rows with no value are a group too, in the grey other marks give no value; a `denseLine` and a `rasterTile`, which are older, keep the colour they gave them. A number takes its colour along the plot's ramp. The number of values drawn apart is limited (see Limits). `colorDomain` and `colorRange` give a split by names its colours, and a split by a number on `stroke` its ramp. A number on `fill` keeps the plot's `colorScheme` over the column's own ends, as the `fill` ramp of every raster and heatmap does, and a note says the two keys were not used.
- **A summary**, such as `{ sum: v }`, colours each cell of a raster, a heatmap or a hexbin by its own rows. A name, such as the one `{ mode: kind }` picks, gives a raster's cell that category's colour. Names cannot be smoothed or worked out between two others, so `bandwidth` and `interpolate` do nothing to them, and a note says so. A time and a category of an enum are names as well.
- **`fill: density` on a contour** draws bands, each over the one below it and coloured along the ramp from nothing to the highest level. `stroke: density` colours the lines the same way. A band is closed along the plot's edge, and a line is not.
- **A contour's levels** on the pixel grid are even steps from nothing to the greatest density, one fewer than `thresholds`, as in Mosaic.

## Limits

`mark/grid_groups.rs` holds the limits, which apply to curves as well:

- **A hundred values** have a grid or a curve of their own. A column with more is one of measurements. `denseLine` and `rasterTile` are older than this limit and do not have it, and they do not split by a column of times either.
- **33,554,432 cells** between the grids of one mark, which is two grids of the largest size, or a hundred on a plot of 640 by 500 pixels at a pixel to a cell. A raster of 2,000 by 1,200 pixels at a pixel to a cell draws 13 values apart. This one holds for `denseLine` and `rasterTile` too.
- **268,435,456 steps** between the curves of one mark, a step being one place of a curve weighing one pixel near it that holds rows of that curve. A hundred curves of the usual 1,024 places always fit.

The values past a limit are added together and drawn as the last one, so no row is lost, and a note says how many were drawn on their own. Smoothing wider than 32 cells is worked out on cells gathered into larger ones (`mark/grid_smooth.rs`), so a wide `bandwidth` takes no longer than a narrow one; the result is the exact one to within one of 256 shades. `denseLine` and `rasterTile` keep the exact sum. The grids a ramp or a contour's levels are fitted to are kept for the drawing (`HeldGrids`), and so are the curves an axis is fitted to (`HeldCurves`), so each is worked out once for a chart that is not split into small ones. The values that share a curve are counted together at each pixel first, so that curve takes no more steps than another.

## Curves

`densityY` takes its values from `x` and rises along y. `densityX` takes them from `y` and rises along x. With no options the curve fills the plot, whatever it holds. Writing `bandwidth`, `normalize`, `stack`, `offset`, `type` or one of the shape options below, or splitting it by a column, draws Mosaic's curve (`mark/density_curve.rs`):

- **The rows are counted into 1,024 cells** (or the `bins` written), even on the axis as it is drawn, and smoothed by `bandwidth` pixels, 20 by default.
- **The height** is rows for each unit of the axis, a share of the curve's own rows with `normalize: sum` or `true`, or a share of its own peak with `normalize: max`.
- **The curves of a split** each stand on the axis, and stand on one another with `stack: true`. `offset` acts on a stack alone, and a note says so where there is none.
- **On a log axis** each place is drawn where its rows are. Mosaic spaces the smoothed places evenly in the data, which moves the peak of a curve on a log axis.

## Shapes

The curve is split by what its `fill`, its `stroke` and its `z` name, and a `z` adds no colour. The column the curve is over does not split it: each of its values would be a curve of its own. It takes the options of the shape its `type` names: `curve` and `tension` on an area or a line, `marker` and its three places on a line, `symbol`, `r` and `rotate` on dots, each one value for them all, and `order` on areas that stack, by a column that splits them. One the shape passes over is named in a note (`idle_density_options`).

`type` is `dot`, `circle`, `hexagon` or `cell` on a `density`, `dot`, `circle` or `hexagon` on a `hexbin`, and an area, a line or dots on a `densityX` or `densityY`. Mosaic also takes `text` there. No label is drawn for it here, and the file's author is told the option was not used.

The dots of a `density` and the shapes of a `hexbin` take `r`, `rotate` and `symbol`. `r: density` on a `density` sizes each dot by its own cell, on the plot's radius scale, which it shares with the dots of any other layer, and a hexbin's `r` may count or sum up its rows. A column on any of them, or on `z`, splits the mark as a column on `fill` does. The column is one the file names itself: one a `$param` holds is named in a note. `symbol` is read on `type: dot` alone, since `circle` and `hexagon` name their own shape.

## Hiding, ordering and picking

`filter`, `sort`, `reverse` and `select` act on what the mark works out, and not on the rows it reads (`mark/grid_order.rs`):

- **`filter`** splits the mark, and the groups it does not hold for are left out. Heights, colours, sizes and a contour's levels are still fitted to all of them, as in Mosaic. The height of a stack is the exception there and here: Observable Plot filters and picks before it stacks, so the axis of curves with `stack: true` is fitted to the ones left.
- **`sort`** is by `x`, `y`, `density` (`value` on a contour) or a column the mark is split by, and decides what is drawn on top. A contour has no one place on x or y, so a note names a sort by either, or by the column either reads. A note also names one by any other column, which fails the whole chart in Mosaic.
- **`select`** keeps one point, or one outline, of each group. A contour has no one place on x or y, so it takes `first` and `last` only.

## Not done

- The hexagons of a `hexbin` are laid out over the default margins, whatever margins the plot writes.
- A plot drawn with room for axis titles is a little narrower than the one the cells are counted for, so a cell can be a little under a pixel.
- None of these marks is split by `fx` or `fy` (`docs/small-multiples.md`).
