# File-Publishing Sink Forms and Parquet Export Operator Slot

## Goal

Deliver the four Wave 1 file-publishing SQL sink forms (`write-file`, `write-delimited`, `write-json`, `write-columnar`) and the `parquet_export` operator slot (`parquet_export@1`) in Brightfield's window, replacing the four `unbuilt` placeholders in `OPERATIONS` and enabling `OP_PARQUET_EXPORT_BUILT` in `brightfield-keys` and `OPERATORS`.

Each of the four SQL sink forms starts in the shared Destination modal (`Start::DestinationModal`), previews the rows to be written on the locked preview connection without creating files or folders, keeps and saves through `arc`, supports remote destinations with saved credentials wired into `manifest.secrets` on Save, supports in-place editing of saved steps via `Edit step` (`arc operation update`), and reports the post-Run output summary (`RunState` / `SeamStatus`, byte size or directory file count, Reveal in Finder / Copy URI).

The `parquet_export` operator slot starts from a table in front (`OperatorStart::Table { role: "input" }`), opens in the shared schema-driven operator form (`operator_form.rs`) with `destination_picker::operator_field` for `dest` and `descriptor_out` (enforcing paths inside the Protocol folder), validates live via `arc::spec::check_operator_with`, keeps and saves via `arc operator record`, and supports editing saved steps via `Edit step`.

## Non-goals

- Wave 2 file-publishing forms (`write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, `write-map`) and Wave 2 publish operators (`opendal_put`, `archive_create`, `stata_write`, `google_sheets_write`, `ducklake_publish`, `datapackage_describe`) remain unbuilt in this change.
- Multi-key keyboard chords for unbound Publish operations and operators are out of scope and remain deferred.
- No changes to `arcform` or Brightfield's pinned `arc` revision (`972d247b`): all four SQL sink operations and `parquet_export@1` are already in the pinned catalogue.
- No changes to the shared Destination modal, `sink_secret.rs`, `window/sink_edit.rs`, or `PreviewOp::Sink` unless a concrete bug surfaces while wiring these forms.

## Architecture and Design

### 1. Key Registry, Ribbon, and Menu Placement (`brightfield-keys`)

All 26 bare letters, all 26 shifted letters, and all 13 cross-platform-safe Control letters in `BindingContext::Grid` are already allocated to grid movement and existing operations. Following the accepted palette-first posture for commands once single Grid keys are full:

- Add an `unbound_entry(longname, label, needs, help)` helper in `crates/brightfield-keys/src/operations.rs` that produces a `VerbEntry` with `tier: CommandTier::View`, `binding_specs: Vec::new()`, `scope_applicability: vec![Altitude::View]`, `status: VerbStatus::Built`, and `scores: None`.
- Add four built operation entries (`WRITE_FILE_BUILT = true`, `WRITE_DELIMITED_BUILT = true`, `WRITE_JSON_BUILT = true`, `WRITE_COLUMNAR_BUILT = true`) with `NEEDS_TABLE` (`ProtocolSource`, `GridRows`, `ViewRecorded`) matching `arc`'s single required `table` role.
- Return `Some(Stage::Publish)` from `operation_stage` for `"write-file" | "write-delimited" | "write-json" | "write-columnar"`.
- Flip `OP_PARQUET_EXPORT_BUILT = true` in `crates/brightfield-keys/src/operations.rs` (already declared with `Stage::Publish` and `table_operator`).
- Update `crates/brightfield-keys/src/operations.rs` unit tests so operation entries enforce `entry.binding_specs.len() <= 1` and `entry.is_bound() == entry.scores.is_some()` (matching operator entries), and switch `with_test_operator_verbs_registers_and_restores_cleanly` to an unbuilt Publish operator (`op-ducklake-publish`).
- Update `crates/brightfield-keys/src/registry.rs` (`every_verb_has_a_unique_label_in_sentence_case`) to add `"Parquet"` and `"JSON"` to the proper-noun allow-list and comment, preserving sentence-case checks for all other verbs.
- Update `crates/brightfield-keys/src/menus.rs` (`every_menu_command_is_a_built_verb_with_a_key`) to allow unbound operation verbs on the Data menu alongside unbound operator verbs.

All five commands automatically interleave under the **Publish** stage in the command palette (ranked by `arc::words::rank` with catalogue titles and aliases), lead the **Publish** ribbon tab ahead of Share / Chart / Save rows / Report export, and appear in the **Data** menu's Publish section (each ending in `…` since `operation_asks` is `true` for all four and `asks: true` for operators).

### 2. Four File-Publishing SQL Operation Forms (`crates/brightfield-shell/src/operation_ui/`)

Each form lives in its own module registered in `OPERATIONS` in `operation_ui/mod.rs`, uses `Stage::Publish`, `Keeps::OnEnter`, `field: None`, `form: Some(form)`, and `starts: &[Start::DestinationModal { .. }]` (no column-header menu row, keeping column menus focused on column transforms).

Every form reads `b.table` in `begin`, returning a refusal starting with its catalogue title (`<Title> needs a table.`) when `b.table` is `None` (matching `every_place_names_an_operation_by_its_title`). Every form wraps its controls in `scroll_form` and bounds dynamic lists (`partition_by`, `fields`) with `COLUMN_LIST_MAX_HEIGHT` / `180.0` so narrow viewports keep lower controls reachable. Every form returns `FormEvent::BrowseDestination` immediately when `draft_field` raises it so a modal request is never overwritten by `FormEvent::Changed`.

#### `write-file` (`operation_ui/write_file.rs`)

- **Start:** `Start::DestinationModal { default_ext: "csv", allow_directory: false, allow_remote: true }`.
- **Icon:** `"file"`.
- **Name rule:** `NameRule { word: "written", from: By::Nothing, with_by: false }` (`<table>_written`).
- **Draft & Form:**
  - `DESTINATION`: `destination_picker::draft_field` with `directory: false`, `DestinationOptions { default_ext: "csv", allow_directory: false, allow_remote: true, inside_only: false }`.
  - Quick format chips (`CSV`, `TSV`, `JSON`, `NDJSON`, `Parquet`) that rewrite the path's extension while preserving folder, stem, and any `.gz`/`.zst` suffix on text formats (dropping `.gz`/`.zst` when switching to Parquet, which `arc` refuses with compression endings).
  - Live detected-format note naming the format `arc` will pick from the current ending (or listing the supported endings `.csv`, `.tsv`, `.json`, `.ndjson`, `.jsonl`, optionally `.gz`/`.zst`, and `.parquet` when unrecognised).

#### `write-delimited` (`operation_ui/write_delimited.rs`)

- **Start:** `Start::DestinationModal { default_ext: "csv", allow_directory: true, allow_remote: true }`.
- **Icon:** `"file"`.
- **Name rule:** `NameRule { word: "delimited", from: By::Nothing, with_by: false }` (`<table>_delimited`).
- **Draft & Form:**
  - `DESTINATION`: `draft_field` where `directory = has_partition` (non-empty `partition_by` in `delimited` mode) and `options = DestinationOptions { default_ext: "csv", allow_directory: !is_fixed_width, allow_remote: !has_partition, inside_only: false }`.
  - `MODE`: choice row `("delimited", "delimited")` vs `("fixed_width", "fixed width")`.
    - Switching to `fixed_width` sets `mode = "fixed_width"`, clears all nine delimited-only keys (`delimiter`, `header`, `quote`, `escape`, `quote_all`, `null_text`, `date_format`, `timestamp_format`, `partition_by`), and seeds `fields` from `cx.begin.columns` (up to 4 columns, each `width: 32`, `align: "left"`, or a single starter column if `columns` is empty) when `fields` is empty.
    - Switching back to `delimited` clears `mode` (leaving `arc`'s default) and clears `fields`.
  - In `delimited` mode:
    - `DELIMITER`: preset chips (`auto`, `,`, `;`, `|`, `tab`) plus a single-line custom delimiter field translating `\t` to/from an actual tab byte (preserved by `Draft::request`).
    - `HEADER AND QUOTING`: `bool_toggle` for `header` (`header_on` / `header_value`, omitted when true), `bool_toggle` for `quote_all` (`on_or_unset`), compact `quote` and `escape` inputs, and `null_text` input.
    - `COMPRESSION`: choice row (`auto`, `none`, `gzip`, `zstd`).
    - `DATE AND TIMESTAMP FORMATS (OPTIONAL)`: `date_format` and `timestamp_format` text fields.
    - `PARTITION BY (OPTIONAL)`: bounded `column_checklist` toggling columns in pick order via `toggle_in_pick_order`, with a calm note that partitioned exports write a local folder of `column=value` subfolders.
  - In `fixed_width` mode:
    - `FIXED-WIDTH COLUMNS`: bounded scrollable list (`max_height: 180.0`) of `{ column, width, align }` rows matching `arc`'s schema (`column`, `width` 1..=1_000_000, optional `align` `"left"`/`"right"`, omitted when `"left"`), with column picker / text input, width input (preserving intermediate text in egui temp data while focused, matching `read-delimited`'s pattern), `left`/`right` alignment choices, row remove button (when > 1 row), and `+ Add column` picking the next unused column.
    - `COMPRESSION`: choice row (`auto`, `none`, `gzip`, `zstd`).

#### `write-json` (`operation_ui/write_json.rs`)

- **Start:** `Start::DestinationModal { default_ext: "json", allow_directory: true, allow_remote: true }`.
- **Icon:** `"code"`.
- **Name rule:** `NameRule { word: "json", from: By::Nothing, with_by: false }` (`<table>_json`).
- **Draft & Form:**
  - `DESTINATION`: `draft_field` where `directory = has_partition`, `default_ext = if layout == "lines" { "ndjson" } else { "json" }`, `allow_directory: true`, `allow_remote: !has_partition`, `inside_only: false`.
  - `LAYOUT`: choice row `("", "auto (by name)")`, `("array", "JSON array")`, `("lines", "JSON Lines (NDJSON)")`.
  - `COMPRESSION`: choice row (`auto`, `none`, `gzip`, `zstd`).
  - `DATE AND TIMESTAMP FORMATS (OPTIONAL)`: `date_format` and `timestamp_format`.
  - `PARTITION BY (OPTIONAL)`: bounded `column_checklist` with local-folder note.

#### `write-columnar` (`operation_ui/write_columnar.rs`)

- **Start:** `Start::DestinationModal { default_ext: "avro", allow_directory: true, allow_remote: true }`.
- **Icon:** `"table"`.
- **Name rule:** `NameRule { word: "columnar", from: By::Name("format"), with_by: false }` (`<table>_columnar_avro`, `<table>_columnar_orc`, `<table>_columnar_iceberg`, `<table>_columnar_delta`).
- **Draft & Form:**
  - `begin` sets `draft.on` and `draft.set("format", "avro".to_string())` so the required `format` parameter is valid as soon as the Destination modal hands over `path`.
  - `FORMAT`: choice row `("avro", "Avro")`, `("orc", "ORC")`, `("iceberg", "Iceberg")`, `("delta", "Delta")`.
    - Switching format clears `partition_by` whenever the new format is not `"delta"`.
    - If `path` is still one of the auto-generated default destinations (`exports/<slug>.avro`, `exports/<slug>.orc`, or `exports/<slug>/`), switching format updates it to match the newly selected format (`exports/<slug>.orc`, `exports/<slug>.avro`, or `exports/<slug>/`); any custom path typed or picked by the analyst is preserved unchanged.
    - Calm format note explains extension requirements (`avro`, `orc`, `iceberg`, `delta`), local-only rules for `orc`/`iceberg`/`delta`, and DuckDB's ORC column-naming limitation (`column_0`, `column_1`, ...).
  - `DESTINATION`: `draft_field` with format-specific `directory` and `DestinationOptions`:
    - `avro`: file, local or remote (`default_ext: "avro"`, `allow_directory: false`, `allow_remote: true`).
    - `orc`: local file only (`default_ext: "orc"`, `allow_directory: false`, `allow_remote: false`).
    - `iceberg` / `delta`: local folder only (`default_ext: ""`, `allow_directory: true`, `allow_remote: false`).
  - `PARTITION BY (OPTIONAL)`: shown only when `format == "delta"`, using a bounded `column_checklist`.
  - Pointer note: `"For Parquet files, use Write a file (.parquet) or Export to Parquet."`

### 3. `parquet_export` Operator Slot (`crates/brightfield-shell/src/operator_ui/parquet_export.rs`)

- **Registration:** `("parquet_export", parquet_export::slot)` in `operator_ui::OPERATORS`, `OP_PARQUET_EXPORT_BUILT = true` in `brightfield-keys/src/operations.rs`. (`beyond_edition::OPERATORS` already lists `("parquet_export", None)`.)
- **Metadata:**
  - `op_name: "parquet_export"`
  - `op_ref: "parquet_export@1"`
  - `verb: "op-parquet-export"`
  - `stage: Stage::Publish`
  - `icon: "download"`
  - `start: OperatorStart::Table { role: "input" }`
  - `binding_specs: &[]`
  - `follow: None`
- **Defaults:** Seeds `dest` as `destination_picker::default_destination(&slug_step_name(table), "parquet", false)` (`exports/<table>.parquet`), which passes `arc::spec::check_operator_with("parquet_export@1", ...)` immediately alongside the pre-filled `input` role.
- **`field_widget`:** Routes `"dest"` to `destination_picker::operator_field(key, cx, ui, "parquet", false)` and `"descriptor_out"` to `destination_picker::operator_field(key, cx, ui, "json", false)`, giving both fields the **Browse…** Destination modal constrained to the Protocol folder (`inside_only: true`, `allow_remote: false`). All other fields (`input`, `compression`, `row_group_size`, `order_by`, `metadata`, `descriptor`, `resource`, `carry_created_from`) fall through to `operator_form.rs`'s shared schema renderer.
- **`name_rule`:** `slug_step_name(&format!("export_{table}"))` where `table` comes from `draft.with["input"]` (defaulting to `"table"`).

### 4. Existing Test Suite Updates

Several existing tests used `parquet_export` as a temporary unbuilt test slot via `with_test_slots` or asserted that no Publish SQL operations existed yet:

- `crates/brightfield-keys/src/operations.rs`: update `an_operations_verb_is_its_long_name_and_writes_nothing` for the four unbound Publish operations and switch `with_test_operator_verbs_registers_and_restores_cleanly` to `op-ducklake-publish`.
- `crates/brightfield-keys/src/registry.rs`: add `"Parquet"` and `"JSON"` to the proper-noun allow-list in `every_verb_has_a_unique_label_in_sentence_case`.
- `crates/brightfield-keys/src/menus.rs`: allow unbound operation verbs in `every_menu_command_is_a_built_verb_with_a_key`.
- `crates/brightfield-shell/src/operator_ui/mod.rs`: update `default_production_built_slots_match_registered_operators` to include `parquet_export` and switch `with_test_slots_exposes_slot_and_restores_on_exit` to `ducklake_publish` (`OperatorStart::Protocol`).
- `crates/brightfield-shell/tests/operation_registry.rs`:
  - Add `Stage::Publish` arm for `"write-file" | "write-delimited" | "write-json" | "write-columnar"` in `each_built_operation_is_filed_under_its_stage`.
  - Handle `win.app.open_overlay() == Some("destination")` in `every_place_names_an_operation_by_its_title` by pressing `Enter` to confirm the default destination and open the Operation form.
  - Replace `TEST_PARQUET` with `TEST_DUCKLAKE` (`ducklake_publish`, using `OperatorStart::Protocol`, matching its `protocol_operator` entry in `brightfield-keys`; Table-scoped derivation is already exercised by the production `built_slots` loop for `convert_charset`, `encrypt_column`, and `parquet_export`).
- `crates/brightfield-shell/tests/palette_words.rs` and `tests/overlay_wiring.rs`: remove `parquet_export` from `with_test_slots` (since `operator_ui::built()` ignores test slots whose verb is already in production `OPERATORS`, and every remaining unbuilt operator in `brightfield-keys` is Protocol-scoped), assert `op-parquet-export` directly as a built production Table-scoped slot under Publish (including its exclusion from `protocol_palette_verbs()`), and keep `with_test_slots` only for unbuilt Protocol-scoped slots (`ducklake_publish`, `http_fetch`).
- `crates/brightfield-shell/tests/operator_form_flow.rs`: remove `PARQUET_SLOT` and `PARQUET_PICKED_SLOT` from `with_test_slots` and run both tests directly against the production `parquet_export` slot, updating the expected default destination from `"build/orders.parquet"` to `"exports/orders.parquet"` (keeping `DLT_SLOT` and `SPLINK_SLOT` on `with_test_slots`).

### 5. New End-to-End Tests (`crates/brightfield-shell/tests/`, registered in `tests/shell.rs`)

- `tests/operation_write_file.rs`: palette start -> Destination modal -> live non-writing preview without creating `exports/` -> format chip switching (CSV/JSON/Parquet) -> Keep -> Save -> reopen -> Run -> verify written file bytes & post-Run Inspector summary -> Edit step in place -> Stale transition.
- `tests/operation_write_delimited.rs`: palette start -> delimited options (custom delimiter `\t` and `;`, `header = false`, `quote_all = true`, `null_text`, `compression`, `partition_by` local folder) + `fixed_width` mode switch (clearing delimited-only args, live padded-line preview, Keep/Save/Run and verifying exact fixed-width output lines).
- `tests/operation_write_json.rs`: palette start -> `array` and `lines` (NDJSON) layouts, `compression`, `partition_by`, Keep -> Save -> Run -> verify valid JSON / NDJSON output on disk.
- `tests/operation_write_columnar.rs`: palette start -> `avro`, `orc`, `iceberg`, `delta` format switching (verifying `partition_by` cleared off `delta`, default path suffix updates on format switch, custom path preserved, `orc` column-naming note drawn, `orc`/remote refusal via `arc`), Keep -> Save -> Run (at least `avro` and `delta` or `orc` with extension loading) -> verify output written on disk.
- `tests/operator_parquet_export.rs`: palette start for production `parquet_export` -> verify `input` and `exports/<table>.parquet` seeded -> Browse… modal enforces inside-Protocol-folder rule -> set `compression` / `order_by` -> Keep -> Save -> Run -> verify written Parquet file readable by DuckDB -> Edit step in place via `arc operator update`.

## Calls Made on Hugh's Behalf

Each call is reversible and leaves what gets built unchanged from the issue, repo docs, and accepted decisions:

1. **Palette-, ribbon-, and menu-first (unbound) for the four `write-*` operations.** Every bare letter, shifted letter, and cross-platform-safe Control letter in `BindingContext::Grid` is already allocated. Leaving `write-file`, `write-delimited`, `write-json`, and `write-columnar` unbound matches the accepted palette-first ruling for operators and avoids cross-platform `ctrl-shift-*` / `alt-*` collisions while optional multi-key chords remain deferred.
2. **Distinct step-name words.** `<table>_written` (`write-file`), `<table>_delimited` (`write-delimited`), `<table>_json` (`write-json`), `<table>_columnar_<format>` (`write-columnar`, mirroring `read-columnar`), and `export_<table>` (`parquet_export`), so multiple exports from the same table read clearly on the spine.
3. **`write-columnar` defaults to `avro` and updates default paths on format switches.** Opening on `avro` (`exports/<table>.avro`) ensures the required `format` argument is valid immediately after the Destination modal closes. Switching format updates `exports/<slug>.avro` / `.orc` / `/` automatically while leaving any analyst-customised path untouched.
4. **`parquet_export` defaults `dest` to `exports/<table>.parquet` and wires `operator_field` to both `dest` and `descriptor_out`.** Using `exports/` matches `destination_picker::default_destination` and `browse_from` across all file-publishing forms, and wiring `descriptor_out` gives both file-writing keys the same folder-bounded Browse… picker.
5. **No column-header menu rows for the four sink operations.** Sink forms export the whole table, so they start from the palette, the Publish ribbon tab, and the Data menu (`Start::DestinationModal`) without lengthening column-header menus.
