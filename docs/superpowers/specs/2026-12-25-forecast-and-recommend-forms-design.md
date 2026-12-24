# Forms for forecasting a time series and recommending items

## Goals

- The window offers two more of arc's operators, each found from the palette, the ribbon's Model tab and the Data menu, configured in the shared operator form, kept with Enter, saved through arc and run on Run:
  - `statsforecast@1`, "Forecast a time series with statsforecast": the Parquet file of known values, the series, time and value columns, how many periods ahead (`horizon`), the model, the season length, the interval levels and where the forecasts go.
  - `surprise@1`, "Recommend items to users with Surprise": the Parquet file of ratings, the user, item and rating columns, the algorithm, its factors, epochs and seed, how many items for each user, where the recommendations go, and the optional pairs and predictions files.
- arc is pinned at the revision that added the two operators.
- An end-to-end test finds each form from the palette, fills it, keeps it and saves it, and a test the nightly runs executes both saved steps through `uv`.

## Non-goals

- No widget of a slot's own and no key for either operator. The shared form changes in one place only: a list of numbers (see "Lists of numbers").
- No form for the operators and operations arc added between the old pin and the new one beyond these two. Each is listed as not built, as the registry requires, and nothing in the window offers it.
- No step that turns the table in front into the Parquet file these operators read. The window has no form that writes a Parquet file yet; a Protocol that already writes one (a hand-written `COPY`, a `parquet_export` step) offers it as a suggestion under the file field.
- No support for arc revisions after the one that makes a Protocol's step list private. Brightfield does not build against those until it reads blocks of steps, which is separate work.

## Design

Both slots follow `docs/operation-forms.md`, "Adding an operator": a `static OperatorUi` in a file of its own under `crates/brightfield-shell/src/operator_ui/`, listed in `OPERATORS`, with its verb declared built in `brightfield-keys`.

| | `statsforecast` | `surprise` |
|---|---|---|
| Verb | `op-statsforecast` | `op-surprise` |
| Label | Forecast a time series with statsforecast | Recommend items to users with Surprise |
| Stage | Model | Model |
| Start | `OperatorStart::Protocol` | `OperatorStart::Protocol` |
| Defaults | `out: build/forecast.parquet` | `out: build/recommendations.parquet` |
| Step name | `forecast` | `recommend_items` |
| Own widget | none | none |

The label is arc's catalogue title for the operator, so the palette row, the ribbon and the form's header read the same words.

### Lists of numbers

`statsforecast`'s `levels` is a list of integers. The shared form draws every list that is not a list of objects as rows of text and writes each row back as a string, so `90` would be written as `"90"`, which arc's check refuses, and editing a saved step would turn its integers into strings. The shared list widget therefore writes each row in the type the schema's `items` declares: a row that reads as an integer or a number is written as one, a row that does not (a blank one included) is a fault under the field and stays in the list as the text typed, and a list of strings is written as before.

### The arc pin

The pin moves from `5e2bc254` to `aeb169f9`, the merge of the two operators. Two commits later arc makes a Protocol's step list private, which Brightfield cannot build against yet, so the pin stops here. The range holds 25 commits and adds operators and operations Brightfield has no form for; the bump registers each as not built wherever a registry or its test enumerates arc's catalogue, moves `Cargo.lock`, and fixes whatever the stricter arc turns up in fixtures.

### The managed edition

Both operators start `uv`, so `beyond_edition::OPERATORS` lists them with `Some("uv")`: the Mac App Store edition opens a Protocol holding one restricted and says the step runs `uv`.

### Tests

- Unit tests in each slot file: the defaults, that a blank draft does not pass arc's check (the required fields are missing), and that a filled draft does.
- `crates/brightfield-shell/tests/operator_forecast_recommend_forms.rs`, in the `shell` suite: for each operator, the palette finds its row by a word of arc's for it ("ARIMA", "Collaborative filtering"), the form opens from that row on a Protocol, the fields are filled, Enter keeps the step, Save writes an `op:` step with the expected `with:` to `arcform.yaml`.
- One `#[ignore]`d test in the same file saves both steps into a Protocol whose folder holds small Parquet inputs, runs the Protocol through arc, and reads the forecast and recommendation files. It needs `uv` and the network, so `scripts/nightly-network.sh` runs it as an alarm target.
- A unit test of the shared form's list widget value: rows `90` and `95` under an integer `items` schema give `[90, 95]`, `abc` gives a fault, and a string list is unchanged. The forecast form's end-to-end test adds a level of `90` and reads `levels: [90]`, an integer, back from `arcform.yaml`.
- The registry tests that list built production slots (`operator_ui`'s own, `palette_words`) take the two new names.

### Docs and changelog

- `docs/operation-forms.md`: the built production slots, and the reason each of these two starts from the Protocol.
- `docs/palette-search.md`: the list of built slots under each stage.
- `docs/pull-request-gate.md`: the nightly's new alarm target.
- `changelog.d/forecast-and-recommend-forms.md`.

## Calls made on the owner's behalf

Each is reversible.

1. **Both forms start from the Protocol, not from a table.** Each operator reads a Parquet file. A start that filled the file field with the table in front would name a file that does not exist. On a grid the form still suggests the front table's columns under each column field, and the Protocol's file assets under each file field.
2. **No default horizon.** arc gives none, and how far ahead to forecast is the analyst's question. The form opens with the field marked required and Enter keeps nothing until it is given.
3. **A default output path under `build/`**, where arc's own examples write, so the form opens with one fewer required field blank.
4. **The pin stops at the operators' merge**, since the next arc change is one Brightfield does not build against yet.
5. **The real run belongs to the nightly.** It resolves statsforecast and Surprise from the network through `uv`. A pull request's gate downloads nothing. The test fails, naming `uv`, when `uv` is not installed, and the hosted `nightly-network` workflow installs it, with the pinned DuckDB CLI arc runs SQL steps through.
6. **Operators arc added in the range get no slot here.** Each joins the window when its own reviewed slot is built.
7. **The shared form writes a list of numbers as numbers.** Without it the forecast form's interval levels cannot be kept. It changes every operator's form, for the better: no other built slot has a list of numbers.
