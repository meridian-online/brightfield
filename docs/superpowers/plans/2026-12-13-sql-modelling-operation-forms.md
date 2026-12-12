# Plan: Window operation forms for SQL modelling operations

Spec: `docs/superpowers/specs/2026-12-13-sql-modelling-operation-forms-design.md`

## Tasks

### Task 1: Shared infrastructure (host table reload, `other_tables`, form helpers, availability check, key dispatch)
- Carry `other_tables: Vec<(String, Vec<String>)>` on `BegunWith` and `other_tables: &'a [(String, Vec<String>)]` on `FormCx` (`operation_ui/mod.rs`, `operation_panel.rs`, `window/operation_host.rs`).
- Generalise `patch_reads_tables` to `reads_tables` in `window/operation_host.rs` so toggling optional table roles reloads `DraftReads` cleanly.
- Add `bool_toggle` and `is_temporal_column` helpers in `operation_ui/form.rs`.
- Update `tests/operation_availability.rs` to detect any required non-`"table"` table role (handling `classify-neighbours`'s required `train` role).
- Update `window/keys.rs` (`consume_unshifted` for `a`, `b`, `q`, `t`, `u`, `x`, `[`, `]`) and test harnesses (`tests/support/operations.rs`, `tests/support/scenes.rs`) so `[` and `]` dispatch cleanly.
- Verify: `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_registry:: operation_availability::` (all existing tests pass).

### Task 2: `find-similar` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/find_similar.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `find-similar` (`[`, `Stage::Model`, `NEEDS_TABLE`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_find_similar.rs` covering single-table nearest/pairwise preview, mode/vector switching, optional `other` table comparison, header menu/palette/key starts, Keep, Save, and reopen; register in `tests/shell.rs` and update `tests/operation_descriptions.rs` & `tests/operation_registry.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_find_similar:: operation_registry:: operation_availability::`.

### Task 3: `find-outliers` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/find_outliers.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `find-outliers` (`a`, `Stage::Model`, `NEEDS_COLUMN`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_find_outliers.rs` covering `iqr`/`zscore`/`modified_zscore`, `flag`/`keep_outliers`/`drop_outliers`, clearing `flag_column`/`score_column` off `flag`, header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_find_outliers:: operation_registry::`.

### Task 4: `find-itemsets` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/find_itemsets.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `find-itemsets` (`b`, `Stage::Model`, `NEEDS_TABLE`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_find_itemsets.rs` covering `pairs`/`rules`, clearing `min_confidence` on `pairs`, `normalise` toggle, header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_find_itemsets:: operation_registry::`.

### Task 5: `evaluate-model` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/evaluate_model.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `evaluate-model` (`q`, `Stage::Model`, `NEEDS_TABLE`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_evaluate_model.rs` covering `classification`, `confusion_matrix`, `regression`, `roc_curve` (clearing `positive_label`/`group_by` per task), header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_evaluate_model:: operation_registry::`.

### Task 6: `build-features` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/build_features.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `build-features` (`x`, `Stage::Model`, `NEEDS_TABLE`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_build_features.rs` covering `scale` (and `log1p` clearing `partition_by`), `encode` (`frequency`/`one_hot`), `lag_roll`, `weight_rows`, `bin`, header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_build_features:: operation_registry::`.

### Task 7: `walk-graph` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/walk_graph.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `walk-graph` (`u`, `Stage::Model`, `NEEDS_TABLE`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_walk_graph.rs` covering `degree`, `reachability`, `hierarchy_paths`, `closure`, `rollup` (with mode-forbidden clearing), header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_walk_graph:: operation_registry::`.

### Task 8: `fit-regression` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/fit_regression.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `fit-regression` (`y`, `Stage::Model`, `NEEDS_TABLE`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_fit_regression.rs` covering `summary` and `predict` (clearing `predicted_column`/`residual_column` off `predict`), header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_fit_regression:: operation_registry::`.

### Task 9: `classify-neighbours` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/classify_neighbours.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `classify-neighbours` (`]`, `Stage::Model`, `NEEDS_CLASSIFY_NEIGHBOURS`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_classify_neighbours.rs` covering spine pick for `train`, `classify`/`regress`, `metric`/`weights`/`standardise`, header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_classify_neighbours:: operation_registry:: operation_availability:: spine_pick::`.

### Task 10: `resample-series` form, key entry, and end-to-end tests
- Add `crates/brightfield-shell/src/operation_ui/resample_series.rs` with unit tests, wire slot in `operation_ui/mod.rs`.
- Register `resample-series` (`t`, `Stage::Model`, `NEEDS_TABLE`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Add `crates/brightfield-shell/tests/operation_resample_series.rs` covering `bucket`, `fill_gaps`, `difference`, `decompose`, `autocorrelation` (including temporal vs non-temporal defaults and mode-forbidden clearing), header menu/palette/key starts, Keep, and Save; register in `tests/shell.rs`.
- Verify: `cargo nextest run -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_resample_series:: operation_registry::`.

### Task 11: Fold docs, sweep tests, full gate, and ready pull request
- Fold spec and plan rulings into `docs/operation-forms.md` (update counts, key list, and add decision item for the nine SQL modelling forms) and delete `docs/superpowers/specs/2026-12-13-sql-modelling-operation-forms-design.md` and `docs/superpowers/plans/2026-12-13-sql-modelling-operation-forms.md`.
- Extend `tests/operation_descriptions.rs` with parameter shapes for all nine SQL modelling operations.
- Run deferred `brightfield-shell` sweep tests: `operation_registry::`, `operation_availability::`, `operation_descriptions::`, `keys_answered::`, `menu_commands::`, `ribbon::`, `ribbon_keys::`, `palette_words::`, `overlay_wiring::`, `spine_pick::`, `generated_any_operation::`, plus all nine `operation_*::` tests.
- Run `cargo xtask ci --step fmt`, `--step clippy`, `--step comment-citations`, `--step shell-test-suites`, push, open PR, run `cargo xtask gate <pr>`, run `roborev review --branch --wait`, link PR in Forge, and set `work.ready_to_merge`.
