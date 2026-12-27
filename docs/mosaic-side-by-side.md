# Checking each published Mosaic example against Mosaic itself

Mosaic publishes 57 example specs. The check runs each one in Brightfield and compares the encoded marks, the scales and the rows an interaction selects with what Mosaic made of the same spec and data. A difference fails the check unless it is recorded with a cause. `docs/mosaic-support.md` counts the result.

## Running it

- `cargo run --bin conformance -- --layers 3,4 --corpus observed` compares the 49 that need no downloaded DuckDB extension and names the eight it leaves out. The gate's `conformance` step runs it, and the ten curated examples with it.
- `--record` writes the differences found and leaves a new one's cause empty, so recording alone never turns the check green. Give each new line its cause, then run `cargo run --bin generate-mosaic-support`.
- `--show NAME` prints what Brightfield encodes for one example, which is the quickest way to see why it differs.
- `--with-extensions` compares those eight as well, so all 57. `--record` does so too.
- `--require-all` does the same and fails when an example was not compared. The nightly's network step passes it.
- `scripts/mosaic-capture/README.md` says how to capture Mosaic's side again, which is only needed when the examples or Mosaic's version change.

## Where each part is

| Part | Place |
| --- | --- |
| The examples | `crates/brightfield-spec/vendor/mosaic-specs/yaml/` |
| The data they read | `crates/brightfield-conformance/vendor/mosaic-data/` |
| What Mosaic made of them | `crates/brightfield-conformance/vendor/mosaic-output/<name>.json` |
| The recorded differences | `crates/brightfield-conformance/vendor/mosaic-differences/<name>.yaml` |
| What Brightfield does not do yet, or the check cannot compare yet | `gaps.yaml` in the same folder |
| The comparison | `crates/brightfield-side-by-side/` |

The comparison is a crate of its own because it runs `brightfield-shell`, which depends on `brightfield-conformance`, and because the pull request gate leaves the shell's own test targets to the nightly.

## What is compared

**Mosaic's side is captured once and committed.** Mosaic runs in Node with no browser, over the DuckDB version Brightfield links. The gate reads the captured files and needs neither Node nor the network. The cost is that a new Mosaic release shows up only when someone refreshes the examples.

**Brightfield's side is the product's own path.** Each example opens through `LiveDashboard`, as the window opens it, with sampling off. The marks, scales and gesture bindings are read back from what it composed.

**Marks.** Each mark is compared by its constants and by the column of values each channel reads. Rows are compared as sets: order is ignored, numbers match to one part in a million, and dates and times match to the millisecond. A row whose category a band scale leaves out is not compared, since Mosaic returns every bar of a chart sorted to its top ten and draws ten. Results of up to 300 rows are held whole. A longer one holds its row count and, for each column, its empty values, minimum, maximum and sum, or its commonest values when it is text.

**Stacks.** Mosaic returns the length of each segment and leaves Plot to stack them. Brightfield stacks in its query, so its segments are compared by their length, and the axis shows whether the stack reaches the same total.

**Regression lines.** A regression is compared by the fit each line is drawn from: its slope, intercept, count, sums of squares and ends. The confidence band is worked out from those and is not compared point by point.

**Values Brightfield does not report.** An option it says it does not read is a difference, "not read". One it reads but holds no value for is recorded as "read, value unknown", so nothing passes for want of a value. A `sort` it reads is compared by the order of the scale it sorts.

**Marks that depend on pixels.** Rasters, heatmaps, contours, density grids and dense lines divide the plot's inner area into cells, so the two sides agree only when that area is the same size. When the cells are the same size they are compared. When they are not, the size is a difference of its own, and the total is still compared where the cells hold counts. The capture says whether they do. The capture holds no ends for a dense line's cells, so they are taken from the plot's scales, which it covers. A dense line's cells are shares of a line and a mark can keep the largest value in each cell, so neither has a total that means anything at another size. Mosaic thins a long line to the rows that change a pixel. The capture asks it for every row, except where the example sets thinning itself.

**Interactions.** For each interactor, legend and input the capture takes one action: a brush over the middle half of an axis, a click on a value, a pointer resting on a mark, a region swept over one, a slider or menu moved to a fixed value. It records the values in data units, and Brightfield is given the same values, since its frames are not the same size in pixels. The rows the selection keeps are compared, and so is each mark: one Mosaic changed must hold the same new rows, and one it left alone must be as it opened. A raster, heatmap, contour or density mark is held to its cells when they are the same size and to its total when they are not. One that holds no count to total is a difference, "no count to compare". A pan or zoom keeps every row, so the axes in view are compared instead. The capture holds a changed mark as a summary of every row Mosaic returned, so a chart sorted to its top few cannot be cut to the bars drawn, and is recorded under the cause `rows-past-a-limit`. An example with no interaction is reported as having none, not as a pass.

**Plots.** A mark written outside a plot is a plot of its own, as in Mosaic. A plot split by `fx` or `fy` is compared by the values its panels stand for.

**Tables.** Brightfield draws `input: table` widgets on the page and compares their hover selection against Mosaic's captured action.

Pixels, fonts, tick text and layout are not compared.

## Recorded differences

Each line holds the layer (3 for what is drawn, 4 for what an interaction selects), the place, both sides' values and a cause. The check fails on a difference that is not recorded, on a recorded one that no longer happens, and on a line whose cause is empty or unknown. Because a line holds both values, a recorded mark whose result changes again is a new difference and fails.

A cause is one of two things:

- **A deviation**, by its id in `deviations.yaml`: Brightfield differs on purpose, and the record says why.
- **A gap**, by its id in `gaps.yaml`: work still to do, in Brightfield or in the check itself. A gap is not an exception anyone has confirmed, which is why it is kept apart from the deviations.

These files alone settle layers 3 and 4. A deviation's `conformance_layers_suppressed` does not suppress a whole example there, since that would hide a difference nobody recorded in any example a deviation names.

## Examples that need the network

Seven map examples and `nyc-taxi-rides` read their data with DuckDB's `spatial` extension, which DuckDB downloads. A pull request's gate leaves them out and names them, whether or not it has a network, so its verdict never depends on a download. The nightly compares them: its `conformance` step passes `--with-extensions`, where a difference makes `nightly-gate` red, and its network step passes `--require-all`, where a failed download is an alarm on `nightly-network`.

Five examples read large remote files (`flights-10m`, `gaia`, `linear-regression-10m`, `nyc-taxi-rides`, `observable-latency`), 225 MB together. Both sides read the same small extract of each file, about 1 MB in all, from `mosaic-data/remote/`. One action is left out: the menu in `linear-regression-10m` switches between tables Mosaic samples at random, so its result does not repeat.
