# File-Publishing Sink Forms and Parquet Export Operator Slot Implementation Plan

> **For agentic workers:** Follow the spec in `docs/superpowers/specs/2026-12-26-file-publishing-sink-forms-and-parquet-export-design.md`. Write failing unit/integration tests first where appropriate, keep commits focused, and run `cargo xtask ci --step fmt`, `--step clippy`, touched tests, and `--step comment-citations` after committing.

**Goal:** Implement the four file-publishing SQL sink forms (`write-file`, `write-delimited`, `write-json`, `write-columnar`) and the `parquet_export` operator slot (`parquet_export@1`) in Brightfield's window, with full end-to-end tests, documentation folded into `docs/operation-forms.md`, and a changelog entry.

**Architecture:** All four SQL sink operations register in `brightfield-keys` under `Stage::Publish` as unbound (`binding_specs: Vec::new()`) `NEEDS_TABLE` commands and in `brightfield-shell`'s `operation_ui::OPERATIONS` using `Start::DestinationModal` + `destination_picker::draft_field`. `parquet_export` flips `OP_PARQUET_EXPORT_BUILT = true` in `brightfield-keys` and registers in `operator_ui::OPERATORS` with `OperatorStart::Table { role: "input" }` and `destination_picker::operator_field` on `dest` and `descriptor_out`.

**Tech Stack:** Rust, `egui`, `brightfield-keys`, `brightfield-shell`, `arc` (pinned at `972d247b`), `cargo-nextest`, `cargo xtask ci`.

---

## Task Dependency Graph

- **Task 1** (Keys & registry support for Publish sink operations and `parquet_export`) -> blocks **Tasks 2, 3, 4, 5, 6**
- **Task 2** (`write-file` form + tests) -> depends on Task 1
- **Task 3** (`write-delimited` form + tests) -> depends on Task 1
- **Task 4** (`write-json` form + tests) -> depends on Task 1
- **Task 5** (`write-columnar` form + tests) -> depends on Task 1
- **Task 6** (`parquet_export` operator slot + tests) -> depends on Task 1
- **Task 7** (Update existing registry/palette/overlay/operator-flow tests + full regression sweep) -> depends on Tasks 2, 3, 4, 5, 6
- **Task 8** (Fold rulings into `docs/operation-forms.md`, add changelog entry, delete spec and plan, final verification) -> depends on Task 7

Note: Tasks 2, 3, 4, 5, and 6 touch distinct new files (`operation_ui/write_*.rs`, `operator_ui/parquet_export.rs`, and their test files) plus small registration lines in `operation_ui/mod.rs`, `operator_ui/mod.rs`, and `tests/shell.rs`. They can be implemented sequentially or in parallel with clean registration merges; running one `cargo` command at a time per session avoids slot contention.

---

### Task 1: Wire `brightfield-keys` for unbound Publish operations and `parquet_export`

**Files:**
- Modify: `crates/brightfield-keys/src/operations.rs`
- Modify: `crates/brightfield-keys/src/registry.rs`
- Modify: `crates/brightfield-keys/src/menus.rs`

**Steps:**
1. In `crates/brightfield-keys/src/operations.rs`:
   - Add `unbound_entry(longname, label, needs, help) -> VerbEntry` with `tier: CommandTier::View`, `binding_specs: Vec::new()`, `scope_applicability: vec![Altitude::View]`, `drives: Drives::Navigation`, `status: VerbStatus::Built`, `reserved_reason: None`, `scores: None`.
   - Add `WRITE_FILE_BUILT = true` (`write-file`), `WRITE_DELIMITED_BUILT = true` (`write-delimited`), `WRITE_JSON_BUILT = true` (`write-json`), and `WRITE_COLUMNAR_BUILT = true` (`write-columnar`) using `unbound_entry` and `NEEDS_TABLE`, and include all four in `all_operation_entries()`.
   - Add `"write-file" | "write-delimited" | "write-json" | "write-columnar" => Some(Stage::Publish)` to `operation_stage`.
   - Flip `OP_PARQUET_EXPORT_BUILT = true`.
   - Update unit tests in `operations.rs`:
     - Add the four long names to `an_operations_verb_is_its_long_name_and_writes_nothing`, asserting `entry.binding_specs.len() <= 1` and `entry.is_bound() == entry.scores.is_some()` (checking score bounds when `Some`).
     - Update `with_test_operator_verbs_registers_and_restores_cleanly` to exercise an unbuilt Publish operator (`op-ducklake-publish`).
2. In `crates/brightfield-keys/src/registry.rs`:
   - Add `"Parquet"` and `"JSON"` to the proper-noun allow-list and comment in `every_verb_has_a_unique_label_in_sentence_case` so `"Export to Parquet"` and `"Write a JSON file"` pass sentence-case validation.
3. In `crates/brightfield-keys/src/menus.rs`:
   - Update `every_menu_command_is_a_built_verb_with_a_key` to exempt unbound operation verbs alongside operator verbs (`!crate::operations::is_operator_verb(longname) && !crate::operations::is_operation_verb(longname)`), while still asserting every menu command is registered and not reserved.
   - Add a unit test verifying `Data` menu includes `write-file`, `write-delimited`, `write-json`, `write-columnar`, and `op-parquet-export` with `asks: true`.

**Verification:**
- `cargo nextest run -p brightfield-keys` (expected: all `brightfield-keys` unit and provenance tests pass, ~5s).
- `cargo xtask ci --step fmt && cargo xtask ci --step clippy` (expected: clean, ~30s).

---

### Task 2: Implement `write-file` (`publish.file.auto`) form and end-to-end test

**Files:**
- Create: `crates/brightfield-shell/src/operation_ui/write_file.rs`
- Modify: `crates/brightfield-shell/src/operation_ui/mod.rs`
- Create: `crates/brightfield-shell/tests/operation_write_file.rs`
- Modify: `crates/brightfield-shell/tests/shell.rs`

**Steps:**
1. Create `crates/brightfield-shell/src/operation_ui/write_file.rs`:
   - Define `DESTINATION_OPTIONS` (`default_ext: "csv"`, `allow_directory: false`, `allow_remote: true`, `inside_only: false`).
   - Implement `begin` (requires `b.table`, returns `Err("Write a file needs a table.")` when absent, sets `draft.on`).
   - Implement extension helpers (`detected_format_note(path)` and `replace_format_extension(path, target_ext)`) with unit tests covering `.csv`, `.tsv`, `.json`, `.ndjson`, `.jsonl`, `.gz`, `.zst`, `.parquet`, remote URIs, and unknown extensions.
   - Implement `form` drawing `DESTINATION` via `destination_picker::draft_field`, quick format chips (`CSV`, `TSV`, `JSON`, `NDJSON`, `Parquet`), and the live detected-format note, returning `FormEvent::BrowseDestination` immediately when raised.
   - Export `pub fn ui() -> Option<&'static OperationUi>` with `Stage::Publish`, `icon: "file"`, `starts: &[Start::DestinationModal { default_ext: "csv", allow_directory: false, allow_remote: true }]`, `keeps: Keeps::OnEnter`, `name: NameRule { word: "written", from: By::Nothing, with_by: false }`.
2. Register `pub mod write_file;` and `("write-file", write_file::ui)` in `operation_ui/mod.rs`.
3. Create `crates/brightfield-shell/tests/operation_write_file.rs` and declare `mod operation_write_file;` in `tests/shell.rs`:
   - Test starting from the palette -> Destination modal -> live non-writing preview (verifying `exports/` not created) -> switching format to `.parquet` via chip -> Keep -> Save -> reopen -> Run -> verify Parquet output file readable and post-Run Inspector summary shown -> Edit step in place to `.tsv` -> verify stale state and updated output on second Run.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib operation_ui::write_file:: && cargo nextest run -p brightfield-shell --test shell -E 'test(/^operation_write_file::/)'` (expected: all pass, ~25s).

---

### Task 3: Implement `write-delimited` (`publish.file.delimited`) form and end-to-end test

**Files:**
- Create: `crates/brightfield-shell/src/operation_ui/write_delimited.rs`
- Modify: `crates/brightfield-shell/src/operation_ui/mod.rs`
- Create: `crates/brightfield-shell/tests/operation_write_delimited.rs`
- Modify: `crates/brightfield-shell/tests/shell.rs`

**Steps:**
1. Create `crates/brightfield-shell/src/operation_ui/write_delimited.rs`:
   - Implement `FixedField { column, width, align }` serde struct matching `arc`'s schema (`align` skipped when `"left"`).
   - Implement `switch_mode` clearing all nine delimited-only keys (`delimiter`, `header`, `quote`, `escape`, `quote_all`, `null_text`, `date_format`, `timestamp_format`, `partition_by`) when entering `fixed_width` and seeding starter `fields` from `cx.begin.columns`; clearing `mode` and `fields` when returning to `delimited`.
   - Implement `form`:
     - `DESTINATION` via `draft_field` with dynamic `directory = !fixed_width && !partition_by.is_empty()` and `allow_remote = !directory`.
     - `MODE` (`delimited` / `fixed width`).
     - In `delimited` mode: `DELIMITER` presets + custom field (`\t` handling), `header` toggle (`header_on`/`header_value`), `quote_all` toggle (`on_or_unset`), `quote`, `escape`, `null_text`, `COMPRESSION` (`auto`, `none`, `gzip`, `zstd`), `date_format`, `timestamp_format`, and bounded `PARTITION BY` checklist.
     - In `fixed_width` mode: bounded scrollable `fields` editor (column selector/input, positive integer `width` using egui temp buffer while focused, `left`/`right` align, remove button when > 1, `+ Add column`) and `COMPRESSION`.
   - Unit tests for `begin`, `switch_mode` cleanup, `FixedField` JSON round-trip, and whitespace delimiter preservation.
2. Register `pub mod write_delimited;` and `("write-delimited", write_delimited::ui)` in `operation_ui/mod.rs`.
3. Create `crates/brightfield-shell/tests/operation_write_delimited.rs` and declare `mod operation_write_delimited;` in `tests/shell.rs`:
   - Test delimited options (`;`, `header = false`, `quote_all = true`, `null_text`) -> Keep -> Save -> Run -> verify exact delimited text file on disk.
   - Test `fixed_width` mode switch (clearing delimited args, live single-column `line` preview) -> Keep -> Save -> Run -> verify exact padded fixed-width lines on disk.
   - Test `partition_by` local folder export -> Save -> Run -> verify partitioned folder written and directory summary shown.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib operation_ui::write_delimited:: && cargo nextest run -p brightfield-shell --test shell -E 'test(/^operation_write_delimited::/)'` (expected: all pass, ~30s).

---

### Task 4: Implement `write-json` (`publish.file.json`) form and end-to-end test

**Files:**
- Create: `crates/brightfield-shell/src/operation_ui/write_json.rs`
- Modify: `crates/brightfield-shell/src/operation_ui/mod.rs`
- Create: `crates/brightfield-shell/tests/operation_write_json.rs`
- Modify: `crates/brightfield-shell/tests/shell.rs`

**Steps:**
1. Create `crates/brightfield-shell/src/operation_ui/write_json.rs`:
   - Implement `begin` (requires `b.table`, sets `draft.on`).
   - Implement `form` drawing `DESTINATION` via `draft_field` (dynamic `directory = !partition_by.is_empty()`, `allow_remote = !directory`, `default_ext = if layout == "lines" { "ndjson" } else { "json" }`), `LAYOUT` (`auto (by name)`, `JSON array`, `JSON Lines (NDJSON)`), `COMPRESSION` (`auto`, `none`, `gzip`, `zstd`), `date_format`, `timestamp_format`, and bounded `PARTITION BY` checklist.
   - Export `ui()` with `Stage::Publish`, `icon: "code"`, `starts: &[Start::DestinationModal { default_ext: "json", allow_directory: true, allow_remote: true }]`, `keeps: Keeps::OnEnter`, `name: NameRule { word: "json", from: By::Nothing, with_by: false }`.
   - Unit tests for `begin`, layout/compression defaults, and partition directory options.
2. Register `pub mod write_json;` and `("write-json", write_json::ui)` in `operation_ui/mod.rs`.
3. Create `crates/brightfield-shell/tests/operation_write_json.rs` and declare `mod operation_write_json;` in `tests/shell.rs`:
   - Test JSON array export (palette -> modal -> preview -> Keep -> Save -> Run -> parse JSON array output on disk).
   - Test NDJSON (`layout = lines`) export and in-place Edit step switching layout.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib operation_ui::write_json:: && cargo nextest run -p brightfield-shell --test shell -E 'test(/^operation_write_json::/)'` (expected: all pass, ~25s).

---

### Task 5: Implement `write-columnar` (`publish.file.columnar`) form and end-to-end test

**Files:**
- Create: `crates/brightfield-shell/src/operation_ui/write_columnar.rs`
- Modify: `crates/brightfield-shell/src/operation_ui/mod.rs`
- Create: `crates/brightfield-shell/tests/operation_write_columnar.rs`
- Modify: `crates/brightfield-shell/tests/shell.rs`

**Steps:**
1. Create `crates/brightfield-shell/src/operation_ui/write_columnar.rs`:
   - Implement `begin` (requires `b.table`, sets `draft.on` and `draft.set("format", "avro".to_string())`).
   - Implement `set_format(draft, table_opt, next_format)`: sets `format`, clears `partition_by` unless `next_format == "delta"`, and updates `path` only when it matches one of the auto-generated default destinations (`exports/<slug>.avro`, `exports/<slug>.orc`, `exports/<slug>/`).
   - Implement `form` drawing `FORMAT` (`Avro`, `ORC`, `Iceberg`, `Delta`), calm format note (extension, local-only rules, ORC `column_0`/`column_1` notice), `DESTINATION` via `draft_field` with format-specific `directory` and `DestinationOptions`, conditional `PARTITION BY` checklist for `delta` only, and the Parquet pointer note.
   - Export `ui()` with `Stage::Publish`, `icon: "table"`, `starts: &[Start::DestinationModal { default_ext: "avro", allow_directory: true, allow_remote: true }]`, `keeps: Keeps::OnEnter`, `name: NameRule { word: "columnar", from: By::Name("format"), with_by: false }`.
   - Unit tests for `begin`, `set_format` cleanup (clearing `partition_by` off `delta`, updating default paths while preserving custom paths), and format-specific `DestinationOptions`.
2. Register `pub mod write_columnar;` and `("write-columnar", write_columnar::ui)` in `operation_ui/mod.rs`.
3. Create `crates/brightfield-shell/tests/operation_write_columnar.rs` and declare `mod operation_write_columnar;` in `tests/shell.rs`:
   - Test starting from palette -> Destination modal -> default `avro` format -> switching across `orc` (checking ORC column-naming note and path update), `iceberg`, and `delta` (with `partition_by`, then verifying switching back to `iceberg`/`avro` clears `partition_by`) -> verifying `arc` refuses remote URL on `orc` -> Keep -> Save -> Run for Avro and ORC (or Delta) and verifying output written on disk.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib operation_ui::write_columnar:: && cargo nextest run -p brightfield-shell --test shell -E 'test(/^operation_write_columnar::/)'` (expected: all pass, ~35s).

---

### Task 6: Implement `parquet_export` operator slot and end-to-end test

**Files:**
- Create: `crates/brightfield-shell/src/operator_ui/parquet_export.rs`
- Modify: `crates/brightfield-shell/src/operator_ui/mod.rs`
- Create: `crates/brightfield-shell/tests/operator_parquet_export.rs`
- Modify: `crates/brightfield-shell/tests/shell.rs`

**Steps:**
1. Create `crates/brightfield-shell/src/operator_ui/parquet_export.rs`:
   - `defaults`: seeds `dest` with `destination_picker::default_destination(&slug_step_name(table), "parquet", false)`.
   - `field_widget`: handles `"dest"` (`operator_field(..., "parquet", false)`) and `"descriptor_out"` (`operator_field(..., "json", false)`).
   - `step_name`: `slug_step_name(&format!("export_{table}"))` from `draft.with["input"]`.
   - `UI`: `op_name: "parquet_export"`, `op_ref: "parquet_export@1"`, `verb: "op-parquet-export"`, `stage: Stage::Publish`, `icon: "download"`, `start: OperatorStart::Table { role: "input" }`, `binding_specs: &[]`, `follow: None`.
   - Unit tests verifying seeded defaults pass `arc::spec::check_operator_with("parquet_export@1", ...)`, step naming, and slot lookup.
2. Register `pub mod parquet_export;` and `("parquet_export", parquet_export::slot)` in `operator_ui/mod.rs`, updating `default_production_built_slots_match_registered_operators` and `with_test_slots_exposes_slot_and_restores_on_exit` (using `ducklake_publish` for the test-slot check).
3. Create `crates/brightfield-shell/tests/operator_parquet_export.rs` and declare `mod operator_parquet_export;` in `tests/shell.rs`:
   - Test starting production `parquet_export` from the command palette (no `with_test_slots`), verifying `input` and `exports/<table>.parquet` are pre-filled and valid, verifying Browse… opens the Destination modal in local inside-only mode (refusing paths outside the Protocol folder), setting `compression` and `order_by`, Keeping on Enter, Saving via Cmd+S, Running via `arc run`, reading back the written Parquet file with DuckDB, and Editing the saved step in place via `Edit step`.

**Verification:**
- `cargo nextest run -p brightfield-shell --lib operator_ui:: && cargo nextest run -p brightfield-shell --test shell -E 'test(/^operator_parquet_export::/)'` (expected: all pass, ~25s).

---

### Task 7: Update existing tests and run deferred shell regression sweeps

**Files:**
- Modify: `crates/brightfield-shell/tests/operation_registry.rs`
- Modify: `crates/brightfield-shell/tests/palette_words.rs`
- Modify: `crates/brightfield-shell/tests/overlay_wiring.rs`
- Modify: `crates/brightfield-shell/tests/operator_form_flow.rs`

**Steps:**
1. Update `tests/operation_registry.rs`:
   - Add `Stage::Publish` match arm for the four `write-*` operations in `each_built_operation_is_filed_under_its_stage`.
   - Confirm Destination modal with `Enter` in `every_place_names_an_operation_by_its_title` so every sink form's Inspector heading is verified.
   - Replace `TEST_PARQUET` with `TEST_DUCKLAKE` (`ducklake_publish`, using `OperatorStart::Protocol` to match its `protocol_operator` entry in `brightfield-keys`) in `an_operator_is_built_exactly_when_its_command_is_in_the_key_registry`.
2. Update `tests/palette_words.rs` and `tests/overlay_wiring.rs`:
   - Drop `parquet_export` from `with_test_slots` and assert `op-parquet-export` directly as a built production Table-scoped Publish slot (including exclusion from `protocol_palette_verbs()`).
   - Keep `with_test_slots` for unbuilt Protocol-scoped slots (`ducklake_publish`, `http_fetch`).
3. Update `tests/operator_form_flow.rs`:
   - Remove `PARQUET_SLOT` and `PARQUET_PICKED_SLOT` from `with_test_slots` and run both tests directly against production `parquet_export`, updating the expected default destination from `"build/orders.parquet"` to `"exports/orders.parquet"`.
4. Run all touched shell test suites (`shell` target and `managed` target for `destination_access`) and `cargo xtask ci --step shell-test-suites`.

**Verification:**
- `cargo nextest run -p brightfield-shell --test shell -E 'test(/^(operation_registry|operation_availability|palette_words|overlay_wiring|operator_form_flow|menu_commands|keys_answered|ribbon|sink_lifecycle|sink_save_update_and_secrets|sink_preview_and_generated|destination_picker|operation_write_file|operation_write_delimited|operation_write_json|operation_write_columnar|operator_parquet_export)::/)'` (expected: all pass, ~60-90s).
- `cargo nextest run -p brightfield-shell --test managed -E 'test(/^destination_access::/)'` (expected: all pass, ~15s).
- `cargo xtask ci --step shell-test-suites` (expected: pass, ~1s).

---

### Task 8: Fold docs, add changelog entry, remove spec and plan, and run full checks

**Files:**
- Modify: `docs/operation-forms.md`
- Create: `changelog.d/file-publishing-sink-forms.md`
- Delete: `docs/superpowers/specs/2026-12-26-file-publishing-sink-forms-and-parquet-export-design.md`
- Delete: `docs/superpowers/plans/2026-12-26-file-publishing-sink-forms-and-parquet-export.md`

**Steps:**
1. Update `docs/operation-forms.md`:
   - Update built/unbuilt operation counts (68 built, 7 unbuilt: `write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, `write-map`, `read-elements`, `parse-address`).
   - Add a decision section documenting the four file-publishing sink forms (`write-file`, `write-delimited`, `write-json`, `write-columnar`) and the reversible calls made on the owner's behalf.
   - Update the Operator steps section (`OPERATORS` list and Decisions made on the owner's behalf) to document the built `parquet_export` slot (`exports/<table>.parquet` default, `operator_field` on `dest` and `descriptor_out`).
2. Add `changelog.d/file-publishing-sink-forms.md` in plain user-facing prose under `### Added`.
3. Remove the spec and plan files under `docs/superpowers/`.
4. Run `cargo xtask ci --step fmt`, `--step clippy`, `--step changelog-entries`, `--step shell-test-suites`, `--step comment-citations` (after committing), and push the branch.

**Verification:**
- `cargo xtask ci --step fmt && cargo xtask ci --step clippy && cargo xtask ci --step changelog-entries && cargo xtask ci --step shell-test-suites && cargo xtask ci --step comment-citations` (expected: all pass, ~35s).
