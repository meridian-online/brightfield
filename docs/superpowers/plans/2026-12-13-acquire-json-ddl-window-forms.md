# Implementation plan: acquire, JSON source listing, and DDL window forms

Design spec: `docs/superpowers/specs/2026-12-13-acquire-json-ddl-window-forms-design.md`

## Task 1: Bump arc dependency and add shared acquisition/DDL preview and parser infrastructure

- Bump `arc` rev in `Cargo.toml` to `f98721b007ed3143976743144b17b2e27157daad` and update `Cargo.lock`.
- Add the four new operation slots (`read-delimited`, `list-files`, `generate-rows`, `manage-ddl`) to `operation_ui::OPERATIONS` (initially `unbuilt`).
- Add `PreviewOp::ReadDelimited`, `PreviewOp::ListFiles`, `PreviewOp::Ddl`, view-aware `made_its_table`, and bounded local/DDL preview helpers in `crates/brightfield-engine/src/preview.rs`.
- Extend `crates/brightfield-shell/src/generated.rs` (`parse_any_generated`, `chain_of`, `read_steps`) for `SELECT setseed(...)`, parenthesised `CREATE OR REPLACE TABLE (...)`, `read-delimited`, `list-files`, and `manage-ddl`.
- Extend `TypedSource::protocol_dir`, `typed_sql::tables_read`, `operation_ui/reads.rs`, and `window/operation_host.rs` so local acquisition drafts and mutating DDL drafts preview safely and track referenced tables.
- Wire `Stage::Connect` operations into `brightfield-keys/src/operations.rs` (`operation_stage`) and `brightfield-keys/src/menus.rs` (`Protocol` menu).
- Update `operation_descriptions.rs` and `operation_registry.rs` (`Stage::Connect` expectation).

**Verification:**
- `cargo xtask ci --step fmt && cargo xtask ci --step clippy`
- `cargo nextest run -p brightfield-engine --test preview_model --test warm_preview`
- `cargo nextest run -p brightfield-shell --test shell operation_descriptions:: operation_registry:: generated_any_operation::`

## Task 2: List, preview, and add `.json` and `.ndjson` files in the sources browser

- Add `Reader::Json` to `crates/brightfield-engine/src/sources.rs` and `FileReader::Json` to `crates/brightfield-engine/src/preview.rs`.
- Update `crates/brightfield-shell/src/own_files.rs` for `Reader::Json` persistence in `.sources.json`.
- Update `crates/brightfield-shell/src/sources_browser.rs` (`Kind::of_file`) to classify `.json` and `.ndjson` as `Kind::Data` without modifying `data_file::OPENABLE_EXTENSIONS`.
- Update `generated::read_file_op` and existing tests to preview local `.json`/`.ndjson` `read-file` steps.
- Add unit and integration tests for `.json` and `.ndjson` in `brightfield-engine/tests/sources.rs`, `sources_browser.rs`, `tests/sources_browser_view.rs`, and `tests/operation_read_file.rs`.

**Verification:**
- `cargo nextest run -p brightfield-engine --test sources`
- `cargo nextest run -p brightfield-shell --test shell sources_browser_view:: operation_read_file:: scripted_open:: generated_any_operation::`

## Task 3: Add `read-delimited` window form

- Register `read-delimited` (`r`, `NEEDS_PROTOCOL`, `Stage::Connect`) in `crates/brightfield-keys/src/operations.rs` and `keymap-research.md`.
- Implement `crates/brightfield-shell/src/operation_ui/read_delimited.rs` with delimited and fixed-width modes, mode-forbidden argument clearing, bounded `columns`/`fields` editors, and live preview.
- Wire into `operation_ui/mod.rs` and add `crates/brightfield-shell/tests/operation_read_delimited.rs` (registered in `tests/shell.rs`).

**Verification:**
- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --test shell operation_read_delimited:: operation_registry:: operation_availability::`

## Task 4: Add `list-files` window form

- Register `list-files` (`d`, `NEEDS_PROTOCOL`, `Stage::Connect`) in `crates/brightfield-keys/src/operations.rs`, add `consume_unshifted` for `"d"` in `window/keys.rs`, and add its score row in `keymap-research.md`.
- Implement `crates/brightfield-shell/src/operation_ui/list_files.rs` with default `path = "*"`, optional `min_size`/`max_size`, `include_content` toggle, and live preview.
- Wire into `operation_ui/mod.rs` and add `crates/brightfield-shell/tests/operation_list_files.rs` (registered in `tests/shell.rs`).

**Verification:**
- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --test shell operation_list_files:: operation_registry:: operation_availability::`

## Task 5: Add `generate-rows` window form

- Register `generate-rows` (`g`, `NEEDS_PROTOCOL`, `Stage::Connect`) in `crates/brightfield-keys/src/operations.rs`, add `consume_unshifted` for `"g"` in `window/keys.rs`, and add its score row in `keymap-research.md`.
- Implement `crates/brightfield-shell/src/operation_ui/generate_rows.rs` supporting `series`, `dates`, `repeat`, and `values` modes with live preview defaults and bounded editors.
- Wire into `operation_ui/mod.rs` and add `crates/brightfield-shell/tests/operation_generate_rows.rs` (registered in `tests/shell.rs`).

**Verification:**
- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --test shell operation_generate_rows:: operation_registry:: operation_availability::`

## Task 6: Add `manage-ddl` window form

- Register `manage-ddl` (`t`, `NEEDS_PROTOCOL`, `Stage::Shape`) in `crates/brightfield-keys/src/operations.rs`, add `consume_unshifted` for `"t"` in `window/keys.rs`, and add its score row in `keymap-research.md`.
- Implement `crates/brightfield-shell/src/operation_ui/manage_ddl.rs` supporting all 8 DDL actions and 10 `alter_table` sub-actions, clearing forbidden args on switches, with live/isolated previews and bounded column editors.
- Wire into `operation_ui/mod.rs` and add `crates/brightfield-shell/tests/operation_manage_ddl.rs` (registered in `tests/shell.rs`).

**Verification:**
- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --test shell operation_manage_ddl:: operation_registry:: operation_availability::`

## Task 7: Fold docs, clean up spec/plan, run gate, and ready pull request

- Fold the design rulings and reversible calls into `docs/operation-forms.md` and remove `docs/superpowers/` spec and plan files.
- Run `cargo xtask ci --step fmt`, `--step clippy`, `--step comment-citations`, and all touched test suites (including `ribbon`, `sources_browser_view`, `operation_*`, `scripted_open`, `generated_any_operation`).
- Push branch, open pull request, run `cargo xtask gate <pr>` and `roborev review --branch --wait`, link PR to Kata in Kenn Forge, set Kata metadata, and verify merge disposition with `envoy_floor.py`.
