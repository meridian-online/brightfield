# Window operation forms for SQL modelling operations

## Goals

Expose all nine DuckDB core-SQL analytical and modelling operations from arc's catalogue in Brightfield's window, following `docs/operation-forms.md` and the live-preview pattern of the existing operation forms:

1. `find-similar` ("Find similar rows")
2. `find-outliers` ("Find outliers")
3. `find-itemsets` ("Find items that occur together")
4. `evaluate-model` ("Evaluate a model")
5. `build-features` ("Build features for a model")
6. `walk-graph` ("Analyse a network")
7. `fit-regression` ("Fit a regression")
8. `classify-neighbours` ("Classify by nearest neighbours")
9. `resample-series` ("Resample a time series")

Each operation starts from its Grid shortcut, a column header's menu, the Model ribbon tab, the Data menu, and the command palette (matching by catalogue title, long name, sentence, or alias). `classify-neighbours` requires a second table (`train`), so it opens the spine pick first (`Start::Spine { role: "train" }`). `find-similar` has an optional second table (`other`), so it starts directly in its form over the current table (self-comparison) and offers an inline candidate-table picker from the Protocol's other tables. Every form draws in the inspector's Operation section with bounded scrollable lists (`operation_ui/form.rs`), clears mode-forbidden parameters on mode switches, previews arc's generated SQL live on `WarmPreview`, keeps an unsaved step on `Enter`, saves through `arc operation record`, and reopens cleanly as an unrun generated step.

## Non-goals

- Adding SQL generation in Brightfield: every preview and Save uses arc's own SQL model.
- Bumping the pinned `arc` dependency (the pinned commit already ships all nine operations).
- Changing existing Shape or Join operation forms, their shortcuts, or the spine pick's ranking rules.
- Changing `generated::parse_any_generated` (all nine operations emit plain `CREATE OR REPLACE TABLE` or `BEGIN TRANSACTION; CREATE OR REPLACE TABLE ... ALTER TABLE ... RENAME COLUMN ...; COMMIT;`, both already accepted).

## Shared infrastructure changes

1. **Dynamic upstream table reload and `other_tables` on `BegunWith` / `FormCx`:** Generalise `operation_host.rs`'s `patch_reads_tables` tracking to `reads_tables` for every non-Grid-patch draft so selecting or clearing an optional table role (`find-similar`'s optional `other` table) reopens `DraftReads` over the updated upstream tables. Carry `other_tables: Vec<(String, Vec<String>)>` on `BegunWith` (populated from `OperationContext::tables` excluding the table in front and, on correction, the base table) and expose `other_tables: &'a [(String, Vec<String>)]` on `FormCx` without changing `Begin`.
2. **Required non-`table` role check in `tests/operation_availability.rs`:** Update `each_operations_declared_needs_match_what_arc_says_it_reads` to find any required table role other than `"table"` (instead of only `"other"`), so `classify-neighbours`'s required `"train"` role matches `Condition::AnotherTable` cleanly.
3. **Key registry, stage mapping, and token dispatch:** Register all nine operations in `crates/brightfield-keys/src/operations.rs` in arc's order (after `cluster-values`), file all nine under `Stage::Model` in `operation_stage` (matching `arc operation describe`), update `each_built_operation_is_filed_under_its_stage` in `tests/operation_registry.rs`, add `consume_unshifted` arms for the new bare Grid keys (`a`, `b`, `q`, `t`, `[`, `]`) and tighten `u` and `x` to `consume_unshifted` in `crates/brightfield-shell/src/window/keys.rs`, support `[` and `]` in test harnesses (`tests/support/operations.rs` and `tests/support/scenes.rs`), and document the nine keys in `crates/brightfield-keys/tests/data/keymap-research.md`.
4. **Form helper additions in `operation_ui/form.rs`:** Add a compact `bool_toggle` helper (wrapping `egui::Checkbox` with `ui_font()` and primary ink) and a `is_temporal_column` helper (detecting DuckDB `DATE`/`TIMESTAMP*` storage or `datetime.` FineType labels) shared across the modelling forms.

## Per-operation design

| Operation | Key | Needs | Starts | Step name | Defaults and mode rules |
|---|---|---|---|---|---|
| `find-similar` | `[` | `NEEDS_TABLE` | Cell, Header Menu | `<table>_similar` | `id_column` = first ID/non-numeric column (else first); `columns` = up to 4 numeric columns excluding `id_column`; `metric = euclidean`, `mode = nearest`, `k = 5`; inline optional `other` table picker from `FormCx::other_tables` (clearing `other` clears `other_id_column` and `other_columns`); switching `mode` to `pairwise` clears `k`; toggling `vector = true` trims `columns` (and `other_columns`) to 1 |
| `find-outliers` | `a` | `NEEDS_COLUMN` | Cell, Header Menu | `<table>_outliers_<column>` | `column` = cursor column if numeric (or no facts), else first numeric column, else cursor; `method = iqr` (`iqr`, `zscore`, `modified_zscore`), optional `threshold` with method-specific hint (`1.5`/`3.0`/`3.5`), optional `partition_by`, `action = flag` (`flag`, `keep_outliers`, `drop_outliers`); switching away from `flag` clears `flag_column` and `score_column` |
| `find-itemsets` | `b` | `NEEDS_TABLE` | Cell, Header Menu | `<table>_itemsets` | Requires >= 2 columns; `transaction_column` prefers ID/order/basket column else first; `item_column` prefers cursor else distinct column (kept disjoint by swapping); `mode = pairs` (`pairs`, `rules`); `min_count`, `min_support`, `min_confidence` (cleared off `rules`), `min_lift`, `normalise` toggle |
| `evaluate-model` | `q` | `NEEDS_TABLE` | Cell, Header Menu | `<table>_evaluated` | Requires >= 2 columns; `actual_column` / `predicted_column` heuristic picks kept disjoint and removed from `group_by`; `task = classification` (`classification`, `confusion_matrix`, `regression`, `roc_curve`); entering `confusion_matrix`/`regression` clears `positive_label`; entering `roc_curve` clears `group_by` and seeds `positive_label = "1"` if empty |
| `build-features` | `x` | `NEEDS_TABLE` | Cell, Header Menu | `<table>_features` | Opens in `scale` mode with numeric/cursor `columns` so preview starts live; supports all 5 modes (`scale`, `encode`, `lag_roll`, `weight_rows`, `bin`), clearing every mode-forbidden key on switch; `scale` clears `partition_by` on `log1p`; `encode` defaults to `frequency` on mode switch and toggles cleanly with `one_hot` (`categories`/`prefix` vs `into`); `lag_roll` seeds `order_by` and `lags = "1"`; `bin` seeds `buckets = "4"` |
| `walk-graph` | `u` | `NEEDS_TABLE` | Cell, Header Menu | `<table>_graph` | Requires >= 2 columns; opens in `degree` mode on `source_column` and `target_column` so preview starts live without guessing a `start` literal; supports all 5 modes (`reachability`, `hierarchy_paths`, `closure`, `rollup`, `degree`), clearing every mode-forbidden parameter and seeding disjoint required columns (`source_column`/`target_column` or `id_column`/`parent_column`/`value_column`) on switch |
| `fit-regression` | `y` | `NEEDS_TABLE` | Cell, Header Menu | `<table>_regression_<target>` | Requires >= 2 columns; `target_column` = cursor if numeric else first numeric else first; `predictor_column` = distinct numeric else distinct column (kept disjoint and excluded from `group_by`); `output = summary` (`summary`, `predict`); switching to `summary` clears `predicted_column` and `residual_column` |
| `classify-neighbours` | `]` | `NEEDS_CLASSIFY_NEIGHBOURS` (`AnotherTable`) | Spine (`train`), Cell, Header Menu | `<table>_classified_<train>` | Picks `train` table in spine; proposes `label_column` on `train` (preferring label/class/target/non-shared/non-numeric/last column) and shared numeric `features` disjoint from `label_column` (seeding `train_features` when feature names differ); `task` (`classify`/`regress`), `k`, `metric`, `weights`, `standardise`, `prediction_column` |
| `resample-series` | `t` | `NEEDS_TABLE` | Cell, Header Menu | `<table>_resampled_<value>` | Requires >= 2 columns; `time_column` prefers temporal/date column else first; `value_column` prefers numeric cursor else distinct numeric else distinct column; opens in `bucket` (`interval = "1 day"`) on temporal tables and `difference` (`transform = diff`) otherwise so preview starts live; supports all 5 modes (`bucket`, `fill_gaps`, `difference`, `decompose`, `autocorrelation`), clearing every mode-forbidden key, clearing `fill = none` in `fill_gaps`, and clearing `lag`/`window` across `difference` transforms |

## Calls made on the owner's behalf

All calls below are reversible without changing what gets built:

- **Grid shortcuts:** `[` (`find-similar`, vector literal), `a` (`find-outliers`, anomaly, paired with `shift-a`), `b` (`find-itemsets`, basket, paired with `shift-b`), `q` (`evaluate-model`, quality, paired with `shift-q`), `x` (`build-features`, feature matrix X, paired with `shift-x`), `u` (`walk-graph`, graph node u, paired with `shift-u`), `y` (`fit-regression`, regress y on x, paired with `shift-y`), `]` (`classify-neighbours`, paired beside `[` for vector distance), and `t` (`resample-series`, time series, paired with `shift-t`). Every bare key refuses a held Shift so shifted operations never collide, and none of the nine keys overlaps the parallel join-operation forms branch (`p`, `n`, `d`, `r`, `z`, `g`, `shift-j`, `c`).
- **Stage placement:** All nine operations sit under `Stage::Model` in the ribbon and Data menu, matching `arc operation describe`'s `"stage": "model"`.
- **Optional `other` table in `find-similar`:** Because `other` is optional in arc, `find-similar` starts directly in its form for single-table self-similarity without forcing a spine pick, and offers an inline candidate-table picker populated from `FormCx::other_tables`.
- **Live-preview opening modes:** `walk-graph` opens in `degree` mode (no required `start` expression to guess), `resample-series` opens in `bucket` (`1 day`) when `time_column` is temporal and `difference` otherwise, `build-features` opens in `scale` (and defaults to `frequency` when switching into `encode`), and `evaluate-model` opens in `classification`, so every form previews live on first open over ordinary tables.
