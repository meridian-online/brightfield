# Small multiples

A chart is split into a grid of small charts when its marks name `fx` (across) or `fy` (down), Mosaic's own keys. This doc says how a split is read, queried, drawn and refused, and why. Read it before changing `layout/facet.rs`, `facet.rs`, `scene/facet.rs`, a lowering's group keys, or anything that reads a pointer back through a plot's scales.

## What a file says

- **`fx: region`** on a mark draws a panel for each value of `region`, side by side. `fy` stacks them, and both together make a grid.
- **A mark with neither key is drawn whole in every panel**, and so is one with `facet: null` or `facet: false`. That is how a grey copy of all the rows is put behind each panel's own.
- **x and y are shared.** Mosaic has no key that frees them, so none is offered.
- `examples/small-multiples.yaml` is a split scatter over its unsplit copy.

## Which plots split

`MarkFacets` holds the columns one mark is split by, and `resolve_mark_facets` is the one reading of them: the SQL, the drawing and the notes all ask it.

- Dot, line, area, bar, cell, rect, rule and text marks are split. The density family, regression, raster and contour marks compute over all their rows at once, so they are drawn whole and their `fx` or `fy` is named as not supported yet.
- A mark split by a column its data does not have draws nothing, and a note names the column. Drawn whole, a misspelt name would read as a mark left out of the split. The hover readout and the named regions skip it too.
- A plot with a map projection, or a `geo`, `hexbin` or `hexgrid` mark, is not split, and the keys are named.

## The query

An aggregating mark groups by its split columns too, so each panel has totals of its own, and a stack starts again in each panel. A `sort` with a `limit` ranks bands by their largest value in any panel and keeps that many bands, not that many rows. A sampled plot asks the unsampled rows for every value it is split by, so a value whose rows the sample dropped keeps its panel.

## The drawing

- **Scales are inferred once, over the first panel's rectangle and every row.** Each layer is drawn in the first panel's pixels, and every other panel is that drawing moved by a translation. The scales are shared by construction, and no mark knows it is in a panel.
- **Axes stand at the left column and under the lowest row**, with one title each, or on the side `xAxis` and `yAxis` name. The values are named above the columns and at the right of the rows, or on the other side where the axis has moved to that one, and the column's own name is not drawn.
- **Every panel has a hairline outline**, so a combination no row holds reads as empty rather than missing. Rows with no value have a panel named "(no value)", last.
- **Panels that would be too small to read are left out**, and a note says how many of how many fit.

## What is off on a split plot

`ScaleSet::is_split` says the scales place the first panel only. Whatever turns a pointer into data asks it first:

- a brush or click filter is not installed, and a note names it;
- pan and zoom refuse, and say so;
- the hover readout, the committed selection's band and named regions are not drawn.

A filter from another plot narrows a split one. A panel it empties is dropped, since `fxDomain: Fixed` is not read. DEV-0021 in `DEVIATIONS.md` lists each difference from Mosaic.

## Not done here

The shelf has no control for splitting a chart: a file says it.
