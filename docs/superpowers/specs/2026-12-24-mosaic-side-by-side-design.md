# Checking each published Mosaic example against Mosaic itself

## Goal

For each of Mosaic's 57 published example specs, Brightfield's check runs the spec and compares the encoded marks, the scales and the rows an interaction selects with what Mosaic produced for the same spec and data. A difference fails the check unless it is recorded with a cause.

## What was measured first

- Mosaic 0.36.0 (`uwdata/mosaic` at `17bdd86`) runs in Node with no browser: `parseSpec` and `astToDOM` over jsdom, a stub canvas, and Mosaic's own Node connector over DuckDB 2.0.1, the version Brightfield links. 50 of the 52 examples that read local files drew in 10 seconds over four processes. The other two (`region-tests`, `wind-map`) read an SVG's `width.baseVal`, which jsdom lacks. The capture supplies it from the SVG's own `width` attribute. Only the region interaction reads it, to place its overlay, so it changes no mark, scale or row.
- Five examples read large remote files (`flights-10m`, `gaia`, `linear-regression-10m`, `nyc-taxi-rides`, `observable-latency`). Mosaic leaves the same five out of its own picture tests.
- The other examples read 26 files, 15 MB in all.
- Three examples are new since the vendored copy (`cumulative-precipitation`, `seattle-weather-pivot`, `sketch-aggregates`) and three changed (`nyc-taxi-rides`, `region-tests`, `window-frame`).
- The gate runs under an empty HOME, so an example that needs DuckDB's `spatial` or `datasketches` extension cannot run there without the network.

## Design

**Mosaic's side is captured once and committed.** `scripts/mosaic-capture/` is a small Node project with its lockfile. `capture.mjs` runs each example and writes `crates/brightfield-conformance/vendor/mosaic-output/<name>.json`. The gate reads those files and needs neither Node nor the network. The capture is run again when the examples are refreshed.

For each plot the file holds each mark's type, each channel's constant or column, the rows Mosaic's query returned, and each scale's type and domain. Up to 1,000 rows are held whole. A larger result holds its row count and, for each column, its null count, minimum, maximum and sum, or its commonest values when it is text.

**One scripted action for each interaction.** For each interactor the capture performs one action as a person would: a brush over the middle half of the axis, a click on the first value, a slider or menu moved to a fixed value. The file holds the selection's name, the values chosen in data units, and the rows each mark then returned. Brightfield is given the same values in data units, since its frames are not the same size in pixels.

**Brightfield's side is the product's own path.** A new crate, `brightfield-side-by-side`, loads each example through `LiveDashboard`, as the window does, and reads the marks, scales and gesture bindings back. It is a crate of its own because the shell already depends on `brightfield-conformance`, and because the pull request gate leaves the shell's own test targets to the nightly.

**Rows are compared as sets.** Order is ignored, numbers match to one part in a million, and dates compare as instants.

**Marks that depend on pixels.** Rasters, heatmaps, contours, density grids and dense lines divide the plot's inner area into cells, so both sides agree only when that area is the same size. The file holds the grid's size and extent. When Brightfield's grid is the same size, the cells are compared. When it is not, the size is a difference of its own, and the total and the extent are still compared. Hexagon rows are compared as they are, so a different inner width shows as a difference. Mosaic thins a long line to the rows that change a pixel; the capture asks it for every row, since thinning is a drawing saving, except where the example sets it.

**Differences are recorded one file per example**, `vendor/mosaic-differences/<name>.yaml`. Each line is one difference, holds the values seen on both sides, and names a cause: a deviation id from `deviations.yaml`, or an entry in `gaps.yaml`, which lists what Brightfield does not yet do. The check fails on a difference that is not recorded, on a recorded one that no longer happens, and on a line with no cause. `--record` rewrites the files and leaves a new difference's cause empty, so recording alone never turns the check green.

Because a line holds both values, a recorded mark whose result changes again is a new difference and fails.

These files alone settle layers 3 and 4. A deviation's `conformance_layers_suppressed` no longer suppresses a whole example at those layers, since that would hide an unrecorded difference in any example a deviation names (`facet-interval` is named by two). Deviations stay the record of why Brightfield differs on purpose, and a difference line cites one by id.

A gap is not an exception anyone has confirmed. It is work still to do, and the file says so.

**The conformance runner's layers 3 and 4 become these checks**, over all 57 examples. DEV-0001, which suppressed both layers for ten specs because nothing compared them, is removed.

**Examples that need the network run at night.** The gate reports each one as not compared there, naming the extension. The nightly's network step compares all 57, and fails when it compared fewer.

**A count of supported names** is generated from the published schema into `docs/mosaic-support.md`: marks, interactions, inputs, legends and transforms, with the missing ones named. A test fails when the page is out of date.

## Not in this work

- Fixing a difference the check finds. The sibling work on expressions, marks and interactions does that.
- Comparing pixels, fonts, tick text or layout.
- Statuses for each plot setting and mark option. The common marks work adds those with its own census; this page gives their published totals.

## Calls made on Hugh's behalf

1. The size was stepped up from a small change to a project.
2. The five examples over large remote files are compared over a small committed extract of the same file, the same on both sides. The files are 225 MB together, and the extracts 1 MB.
3. The 26 data files (15 MB) are committed, as the issue asks.
4. What Brightfield does not yet do is recorded as a gap, apart from the deviations, so nobody reads it as a confirmed exception.
5. The capture is not run by the gate or the nightly, so a new Mosaic release shows up when someone refreshes the examples.
