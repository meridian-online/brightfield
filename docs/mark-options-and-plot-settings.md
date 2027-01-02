# Mark options and plot settings

Brightfield reads the common marks of the Mosaic chart format, their options and the settings of a plot as Mosaic does. A name it does not read is either left out on purpose, with the reason recorded, or listed as not drawn yet. This page says how that is held, where each reader is, how to make another name read, what is left, and the rulings behind it.

Some parts have a page of their own, and this one does not repeat them: `docs/density-marks.md` (the density marks and the hexbin), `docs/legends.md` (the colour, opacity and symbol legends and the settings of their scales), `docs/maps.md` (projections, their insets, area and parallels), `docs/small-multiples.md` (`fx`, `fy` and the small charts' settings), `docs/chart-interactions.md` (what `title`, `tip` and `channels` read out, selections and highlights) and `docs/specialist-marks.md` (waffles, vectors, pictures and the rest).

`examples/plot-settings.yaml` and `examples/density-options.yaml` show the scale, axis, small chart, readout and density settings in use. A test in `crates/brightfield-shell/tests/examples_exercise.rs` holds that neither raises a note.

## The reference

The reference is `uwdata/mosaic` at commit `17bdd86`, whose chart format is vgplot spec 0.36.0, and the release of Observable Plot its lock file names. Its published schema is vendored in `crates/brightfield-spec/vendor/mosaic-schema/` and says which names exist. Settings are applied in Plot's order.

`crates/brightfield-render/tests/data/plot_reference/` holds geometry made by running Observable Plot itself: curves, markers, symbols, scales, axes, small charts, colour ramps and maps. `generate.mjs` beside it makes the files again and records the versions it ran. Tests compare Brightfield's numbers with them.

## One status for each name

Each plot attribute and each (mark, option) pair of the schema has one status, which `support.rs` in `brightfield-spec` answers:

- **Read.** The query, the drawing or the readout under the pointer acts on it.
- **Exception.** It is left out on purpose. `ExceptionReason` names the record in `deviations.yaml` that says why, and a file that sets one gets a note.
- **Not drawn yet.** Nothing acts on it, and a file that sets it is told so.

The lists the statuses come from:

| List | Holds |
| --- | --- |
| `READ_PLOT_ATTRIBUTES` in `support.rs` | The plot attributes read that are not an axis's. |
| `READ_AXIS_ATTRIBUTES` in `axis_vocabulary.rs` | The attributes of the x, y, `fx` and `fy` axes that are read. |
| `mark_option_is_consumed_by` in `vocab.rs` | Whether a mark reads an option, from the keys every mark reads, the keys by kind, and the keys a kind passes over. |
| `EXCEPTIONS` and the lists after it in `support.rs` | The names left out on purpose, everywhere or on some marks. |

Tests hold them, so a name cannot be called read to quieten a warning:

- **The census**, `crates/brightfield-spec/tests/support_census.rs`, compares the names not drawn with `tests/data/not_drawn_yet.txt`, one to a line. A name that gains a reader leaves the list in the same change, and a newer schema's name fails until it is drawn or listed.
- **The stated reasons**, in the same file. `a_name_not_drawn_yet_is_on_the_list_for_a_stated_reason` fails on a listed name that is outside the groups under "What is not drawn" below.
- **The probes of mark options.** `crates/brightfield-render/tests/option_probe.rs` draws a small chart with and without each option said to be read, and fails when nothing differs. `title`, `tip` and `channels` change the readout and not the drawing, so `crates/brightfield-shell/tests/option_probe.rs` holds those.
- **The probe of axis settings**, `crates/brightfield-spec/tests/axis_vocabulary_unread.rs`, sets each axis name on a plot and fails when the read list and the resolvers disagree.

## Making a name read

1. Write the failing test: a case from Observable Plot where geometry must match, or the chart's drawing, query or readout with and without the name.
2. Read it in the module below that holds its kind, through `$param` values as well as written ones, and act on it in the query, the renderer or the window.
3. Put it on the read list, then run `UPDATE_CENSUS=1 cargo nextest run -p brightfield-spec --test support_census` and read the difference. Only the names you meant to draw may leave the list.
4. Say what happens when it cannot act and when its value is not one it takes: a note, in the words of `docs/copy-standard.md`.
5. If a published example draws differently, record it as `docs/mosaic-side-by-side.md` says. If Brightfield differs from Mosaic on purpose, write an entry in `deviations.yaml` and run `cargo run --bin generate-deviations`.

## Where each is read

Readers in `brightfield-spec` turn what a file writes into a typed value. The renderer and the window act on that value and do not read the file again.

| Settings | Read in `crates/brightfield-spec/src/layout/` | Acted on in |
| --- | --- | --- |
| The x and y scales: type, base, constant, exponent, percent, range, clamp, rounding, band spacing | `scale_settings.rs` | `scale/tuning.rs` and `scene/tuned.rs` in `brightfield-render` |
| The axes: side, ticks, line, label, grid | `axis_settings.rs` | `scene/axes.rs`, and `mark/axis_mark/` for an axis mark and a plot's own axis alike |
| The frame: `margins`, `aspectRatio`, `clip` | `axis_settings.rs`, and `frame.rs` for the margins and insets | `scene/aspect.rs` and `scene/clip.rs`, and `pipeline/frame_shape.rs` in the shell |
| A mark's own `clip` | `mark_frame.rs` | `scene/clip.rs` |
| Small charts | `facet_settings.rs` | `facet/spacing.rs` and `facet/names.rs` |
| The colour, opacity and radius scales | `ramp_settings.rs` and `colour.rs` | `scale/ramp.rs` and `scale/mix.rs` |
| Maps | `projection_shape.rs`, and `frame.rs` for the insets | `mark/conic.rs` and `mark/fit.rs` |
| The density marks | `density.rs` and `density_option.rs` | `pixel_grid.rs` and `density_curve.rs` in `brightfield-sql`; `mark/density_curve.rs` and the `mark/grid_*.rs` modules |
| `title`, `tip` and `channels` | `tip.rs` | `mark/tip_rows.rs`, and `pipeline/tips.rs` in the shell |
| Paint, curves, markers, row order and row picking | `mark_style.rs` and `shape_words.rs` | `paint.rs`, `curve.rs`, `marker.rs` and `symbol.rs` |

Every renderer paints through `paint.rs`, so an opacity, a dash or a blend works the same way on each mark.

Notes about a setting with nothing to act on are made where the plot's scales are known, in the shell's `pipeline/scale_notes.rs`, `ramp_notes.rs`, `density_notes.rs` and `tips.rs`. A value a setting does not take is named by the parser, from `plot_setting_needs`, `ramp_setting_needs` and `density_option_takes`.

## What is not drawn

- **`projectionRotate`, `projectionClip` and `projectionPrecision`.** A globe that is turned, cut or resampled needs its shapes cut along the antimeridian or a clip circle. That is a piece of work of its own.
- **`fx`, `fy` and `facet` on `contour`, `density`, `densityX`, `densityY`, `hexbin` and `geo`, and `facetAnchor` on `hexbin` and `geo`.** Each panel needs a grid of cells, a set of hexagons or a projection of its own. This is also a piece of work of its own.
- **The text options of `density`, `densityX`, `densityY` and `hexbin`** (`fontSize`, `textAnchor` and the like). They act where `type` is `text`, and no labels are drawn for that type.
- **Options of the specialist marks.** Those marks are drawn and described in `docs/specialist-marks.md`. The options of theirs still listed were outside this work.
- **The `length` settings other than `lengthScale`.** They shape the scale of vectors alone.

`docs/mosaic-support.md` counts what is read, left out and not drawn.

## Rulings

**What is matched**

- **Mosaic stands over Observable Plot where the two differ.** A mark's own `margin` keys do nothing, and a note says so, because Mosaic writes four margins on every plot and those stand over a mark's (DEV-0034).
- **A chart that sets nothing draws as it did.** Brightfield's gridlines, palette and margins stay, because a file that is silent has not asked for Mosaic's. There are two deliberate exceptions. `densityX` and `densityY` were turned round to Mosaic's axes, so that a file means the same in both, and an older file with `densityX` and only an `x` is refused with a message that names the other mark. `select: highlight` dims the rows a selection leaves out, which it had always been meant to do.
- **A new reader drops nothing silently.** A setting that cannot act, such as a base on an axis that is not a log one, or that holds a value it does not take, raises a note, because an author who sees no change cannot tell a typing mistake from a gap. New work is held to this. Known cases that fall short of it, with no note, include a setting that places an axis, such as `xTickSize`, where `xAxis: null` hides it; `rScale: log` with a descending `rDomain` that reaches zero; and a colour given through a parameter or as `rgb(...)`, for a `stroke` on any mark and a `fill` on any but a line or a link.
- **`rule` is not a name in Mosaic's schema.** Brightfield has always known it, and it was outside this work, which follows the schema.

**What is left out on purpose**

- **Names for web pages.** `ariaLabel` and its kin, `pointerEvents`, `href` and `target` describe elements of a web page, which a window does not have. Opening a link from a chart file is also a question of safety (DEV-0026).
- **CSS and hints to a browser.** `style`, `imageFilter`, `shapeRendering` and `imageRendering` need a browser's style engine or its rasteriser (DEV-0027). `imageRendering` is read on the marks that are pictures.
- **Typefaces.** `fontFamily` and `fontVariant` are left out because Brightfield draws in the faces it ships, so a chart looks the same on each machine. `monospace`, size, weight and style are drawn where a shipped face has them (DEV-0028).
- **Options with no rows to act on.** A raster is one picture and a fitted line one shape, so there is nothing to sort, pick or name (DEV-0040).
- **Settings that change nothing in Mosaic either.** `fxLine` and `fyLine`, markers on an axis mark, picks on a facet grid mark, `frameAnchor` on a density or a `hexbin`, and a mark's own margins (DEV-0034). `crossOrigin` is left out with the names for web pages (DEV-0026).

**How values are read**

- **On a percent scale the file writes percent.** `domain`, `pivot`, a symlog constant, a list of ticks and an axis mark's `interval` are in the numbers the axis or the legend shows, as in Plot. The chart shelf reads and writes them in percent too, so the two agree. A selection on such an axis publishes the data's own numbers, because it keeps the rows it is drawn over (DEV-0032). Ticks placed by an axis mark's `data` stand at the data's own numbers and read in percent (DEV-0045).
- **A log base below 1 is read as its inverse**, so a greater value has a greater logarithm.
- **A log axis with a written low end places smaller positive values past that end**, as Plot does, and does not drop them.
- **A conformal globe with written parallels keeps its usual frame** (DEV-0038), and a map fitted to an area is fitted to the area's curved edges (DEV-0037), because Plot's own fit draws the first on one point and can cut the second off.

**Where a chart is kept readable**

- **A brush can start outside a written range** (DEV-0033), because rows are drawn there and can be brushed.
- **An axis mark whose `text` names a column its ticks do not come from keeps its labels** (DEV-0035), because an axis with none cannot be read.
- **A `fill` alone on a line is the line's colour** (DEV-0041). Mosaic fills the shape and draws no line. `fillOpacity` asks for the filled shape here.
- **A `frame` finds its panel by how the value is spelt**, so `fx: 1` goes round the panel of the text `1` (`docs/small-multiples.md`).
- **Where Mosaic's whole chart fails, Brightfield draws and names what it did not use** (DEV-0044): a `sort` by a column the mark is not split by, or a `select` by x or y on a contour. A `filter` by a column on a density curve fails there too, and here it splits the curve.

**The density marks**

- **Grids and curves are bounded**, and a note says when a bound bites, because a chart file alone could otherwise ask for tens of gigabytes. Values past the hundredth group are drawn together (DEV-0042). `docs/density-marks.md` holds the numbers.
- **The rows a grid interpolates from stand at the middle of their cells** (DEV-0043), so a filled picture lines up with one that is not filled.
- **`hexagon`, `denseLine` and `rasterTile` keep their older reading of odd values**, so that a file which draws today draws the same. Written margins now size their grids, and the limit on cells applies to `denseLine` and `rasterTile`. The few readings of a `$param` that changed are listed in `docs/density-marks.md`.
- **A density's value is the rows in its cell**, where Mosaic's is the rows to one unit of each axis. This is a gap still to close and not a ruling: `density-units` in `crates/brightfield-conformance/vendor/mosaic-differences/gaps.yaml`.

**What was kept apart**

- **Newly drawn marks are not offered on the chart shelf.** A mark is offered when the shelf can set the channels it needs, and it cannot set theirs.
- **An explicit axis mark takes the place of the plot's own axis**, unless the plot writes `xAxis` or `yAxis`, and then both are drawn. That is Plot's rule. One routine draws both, so the two cannot differ.
- **Baseline pictures hold the rule that nothing else moves.** Two pictures of the chart shelf were redrawn, for the words of a reason they show.
