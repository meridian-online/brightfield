# Small multiples

A chart is split into a grid of small charts when its marks name `fx` (across) or `fy` (down), Mosaic's own keys. This doc says how a split is read, queried, drawn and refused, and why. Read it before changing `layout/facet.rs`, `facet.rs`, `scene/facet.rs`, a lowering's group keys, or anything that reads a pointer back through a plot's scales.

## What a file says

- **`fx: region`** on a mark draws a panel for each value of `region`, side by side. `fy` stacks them, and both together make a grid.
- **A mark with neither key is drawn whole in every panel**, and so is one with `facet: null` or `facet: false`. That is how a grey copy of all the rows is put behind each panel's own.
- **`facetAnchor`** on a mark says which panels it is drawn in, whether it is split or not: an edge of the grid (`top`), a corner (`top-left`), the panels with rows that have the grid's end or an empty panel beside them (`top-empty`), the `empty` panels, or, for `null`, every panel with rows. `FacetAnchor::takes` (`layout/facet.rs`) is the one reading of it. On a chart that is not split it is named in a note.
- **A `frame` has no rows, so its `fx` and `fy` are values**: `{ mark: frame, fx: west }` outlines the panel of `west`. It is matched by how it is spelt, so `fx: 1` finds the panel of the text `1`. A value no row has is a panel of its own.
- **An axis or grid mark over a table can be split too.** `axisX` with `fx` then has each panel's own ticks, under the lowest panel with rows in each column unless `facetAnchor` says otherwise. On `axisFx` and `gridFx` the `fx` column holds the names to draw. The rows a mark's `filter` or `select` leaves out still count when the empty panels are worked out, as they do in Observable Plot.
- **x and y are shared.** Mosaic has no key that frees them, so none is offered.
- `examples/small-multiples.yaml` is a split scatter over its unsplit copy.

A plot's own settings place and name its small charts. `read_facet_settings` (`layout/facet_settings.rs`) reads them all, each `fx` key below with its `fy` form:

- **Which panels, and in what order.** `fxDomain` lists the values that have a panel, in that order, or is `Fixed` and holds the panels of the first draw. `fxReverse` turns the order round, and so does an `fxRange` written from right to left. A listed or held panel stays when no row is left in it, and rows of any other value are not drawn.
- **Where they stand.** `fxRange` and `fxInset` (with `fxInsetLeft` and `fxInsetRight`, `fyInsetTop` and `fyInsetBottom`) say what they run between. `fxPadding`, `fxPaddingInner`, `fxPaddingOuter`, `fxAlign` and `fxRound` space them as Observable Plot does, and `padding` and `align` stand for both sides. A plot that writes none of those keeps Brightfield's own gaps, so its picture does not move. An inset or a range is held on the chart. One that leaves less room than the least panel, or a padding that does, is not used and is named in a note (`Refused` in `facet/spacing.rs`). `fxAlign` and `fxRound` go with the padding and are named with it.
- **Their names.** `fxAxis` puts them on a side, both or neither. `fxTicks`, `fxTickFormat` and `fxTickSpacing` choose and spell them, `fxTickSize`, `fxTickPadding` and `fxTickRotate` move them, `fxLabel` (or `facetLabel` for both) titles them with `fxLabelAnchor` and `fxLabelOffset`, and `fxGrid` (or `facetGrid`) draws a line through the middle of each column. An `axisFx` mark draws the names instead, unless the plot writes `fxAxis`. The lines of `fxGrid` then still follow the plot's own `fxTicks` and `fxTickSpacing`.
- **Their margins.** `facetMargin` and its four sides are the least room round the panels.
- A setting with nothing to act on, such as `fyLabel` on a chart split only by `fx`, is named in a note. `fxLine` draws nothing in Observable Plot either, and the note says so.

## Which plots split

`MarkFacets` holds the columns one mark is split by, and `resolve_mark_facets` is the one reading of them: the SQL, the drawing and the notes all ask it.

- Dot, line, area, bar, cell, rect, rule, tick, link, arrow, error bar, text, waffle, hexagon, vector, spike, Voronoi, Delaunay, hull and regression marks are split, a regression with a fit for each panel. `mark_kind_splits` is the list. The density family, `contour`, `denseLine` and `rasterTile` compute over all their rows at once, so they are drawn whole, as an `image` is, and their `fx` or `fy` is named as not supported yet. A `raster` or a `heatmap` is drawn whole too, and its note says the setting acts on rows the mark does not draw (DEV-0040).
- A mark split by a column its data does not have draws nothing, and a note names the column. Drawn whole, a misspelt name would read as a mark left out of the split. The hover readout and the named regions skip it too.
- A plot with a map projection, or a `geo`, `hexbin` or `hexgrid` mark, is not split, and the keys are named.

## The query

An aggregating mark groups by its split columns too, so each panel has totals of its own, and a stack starts again in each panel. Where the series of a stack are put in order by a file, or their baseline is moved (`offset`), the order is worked out once over the whole mark (`plot_stack_series_rank`), so a series keeps its place from panel to panel. A `sort` with a `limit` ranks bands by their largest value in any panel and keeps that many bands, not that many rows. A sampled plot asks the unsampled rows for every value it is split by, so a value whose rows the sample dropped keeps its panel.

## The drawing

- **`FacetValues` holds the panels and `FacetGrid` the places.** `small_charts` (`scene/axes.rs`) settles the values, the settings and the side the names stand on; `FacetGrid::new` works out each panel's rectangle (`facet/spacing.rs`), and everything drawn or read asks the grid where a panel is.
- **Scales are inferred once, over the first panel's rectangle and every row.** Each layer is drawn in the first panel's pixels, and every other panel is that drawing moved by a translation. The scales are shared by construction, and no mark knows it is in a panel.
- **Axes stand at the left column and under the lowest row**, with one title each, or on the side `xAxis` and `yAxis` name. The values are named above the columns and at the right of the rows, on the other side where the axis has moved to that one, or where `fxAxis` puts them, past any axis there (`facet/names.rs`). The column's own name is not drawn. Names nothing moves are drawn as text (`scene/facet_names.rs`); moved ones, and a title, by the routine an `axisFx` mark is drawn by.
- **Every panel has a hairline outline**, so a combination no row holds reads as empty rather than missing. Rows with no value have a panel named "(no value)", last.
- **Panels that would be too small to read are left out**, and a note says how many of how many fit.

## What is off on a split plot

`ScaleSet::is_split` says the scales place the first panel only. Whatever turns a pointer into data asks it first:

- a brush or click filter is not installed, and a note names it;
- pan and zoom refuse, and say so;
- the hover readout, the committed selection's band and named regions are not drawn.

A filter from another plot narrows a split one. A panel it empties is dropped, unless `fxDomain` holds or lists it. What `Fixed` holds is kept with the plot's other pins, in `PinnedDomains::panels`, and goes when they do. DEV-0021 in `DEVIATIONS.md` lists each difference from Mosaic.

## Not done here

The shelf has no control for splitting a chart: a file says it.
