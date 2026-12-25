# The common marks, mark options and plot settings: plan

Spec: `docs/superpowers/specs/2026-12-24-common-marks-options-and-settings-design.md`. Tasks run in order, one `cargo` build at a time. Each task writes its failing test first, moves the names it draws to Read in `support.rs` (the probe test then holds them), runs `cargo xtask ci --step fmt` and `--step clippy` before its commit and `--step comment-citations` after, and waits for its reviews. A task that changes what `deviations.yaml` describes edits the entry, runs `cargo run --bin generate-deviations`, commits `DEVIATIONS.md` with it, and runs `cargo nextest run -p brightfield-conformance`.

Dependencies: 1 before all; 2 before 3 to 6; 7 before 8 and 9; 10 stands on 1; 11 on 2; 12 last. Doc comments and docs name no planning ids. No existing pixel baseline moves in any task: a chart that sets nothing draws as it did.

## Task 1: one status for each name, and the reference

- Vendor `v0.36.0.json`; `build.rs` generates plot attributes and (mark, option) pairs.
- `brightfield-spec/src/support.rs`; the three existing lists become views of it; `area` is a known name.
- Census test; probe test harness in `brightfield-render/tests/option_probe.rs`, over the names read today; the names only the window reads are listed for the shell's probe, which is built here for `geo`'s `tip` and `dot`'s `channels`.
- `deviations.yaml` entries, `DEVIATIONS.md` and the exception note.
- The Observable Plot script and its first reference files.

Check: `cargo nextest run -p brightfield-spec -p brightfield-conformance` and `-p brightfield-render --test option_probe`, about a minute after the first build. Then the window's probe, `cargo nextest run -p brightfield-shell --test shell option_probe::`, which adds the shell's own build.

## Task 2: paint

- `style.rs`, `paint.rs`; every existing renderer draws through them. Opacity, stroke, dash, cap, join, blend, paint order, `dx`, `dy`, `clip`.

Check: `cargo nextest run -p brightfield-render`; no baseline moves.

## Task 3: curves, markers, series, `area`, `link`, `arrow`

- `curve.rs`, `marker.rs`; `z`, `sort`, `reverse` on lines and areas; `areaX/Y` with `x1`/`x2`, `y1`/`y2`, `offset`, `order`.

Check: the curve, marker, link and arrow reference tests, and the walk of the schema's curve and marker words.

## Task 4: rectangles, ticks, `frame`, `cellX/Y`, rules

- Four insets, `rx`, `ry`; `tickX/Y`; `frame` with `anchor`; rule spans and insets; bar and rect `x1`/`x2`, `y1`/`y2`, `order`, `offset`, `reverse`, `z`, `interval`.

Check: the inset, tick and frame reference tests; `cargo nextest run -p brightfield-sql`.

## Task 5: dots and text

- `dotX/Y`, `circle`, `symbol`, `rotate`, `frameAnchor`, `r` on each mark that takes it; `textX/Y`, `lineAnchor`, `textAnchor`, `lineHeight`, `lineWidth`, `textOverflow`, `monospace`, weight and style.

Check: the symbol and anchor reference tests, and the walk of the schema's symbol words.

## Task 6: error bars, row picking

- `errorbarX/Y` in `brightfield-sql` and the renderer, with `ci`, `z` and markers; `select` for rows; `filter`; `ci` and `precision` on regressions.

Check: error bar rows equal Mosaic's own SQL over one DuckDB table; interval reference tests.

## Task 7: x and y settings

- `axis_settings.rs`, `scale_settings.rs`; every x and y setting; plot `axis`, `label`, `padding`, `align`, `inset`, `aspectRatio`, `margins`, `clip`, `xyDomain: Fixed`. DEV-0005 and DEV-0014, and the tests that hold their words, name only what is still unread.
- Pointer inversion over clamped, reversed and power scales.

Check: `cargo nextest run -p brightfield-render`, the scale reference tests, and the brush and pan tests in `brightfield-shell`.

## Task 8: axis and grid marks, facet settings

- `axisX/Y/Fx/Fy`, `gridX/Y/Fx/Fy`; every fx, fy and `facet*` setting; `facetAnchor`; `fxDomain: Fixed`.

Check: axis placement reference tests; `docs/small-multiples.md`, DEV-0005, DEV-0014 and DEV-0021 follow what is now read.

## Task 9: colour, opacity, radius, symbol and projection settings

Check: scale reference tests; `cargo nextest run -p brightfield-conformance`.

## Task 10: density family options

- `pixelSize`, `pad`, `width`, `height`, `interpolate`, `normalize`, `stack`, `offset`, `type` on raster, heatmap, contour, density and hexbin.
- `bandwidth`, in pixels as Mosaic has it, on every density mark and raster; a constant or summed `fill` on raster and heatmap; a constant `fill` on hexbin; `fill: density` on contour.
- `densityX` and `densityY` take the axis Mosaic gives them: `densityY` bins `x` and rises along y, and `densityX` bins `y`. They run the other way round today, so `density1d` and `density-groups` do not draw. Turn `examples/density-x.yaml`, `examples/interval-slider.yaml` and the shelf's channel needs round with them.

Check: `cargo nextest run -p brightfield-sql -p brightfield-render`.

## Task 11: hover

- `title`, `tip` and `channels` on each mark, in the hover readout; brushing and highlight over the new marks; the shelf keeps a new mark as written and does not offer it.

Check: new end-to-end tests with `cargo nextest run -p brightfield-shell --test shell <file>::`, and `--test gpu --test-threads 1` for the baselines. Several minutes.

## Task 12: examples, docs and the gate

- Each published example opened and rendered; a test holds that no name in scope is reported.
- An example under `examples/` for the new marks; a `docs/` page with its line in `CLAUDE.md`; `docs/source-layout.md`; a changelog entry; this plan and the spec removed.
- `cargo xtask gate <pr>`: the whole gate, tens of minutes.
