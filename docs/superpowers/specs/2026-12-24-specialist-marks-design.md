# The specialist marks

`waffleX`, `waffleY`, `vector`, `vectorX`, `vectorY`, `spike`, `image`, `voronoi`, `voronoiMesh`, `delaunayMesh`, `delaunayLink`, `hull`, `hexagon`, `denseLine`, `rasterTile`, `sphere` and `graticule` are drawn as Mosaic draws them, or a difference is a named exception with its reason.

The reference is `uwdata/mosaic` at `17bdd86` (vgplot spec 0.36.0) for what each mark queries, and Observable Plot 0.6.17, the version Mosaic's lock file names, for the geometry.

## Goals

- Each of the 17 names parses, queries, draws, and reports nothing as unsupported. `hexagon`, `rasterTile` and `spike` are refused as unknown names today, so a file naming one does not open.
- Each option that belongs to one of these marks acts: `unit`, `gap`, `round` and `multiple` on a waffle; `length`, `rotate`, `shape`, `anchor` and `r` on a vector; `src`, `width`, `height`, `r`, `rotate`, `preserveAspectRatio` and `imageRendering` on an image; `z` on the Delaunay family and `denseLine`; `normalize`, `bandwidth`, `pixelSize` and `pad` on `denseLine`; `origin` and `dim` on `rasterTile`. A `$param` works wherever the schema allows one, so the waffle example's menus change the picture.
- In a plot with a map projection, vectors, spikes, images, hexagons and the Delaunay family are placed through the projection, as Plot places them.

## Non-goals

- Paint options every mark shares (dashes, caps, blend), curves, markers, `title` and `tip`, and the settings of the length scale. The common marks work draws those, and these marks take them from it.
- Expressions on channels, such as the wind map's `rotate: { sql: ... }`. The expressions work computes them; these marks read the column it returns.
- Offering any of these marks on the chart shelf. The shelf cannot set the channels they need.

## Design

**New marks live in new files**, because the common marks work is changing each existing renderer at the same time. Shared files get only the lines that register a mark.

| Marks | How they are drawn |
|---|---|
| `waffleX`, `waffleY` | Queried, stacked and grouped as a bar is. `mark/waffle.rs` ports Plot's polygon for a run of cells, partial cells included, and fills it cell by cell with the gap and corner radii. |
| `vector`, `vectorX`, `vectorY`, `spike` | `mark/vector.rs`: Plot's arrow and spike shapes, turned about the anchor. A `length` column goes through Plot's default length scale (from zero, the median 12 pixels long and none over 60). `spike` takes Plot's own defaults. |
| `voronoi`, `voronoiMesh`, `delaunayMesh`, `delaunayLink`, `hull` | `delaunay.rs` holds the triangulation (the `delaunator` crate, a port of the library d3 uses) and the Voronoi cells clipped to the plot's frame. `mark/delaunay.rs` draws the five, one diagram for each `z`. `hull` groups by its fill or stroke when no `z` is written. |
| `hexagon` | The dot renderer with Plot's hexagon symbol. |
| `image` | `mark/image.rs` places, scales, crops, turns and clips a decoded picture. Decoding and fetching are the shell's. |
| `denseLine` | Mosaic's own line-density SQL as a lowerer, one row per occupied cell, drawn by the raster renderer. |
| `rasterTile` | The raster query with its cells anchored at `origin`. |
| `sphere`, `graticule` | The outline of the projection and a 10 degree grid, sampled through `Projection`, with Plot's stroke defaults. Neither runs a query over data. A `graticule` mark takes the place of the grid Brightfield draws behind a projected plot by itself, and labels its own 10 degree lines at the frame's edges as that grid does, so a plot never shows two grids. A projected plot without the mark keeps its own grid. |

**`rasterTile` draws one picture, not tiles.** Mosaic cuts the view into tiles so that a browser can fetch the next ones ahead of a pan. The tiles add up to one grid of cells anchored at `origin`, and that grid is what a person sees. Brightfield queries it whole. A test holds the cells equal to those Mosaic's tile queries give.

**Images.** `src` is a path beside the file, a `data:` address, or an `http(s)` address, as a constant or a column. Pictures load on a worker, so the window keeps drawing; each is drawn when it arrives. A headless export waits for them. PNG, JPEG, GIF (first frame), WebP and SVG are read. A picture that cannot be read is left out, as a browser leaves it out, and a note says how many.

Limits for one picture: 10 MB, 40 million pixels, 15 seconds to connect, 10 seconds with no bytes arriving, and 30 seconds in all. Limits for one chart: 2,000 distinct addresses, 200 MB fetched, 200 million pixels decoded, and 60 seconds in all, after which what has arrived is drawn. A picture past a limit is left out and counted in the note, so an export always finishes. A slow picture that arrives in time is drawn. A Protocol the person has not trusted fetches none, the same as its steps. A relative path cannot leave the folder the file sits in.

**The reference check.** `tests/data/plot_reference_specialist/` holds geometry made by running Plot 0.6.17 in Node, with the script beside it. Tests hold Brightfield's paths to it within a hundredth of a pixel. The two density queries are held to the rows Mosaic's own SQL returns over one DuckDB table.

## Proposed exceptions, for Hugh to confirm

| Names | Why |
|---|---|
| `crossOrigin` on `image` | It is a browser's rule for reading another site's pictures. |
| A custom `shape` on `vector` | Mosaic's own file format has only `arrow` and `spike`. Nothing a file can say is lost. |

## Calls made on Hugh's behalf

1. **Size.** Suggested as a small change, run as a project, because the parent issue asks each child for its own spec and plan.
2. **Pictures at web addresses are fetched.** Brightfield already fetches the web addresses a chart file names as data when the file opens. Pictures follow that, within the limits above. The difference is that the addresses come from rows, so a site can see that its picture was opened. To undo it, refuse `http(s)` in one function.
3. **`rasterTile` is one query**, as described above.
4. **None of these marks is offered on the shelf**, as Hugh's comment asks.

## Testing

The reference geometry, a pixel baseline for each family, SQL held to Mosaic's rows, and each published example that uses one of these marks opened with no mark reported as unsupported.
