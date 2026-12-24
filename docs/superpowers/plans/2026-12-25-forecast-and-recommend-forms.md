# Forms for forecasting a time series and recommending items: plan

Spec: `docs/superpowers/specs/2026-12-25-forecast-and-recommend-forms-design.md`.

Tasks run in order: 2 needs 1's pin, 3 needs 2's slots, 4 describes what 1 to 3 built. One cargo command runs at a time, and it may wait for a build slot.

Before each commit: `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, and the task's own tests. After each commit: `cargo xtask ci --step comment-citations`.

## Task 1: move the arc pin

Move `rev` on `arc` in the root `Cargo.toml` from `5e2bc2542a268bd71f6d8470ee8e107a079e7edd` to `aeb169f92f4f4508c7519ce4e96edb28893ff15e`, and `Cargo.lock` with it (README, "The arcform dependency"). Then fix what the new arc turns up:

- compile errors from arc's API across the 25 commits;
- each registry, and each test that enumerates arc's catalogue, takes the operations and operators the range adds as **not built** (`crates/brightfield-keys/src/operations.rs`: `all_operation_entries`, `all_operator_entries` and their `*_BUILT` constants; `crates/brightfield-shell/src/operation_ui/mod.rs`; `crates/brightfield-shell/tests/operation_registry.rs`; counts in `docs/operation-forms.md` when a test holds them);
- `crates/brightfield-shell/src/beyond_edition.rs` `OPERATORS` when a test holds it to arc's catalogue;
- fixtures a stricter arc refuses;
- a transitive dependency the resolver floats above the toolchain pin, pinned back with `cargo update --precise`; a moved `sqlparser` or `duckdb` moved in the workspace with it.

Verification (each expected to pass):

- `cargo xtask ci --step clippy` (a workspace build of every target, several minutes cold)
- `cargo nextest run -p brightfield-keys -p brightfield-protocol -p xtask`
- `cargo nextest run -p brightfield-shell --lib`
- `cargo nextest run -p brightfield-shell --test shell operation_registry:: palette_words:: operator_form_flow:: overlay_wiring::`
- `cargo xtask ci --step deny` when `Cargo.lock` gained crates

## Task 2: the two slots

- `crates/brightfield-shell/src/operator_form.rs`: the list widget (`draw_string_array_widget`) has no text buffer; it redraws its rows from the draft's value each frame, and today writes every row, a blank one included, as a string. It keeps that shape and writes each row in the type the schema's `items.type` declares: an `integer` or `number` row that reads as one is written as a JSON number, and a row that does not (blank, or `abc`) stays in the value as the text typed, so it is still on screen at the next draw, with a fault recorded under the field (`with.<path>` in `parse_errors`, cleared when every row reads or the list empties). String lists are unchanged. Put the conversion in a pure function with unit tests: `90`, `95` under integer items give `[90, 95]`; `abc` and a blank row stay as text with a fault; `0.5` under number items gives `0.5`; a string list is unchanged.
- `crates/brightfield-shell/src/operator_ui/statsforecast.rs` and `surprise.rs`, each a `static UI: OperatorUi` with `slot()`, after `convert_charset.rs`, with the values in the spec's table (`OperatorStart::Protocol`, `Stage::Model`, no `field_widget`, a default `out`, a fixed step name). Pick each icon from the Tabler names the ribbon already draws.
- List both in `operator_ui::OPERATORS` after the existing slots, and declare `op-statsforecast` and `op-surprise` built in `brightfield-keys`' `all_operator_entries`, with arc's catalogue title as the label and a one-sentence help. Add "Surprise" to the label test's list of names if the sentence-case rule refuses it.
- `beyond_edition::OPERATORS`: `("statsforecast", Some("uv"))`, `("surprise", Some("uv"))`.
- Unit tests in each slot file: the defaults; a blank draft fails `arc::spec::check_operator_with`; a filled draft passes; for `surprise`, `pairs` without `predictions` is refused if arc refuses it.
- Update the tests that list built production slots: `operator_ui::tests::default_production_built_slots_match_registered_operators`, and `registered_operator_slot_interleaves_seamlessly_under_its_stage` in `tests/palette_words.rs`, which also checks each row sits under Model and is the first result for a word of arc's that no other command holds ("ARIMA", "Collaborative filtering").

Verification (each expected to pass):

- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --lib operator_ui:: beyond_edition:: operator_form::`
- `cargo nextest run -p brightfield-shell --test shell palette_words:: operation_registry:: overlay_wiring:: operator_form_flow::`
- `cargo nextest run -p brightfield-shell --features managed-edition --test managed beyond_edition::`

## Task 3: the end-to-end test and the nightly's run

- `crates/brightfield-shell/tests/operator_forecast_recommend_forms.rs`, declared in `tests/shell.rs` (see `docs/shell-tests.md`), modelled on `tests/operator_column_forms.rs` and `tests/operator_form_flow.rs`:
  - `the_forecast_form_is_found_kept_and_saved` and `the_recommend_form_is_found_kept_and_saved`: open a trusted, writable Protocol, find the row in the palette by arc's word, start it, assert the form shows the operator's title and its default `out`, assert Enter keeps nothing while a required field is blank, fill the fields, keep with Enter, Save, and read the `op:` step and its `with:` back from `arcform.yaml`. The forecast test also adds a level of `90` through the list's + Add and reads `levels: [90]` back as an integer.
  - `#[ignore]`d `the_saved_forecast_and_recommend_steps_run_through_uv`: writes `build/sales.parquet` and `build/ratings.parquet` with DuckDB (the shapes arc's own end-to-end test uses: 24 months of one shop, six viewers over three films), saves both steps through the forms' save path, runs the Protocol, and asserts the forecast file holds `horizon` rows with a `forecast` column and the recommendation file one row for each viewer. The ignore reason names `uv` and the network, and the test fails with a message naming `uv` when it is not on `PATH`.
- `scripts/nightly-network.sh`: a header entry under ALARM and an alarm target `forecast_recommend_run|-p brightfield-shell --test shell|operator_forecast_recommend_forms::the_saved_forecast_and_recommend_steps_run_through_uv|1`.
- `.github/workflows/nightly-network.yml`: install `uv` before the network step, and fetch the pinned DuckDB CLI and export it as `ARC_DUCKDB_BIN` as `test.yml` does, since arc needs the CLI to run a Protocol that holds a SQL step.

Verification:

- `cargo nextest run -p brightfield-shell --test shell operator_forecast_recommend_forms::` expected: 2 passed, 1 skipped.
- `cargo test --locked -p brightfield-shell --test shell -- operator_forecast_recommend_forms::the_saved_forecast_and_recommend_steps_run_through_uv --exact --ignored --test-threads=1` expected: 1 passed. Needs `uv` and the network; the first run resolves packages and takes a few minutes.

## Task 4: docs, changelog, fold

- `docs/operation-forms.md`: the built production slots in "The parts" and decision 4, the reason these two start from the Protocol, no default horizon, and the default `out`.
- `docs/palette-search.md`: built slots under each stage.
- `docs/pull-request-gate.md`: the nightly's alarm target that runs both steps through `uv`.
- `changelog.d/forecast-and-recommend-forms.md`, per `changelog.d/README.md`.
- Delete this plan and its spec once the docs hold their rulings.

Verification:

- `cargo xtask ci --step changelog-entries` and `--step comment-citations`: pass.
- `cargo xtask ci`: the full list, before the pull request opens.
