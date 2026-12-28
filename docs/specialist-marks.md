# Specialist marks

Brightfield draws Mosaic's specialist marks from a chart's file: `waffleX` and `waffleY`, `vector`, `vectorX`, `vectorY` and `spike`, `hexagon`, `image`, `voronoi`, `voronoiMesh`, `delaunayMesh`, `delaunayLink` and `hull`, `denseLine`, `rasterTile`, `sphere` and `graticule`. `examples/specialist-marks.yaml` draws one of each family from inline data.

This note records what each is held to, how the ones that need their own machinery work, and the rulings behind them.

## What they are held to

The reference is Observable Plot 0.6.17, the version Mosaic's lock file names, for the geometry, and Mosaic's own SQL (`@uwdata/mosaic-sql` 0.36.0) for the cells a query makes.

- **Geometry.** `crates/brightfield-render/tests/specialist_marks.rs` compares what each mark draws with `tests/data/plot_reference_specialist/reference.json`, which `capture.mjs` beside it writes by running Plot.
- **Cells.** `crates/brightfield-engine/tests/pixel_grid.rs` compares the cells of `denseLine` and `rasterTile` with those Mosaic's SQL makes over the same rows, in `tests/data/mosaic_pixel_grid/`.

What differs on purpose is DEV-0029 in `DEVIATIONS.md`.

## Where each is drawn

| Marks | Drawn by |
| --- | --- |
| `waffleX`, `waffleY` | `mark/waffle.rs`, over the bars' query and stacking |
| `vector`, `vectorX`, `vectorY`, `spike` | `mark/vector.rs` |
| `hexagon` | `mark/vector.rs`, as a dot of that shape |
| `voronoi`, `voronoiMesh`, `delaunayMesh`, `delaunayLink`, `hull` | `mark/delaunay.rs`, from the triangulation in `src/delaunay.rs`, worked out in pixels |
| `denseLine`, `rasterTile` | `mark/pixel_grid.rs`, from the cells `brightfield-sql`'s `pixel_grid.rs` queries |
| `sphere`, `graticule` | `mark/globe.rs` |
| `image` | `mark/image.rs`, from pictures the shell reads (`brightfield-shell`'s `pictures.rs`) |

`SpecialistOptions` holds the options only these marks read, with each `$param` replaced by its value, so a menu bound to a waffle's `unit` or a vector's `rotate` changes the picture. An option with a value for each row (`length`, `rotate`, `src`, a picture's `width` and `height`, `z`) can also be calculated, and is read from the column its result comes back in; `docs/channel-transforms.md` says how. The opacities, the stroke and its dashes, blending, paint order, `dx` and `dy` are read and painted as every other mark's are (`MarkStyle`, `paint.rs`).

## Rulings

- **Two options stay unsupported.** `crossOrigin` on `image` is a browser's rule for reading another site's pictures, and a `vector`'s custom `shape` is a JavaScript function, which a chart file cannot hold. A file that writes either gets a note.
- **Not on the shelf.** Each mark is greyed in the shelf's mark list with "written in the chart's file", because the shelf cannot set the channels most of them need. A mark moves to the shelf when its channels do.
- **`lengthScale: identity` draws a `length` column in pixels.** The published wind map is drawn this way. Any other kind of length scale is drawn as Plot's default, which is linear.
- **The length scale holds across small charts.** The marks placed by a point split by `fx` and `fy`, and a vector's default length scale is worked out over every panel, so the same length means the same value in each.
- **One query for `rasterTile`.** Mosaic fetches tiles around the view so a pan is quick in a browser. Here DuckDB is in the process, so the visible grid is one query, and `dim`, which orders the tiles fetched ahead, changes nothing.
- **A dense line is the same each time.** Mosaic leaves the order of two points of one line in one column to the database. They are ordered by exact position here.
- **A written axis holds against a brush.** `denseLine` and `rasterTile` cover the brushed range of their own columns, calculated ones included. Where the plot writes `xDomain` or `yDomain` the grid keeps it, and the brush on that axis changes nothing, as in Mosaic.
- **Colours are set as a dot's are.** `colorDomain`, `colorRange`, `colorReverse` and the ramp's steps set the colours of the marks drawn as shapes. `denseLine` and `rasterTile` take the colours a plot writes for categories, and keep their ramp.
- **A rounded axis rounds the grid.** Where the plot sets `xNice` or `yNice`, the cells of `denseLine` and `rasterTile` cover the range rounded by d3's rule, as in Mosaic, and not the data's own range. A log, symlog or date axis is not rounded here, so its grid is not either.
- **A globe shows the whole globe.** A plot holding `sphere` or `graticule` takes Plot's frame for its projection, not the extent of its data, until the reader pans or zooms. A `graticule` mark replaces the grid drawn behind a map by itself, so a map never has two grids.

## Pictures

An `image` mark's `src` is a column of addresses, or one address when it is written as a path or starts with `data:`, `http:` or `https:`.

- **Fetched when the chart opens.** Pictures on the web are fetched without asking first, so a chart looks as it does in Mosaic. The servers a chart file names can tell that it was opened, which is why an untrusted Protocol fetches none.
- **Read off the window's thread.** The chart is drawn at once, and drawn again as pictures land, at most every 400 ms. An export waits for them. A page rebuilt by an edit shares the pictures already read; opening the chart again reads them afresh.
- **Bounded.** One picture may be 10 MB, 40 million pixels, 15 seconds to connect, 10 seconds of silence and 30 seconds in all. A chart may ask for 2,000 addresses, 200 MB, 200 million pixels and 60 seconds. Pixels are counted from the file's header, before anything is decoded, and a picture held inside an SVG counts too. The charts on one results page share these limits. A chart whose filter moves on to other pictures lets go of the ones it no longer shows, so stepping through a long table does not use the limits up. The limits are constants at the top of `pictures.rs`.
- **From where.** The web, a `data:` address, or a path inside the chart's folder. A path that leads out of the folder, through `..` or a link, is not read, and nor is a `file:` address. A picture an SVG links to is not read.
- **Not for work nobody trusts.** A chart in a Protocol nobody has trusted, however deep in its folders, asks nothing of the web, since the addresses are somebody else's and each request tells a server that the file was opened. Its own folder's pictures are drawn.
- **Counted.** A picture that is not drawn is left out, the rest of the chart is drawn, and a banner of its own says how many are missing.
- **Copies at smaller sizes.** Every picture on a page shares one texture 8,192 pixels square. Each is kept with copies at half the size, a quarter and so on, and drawn from the one nearest the size it is drawn at, so 2,000 portraits fit and a large photograph stays smooth when drawn small.
