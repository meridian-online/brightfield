# Implementation plan: window forms for the eight join operations

Spec: `docs/superpowers/specs/2026-12-13-join-operation-forms-design.md`

## Task ordering and dependencies

- **Task 1 (shared infrastructure)** is a prerequisite for Tasks 2 through 9.
- **Tasks 2 through 9 (one per join operation)** are independent per-form slices that each add one `operation_ui/<op>.rs` module, wire its slot and `*_BUILT = true`, add its integration test in `crates/brightfield-shell/tests/operation_<op>.rs`, and register it in `crates/brightfield-shell/tests/shell.rs`.
- **Task 10 (docs fold and full verification)** runs after Tasks 2 through 9 land.

## Tasks

### Task 1: Shared join-form infrastructure (generated parser, key entries, dynamic reads reload)

- **Files:** `crates/brightfield-shell/src/generated.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-shell/src/operation_panel.rs`, `crates/brightfield-shell/src/window/operation_host.rs`, `crates/brightfield-shell/src/window/keys.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-keys/tests/data/keymap-research.md`, `crates/brightfield-shell/tests/operation_registry.rs`, `crates/brightfield-shell/tests/generated_any_operation.rs`.
- **Changes:**
  - Accept single-line `CREATE OR REPLACE TABLE "<step>" AS SELECT ...;` inside `generated::parse_any_generated` (needed for `merge-tables` reopen) and add unit + integration test coverage.
  - Add `other_tables: Vec<(String, Vec<String>)>` to `BegunWith` and `other_tables: &'a [(String, Vec<String>)]` to `FormCx`; populate it in `operation_host.rs` and generalise `reads_tables` reload so any draft changing `draft.reads` reopens `DraftReads` cleanly (and copies model tables when needed).
  - Add all eight operation key entries in `crates/brightfield-keys/src/operations.rs` with `*_BUILT = false`, update `operation_stage` and `an_operations_verb_is_its_long_name_and_writes_nothing`, update `keymap-research.md`, add `consume_token` arms for `c`, `d`, `g`, `n`, `p`, `shift-j` in `window/keys.rs`, and update `each_built_operation_is_filed_under_its_stage` in `tests/operation_registry.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo test -p brightfield-keys && cargo nextest run -p brightfield-shell --test shell operation_registry:: operation_availability:: generated_any_operation::` (~30s). Expected: all tests pass.

### Task 2: `join-positional` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/join_positional.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_join_positional.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_join_positional:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 3: `set-operation` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/set_operation.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_set_operation.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_set_operation:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 4: `compare-tables` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/compare_tables.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_compare_tables.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_compare_tables:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 5: `join-range` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/join_range.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_join_range.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_join_range:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 6: `join-fuzzy` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/join_fuzzy.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_join_fuzzy.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_join_fuzzy:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 7: `group-matches` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/group_matches.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_group_matches.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_group_matches:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 8: `merge-tables` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/merge_tables.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_merge_tables.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_merge_tables:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 9: `pick-survivor` window form and tests

- **Files:** `crates/brightfield-shell/src/operation_ui/pick_survivor.rs`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/tests/operation_pick_survivor.rs`, `crates/brightfield-shell/tests/shell.rs`.
- **Verification:** `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo nextest run -p brightfield-shell --test shell operation_pick_survivor:: operation_registry:: operation_availability::` (~25s). Expected: all tests pass.

### Task 10: Fold spec/plan into `docs/operation-forms.md`, run cross-cutting shell tests, open PR, run gate and branch review

- **Files:** `docs/operation-forms.md`, remove `docs/superpowers/specs/2026-12-13-join-operation-forms-design.md` and `docs/superpowers/plans/2026-12-13-join-operation-forms.md`.
- **Verification:**
  - `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo xtask ci --step shell-test-suites && cargo xtask ci --step comment-citations` (~20s)
  - `cargo nextest run -p brightfield-shell --test shell operation_registry:: operation_availability:: operation_descriptions:: operation_from_a_word:: overlay_wiring:: ribbon:: palette_words:: spine_pick:: generated_any_operation:: operation_join_positional:: operation_set_operation:: operation_compare_tables:: operation_join_range:: operation_join_fuzzy:: operation_group_matches:: operation_merge_tables:: operation_pick_survivor::` (~90s)
  - `cargo xtask gate <pr>` (~3-5 min) + `roborev review --branch --wait` + `gh pr checks <pr> --watch`.
