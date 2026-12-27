# The common marks, mark options and plot settings

Each mark, mark option and plot setting an ordinary Mosaic chart uses is drawn as Mosaic draws it, or is a named exception with its reason.

The reference is `uwdata/mosaic` at `17bdd86` (vgplot spec 0.36.0): `docs/public/schema/v0.36.0.json` for the names, `packages/vgplot/plot/src` for what each mark queries, and the Observable Plot release its `pnpm-lock.yaml` names for the geometry.

## Goals

- **Marks.** `frame`, `tickX`, `tickY`, `area`, `errorbarX`, `errorbarY`, `dotX`, `dotY`, `circle`, `textX`, `textY`, `cellX`, `cellY`, `link`, `arrow`, `axisX`, `axisY`, `axisFx`, `axisFy`, `gridX`, `gridY`, `gridFx`, `gridFy`.
- **Mark options.** Every option the schema gives those marks and the marks already drawn: paint (opacities, stroke width, dashes, caps, joins, blend, paint order), `z`, curves and markers, insets and corner radii, anchors, offsets and rotation, text styles, `symbol`, `title`, `tip`, `channels`, `sort`, `reverse`, `order`, `offset`, `filter`, `interval`, `clip`, `margin*`, `facetAnchor`, `select` where it picks rows (`first`, `last`, `minX`, `maxX`, `minY`, `maxY`), and the grid options of the density family (`pixelSize`, `pad`, `width`, `height`, `interpolate`, `normalize`).
- **Plot settings.** Every plot attribute in the schema that is unread today: axis, tick, label, padding, range, clamp, round and percent settings for x, y, fx and fy; facet margins, grid and label; the colour, opacity, radius and symbol scales; projection details; `align`, `aspectRatio`, `margins`, `clip`.

Done when, for each (mark, option) pair and each plot setting above, one of these holds: a test shows that setting it changes the drawing, or it is a recorded exception. No name in scope is reported as unused.

## Non-goals

- `rule` as a mark name, and the specialist marks (waffles, vectors, spike, image, voronoi, delaunay, hull, hexagon, denseLine, rasterTile, sphere, graticule). `lengthScale` and its settings act on vectors alone, so they stay reported as not drawn yet until vectors are drawn.
- Interactions, `select: nearest*` and legends for opacity and symbol. Expressions and transforms on channels. Those are separate pieces of work.
- Offering a newly drawn mark on the chart shelf. A mark is offered only when the shelf can set the channels it needs, and none of these is added to it here.
- Changing what a chart that sets nothing looks like. Brightfield's own defaults (gridlines, palette, margins) stay.

## Design

### One status for each name

The 0.36.0 schema is vendored beside the old one, which it replaces, and `build.rs` generates every plot attribute and every (mark, option) pair from it. `brightfield-spec` gains `support.rs`, where each name has one status:

- **Read**: a renderer, a lowerer or the window acts on it.
- **Exception**: it is not drawn, with the id of its entry in `deviations.yaml`. A file that sets one gets a note, not a warning that it was unused.
- **Not drawn yet**: reported as today.

`CONSUMED_MARK_OPTION_KEYS`, its by-kind list and `READ_AXIS_ATTRIBUTES` become views of this table, so existing callers and warnings keep working. The parser warns from it.

Two tests hold it. A census fails when a schema name has no status. A probe draws a small chart for each Read pair with and without the option, and fails when nothing differs. The scene and the SQL are compared in `brightfield-render`'s tests; the hover readout is the window's, so the names only it reads (`title`, `tip`, `channels`) are compared in `brightfield-shell`'s. A list says which names each probe covers, and the census fails on a Read name neither covers. A Read status therefore cannot be given to quieten a warning.

### Paint and shape options

- `brightfield-render` gains `style.rs`. `MarkStyle` is resolved once per mark, in `ChannelMap::from_mark_in`, with each `$param` read through its value. A field is a constant or a column (`NumberOr<Column>`), because Plot takes either for opacity, stroke width, rotation and radius.
- `paint.rs` strokes and fills a path for one row: fill and stroke colour, their opacities, width, dash, cap, join, blend, paint order, `dx` and `dy`, and the highlight's dimming. Every renderer draws through it, so an option works on every mark at once. It replaces the per-mark constants, which become defaults.
- `curve.rs` holds d3-shape's curves (`linear`, `step`, `step-before`, `step-after`, `basis` and its open and closed forms, `bundle`, `bump-x`, `bump-y`, `cardinal` and `catmull-rom` with their open and closed forms, `monotone-x`, `monotone-y`, `natural`, `linear-closed`) with `tension`. `auto` is a straight line in a plane and a great circle through a projection.
- `marker.rs` holds Plot's markers (`arrow`, `arrow-reverse`, `dot`, `circle`, `circle-fill`, `circle-stroke`, `tick`, `tick-x`, `tick-y`), at the start, middle and end.
- `symbol.rs` holds the d3 symbols a dot can take.
- A curve, a marker and a symbol are each one of a fixed set of words. A test walks each word the schema gives and fails on one with nothing to draw it, so the lists here are not what holds them.

### Marks

- `area`, `dotX`, `dotY`, `circle`, `textX`, `textY`, `cellX`, `cellY` are forms of marks already drawn: the same renderer, with the channel defaults Plot gives that name (`cellX` has no y band; `dotX` with no y sits on the frame's middle).
- `tick`, `frame`, `link` and `arrow` get renderers of their own. A mark with no data (`frame`, a dataless `axis` or `grid`, `text` or `rule` of constants) runs no query.
- `errorbarX/Y` queries what Mosaic does, the mean and the standard error for each group, and draws the interval for `ci` (0.95 by default) with Plot's normal quantile.
- An explicit axis mark for a scale turns off the axis the plot would have drawn for that scale, on whichever side either sits, unless the plot sets `xAxis` itself; then both are drawn. `xAxis: null` draws none of its own. That is Plot's rule, checked by running the pinned release, and a reference case holds it. `axis*` and `grid*` marks are drawn by the code that draws the plot's own axes, given their own settings, so the two cannot differ. They sit in the drawing order the file gives, outside the clip of the data.

### Scales, axes and settings

- `layout/axis_settings.rs` resolves one `AxisSettings` for each of x, y, fx and fy: side, ticks (a count, an interval or a list), size, spacing, padding, rotation, format, line, label with its anchor, arrow and offset, and grid. `scene.rs` and `axis.rs` take that struct in place of the separate tick, format and grid arguments, which stay as its fields.
- `layout/scale_settings.rs` resolves one `ScaleSettings` for each scale: type, domain, range, clamp, nice, zero, percent, reverse, round, base, exponent, constant, padding, alignment, scheme, interpolation, symmetry. `Scale` gains power scales and band padding. Each setting is applied in Plot's order.
- A setting that cannot act (a base on a scale that is not `log`) is named in the note that already exists for such settings.
- Whatever inverts a pointer into data goes through `Scale`, so a clamped, reversed or power scale inverts correctly with no second rule.

### The reference

`crates/brightfield-render/tests/data/plot_reference/` holds geometry made by running Observable Plot itself in Node: curves, markers, symbols, arrows, links, error bars, ticks, insets, axis placement and scale outputs. The script that makes it is checked in beside it with the versions it ran. Tests compare Brightfield's paths with it to a hundredth of a pixel.

## Exceptions, confirmed by Hugh

Each has an entry in `deviations.yaml`. A file that sets one opens and draws, with a note that names it.

| Names | Why |
|---|---|
| `ariaLabel`, `ariaDescription`, `ariaHidden`, and the axis forms (`xAriaLabel` and the rest) | They label elements of a web page. A native window has none. |
| `pointerEvents` | It is a browser's rule for which element takes a click. |
| `href`, `target` | They make an element a web link. Opening a link from a chart file is a safety question of its own. |
| `imageFilter`, `style` | They take CSS, which needs a browser's style engine. |
| `shapeRendering`, `imageRendering` | They are hints to a browser's rasteriser. |
| `fontFamily`, `fontVariant`, `xFontVariant` and the rest | Brightfield draws in the faces it ships, so that a chart looks the same on each machine. `monospace`, size, weight and style are drawn where a shipped face has them. |

## Calls made on Hugh's behalf

1. **Size.** The work was suggested as a small change and is run as a project, because the parent issue asks for a spec and a plan and the list is over 100 settings long.
2. **Schema 0.36.0 replaces 0.24.2** here, because the names in scope are the current release's. The example specs are left for the comparison work that refreshes them.
3. **Brightfield's defaults stay** where a file says nothing, as an earlier ruling has it.
4. **The exceptions above** were proposed here and Hugh has since confirmed all of them. Each can be undone by drawing the option.
5. **Delivery.** Hugh ruled that the work goes out in several pull requests. The first covers tasks 1 and 2 and the curves, markers and areas of task 3.

## Testing

The census and the probe, the Plot reference, a pixel baseline for each new mark and each family of options, and end-to-end tests for hover, brushing and the shelf over charts that use them. Every published example is opened, and no name in scope is reported.
