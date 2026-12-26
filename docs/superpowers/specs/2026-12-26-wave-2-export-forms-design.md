# Export Forms for Excel, Google Sheets, XML, HTML, Feeds, Map Files, Stata, and Archives

## Goal

Deliver the five remaining file-publishing SQL sink forms (`write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, `write-map`) and the three packaged export operator slots (`stata_write@1`, `google_sheets_write@1`, `archive_create@1`) in Brightfield's window.

Each SQL sink form starts in the shared Destination modal (`Start::DestinationModal`), previews its output on the locked preview connection without creating files or folders, keeps and saves through `arc`, supports remote destinations with saved credentials where `arc` allows them (`write-xml`, `write-html-table`, `write-feed`), supports in-place editing of saved steps via **Edit step** (`arc operation update`), and reports the post-Run output summary (destination path or URI, exact byte size or recursive directory file count, and **Reveal in Finder** or **Copy URI**).

Each export operator slot opens in the shared schema-driven operator form (`operator_form.rs`), validates live in process via `arc::spec::check_operator_with`, keeps and saves via `arc operator record`, supports in-place editing via **Edit step** (`arc operator update`), and surfaces the same post-Run output summary in the Inspector's Step section once Run writes its output.

## Non-goals

- The earlier file-publishing sink forms (`write-file`, `write-delimited`, `write-json`, `write-columnar`) and `parquet_export@1` remain untouched so sibling work on those forms merges cleanly without conflict.
- Other unbuilt operations (`read-elements`, `parse-address`) and operators (`opendal_put`, `ducklake_publish`, `datapackage_describe`, etc.) stay unbuilt.
- Multi-key keyboard chords for unbound Publish operations and operators remain deferred.
- No changes to `arcform` or Brightfield's pinned `arc` revision (`972d247b`): all five SQL sink operations and all three operators are already present in the pinned catalogue and `cli` build.
- Live network calls against Google's Sheets API are not run in automated tests; `google_sheets_write` is verified end-to-end through palette start, Keychain-safe secret binding, Keep, Save, Edit step, and recorded remote-output Inspector summary.

## Architecture and Design

### 1. Shared Prerequisites

#### `SET <option> = <value>` in sink model recognition (`write-map`)

`arc`'s `write-map` model emits:

```sql
LOAD spatial;
SET geometry_always_xy = true;
COPY (
    SELECT * REPLACE (...)
    FROM <table>
) TO '...' (FORMAT gdal, DRIVER '...', ...);
```

Today `brightfield_engine::extensions::statement_kinds` classifies `SET VARIABLE ...` as `StatementKind::SetVariable` and any other `SET ...` as `StatementKind::Other`, so `generated::is_sink_model` returns `false` for `write-map` models.

- Add `StatementKind::SetOption` to `brightfield_engine::extensions::StatementKind` for `SET <option> ...` statements whose second token is not `VARIABLE`.
- Update `generated::is_sink_model` to accept `StatementKind::Load | StatementKind::SetVariable | StatementKind::SetOption` ahead of the final `StatementKind::CopyTo(_)`.
- `write-map` models then classify as file-writing sinks across `parse_any_generated`, `draft.rs` (`DraftModel::sink_op`), `window/sink_edit.rs` (**Edit step**), `node_preview.rs`, and `protocol/queries.rs`.

#### Post-Run output summary for publishing operators

`ProtocolModel::is_sink_step` currently returns `false` for all `SeamKind::Op` steps, even though `sink_output_summary` already reads `ContractAssetKind::File`, `Directory`, and `Remote` outputs recorded by `arc`'s run contract (`contract_graph.rs` populates `AssetMeta::path` from `asset.name` for `Remote` assets).

- Expose `pub(crate) fn is_publisher_op(op: &str) -> bool` from `preview_writes.rs` backed by `PUBLISHERS` (which already lists `parquet_export`, `archive_create`, `stata_write`, `google_sheets_write`, and the lake/store publishers, and excludes fetch/extract/read operators).
- Extend `ProtocolModel::is_sink_step` to return `true` when `self.step_seam_kind(step)` is `Some(SeamKind::Op { name, .. })` and `crate::preview_writes::is_publisher_op(name)`.
- After Run succeeds (or skips as `hash_clean`), `stata_write` and `archive_create` show their written file path, exact byte size, and **Reveal in Finder**; `google_sheets_write` shows its spreadsheet tab URL and **Copy URI**; editing the step in place transitions it to `StaleOwnEdit` and hides the stale summary until the next Run.

#### Shared single-secret environment-variable picker (`operator_ui`)

`encrypt_column` and `google_sheets_write` both bind a single Keychain secret to a logical environment-variable name (`key_env` and `credentials_env`) without storing secret values in `arcform.yaml` or reading Keychain values while drawing the form.

- Extract `select_secret_candidate_for`, `ordered_secret_candidates`, and `draw_secret_env_widget` into a shared module `operator_ui/secret_env.rs`, and call it from both `encrypt_column.rs` and `google_sheets_write.rs`.
- Update `MeridianApp::perform_credentials_action` (`crates/brightfield-shell/src/window/credentials_state.rs`) for `AddSingleTarget::StageOperatorPick` so creating a new secret via **New secret…** stages its `SecretPick` and updates the draft field for both `encrypt_column` (`key_env`) and `google_sheets_write` (`credentials_env`), preserving `encrypt_column`'s existing behaviour covered by `encrypt_column_new_secret_does_not_bind_before_save_and_cancels_cleanly`.

#### Unbound Publish operations and Table-scoped publish operators (`brightfield-keys`)

- Add an `unbound_entry` helper in `crates/brightfield-keys/src/operations.rs` (`binding_specs: Vec::new()`, `scores: None`, `needs: NEEDS_TABLE`, `scope_applicability: vec![Altitude::View]`) for the five Publish operations (`write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, `write-map`), each behind its own `*_BUILT` constant, and map them to `Stage::Publish` in `operation_stage`.
- Switch `op-stata-write` and `op-google-sheets-write` in `all_operator_entries` from `protocol_operator` to `table_operator` to match their required `input` table role (`OperatorStart::Table { role: "input" }`). Keep `op-archive-create` as `protocol_operator` (`OperatorStart::Protocol`), since it packs files rather than a table.
- Update `crates/brightfield-keys/src/operations.rs` (`an_operations_verb_is_its_long_name_and_writes_nothing`) and `crates/brightfield-keys/src/menus.rs` (`every_menu_command_is_a_built_verb_with_a_key`) so unbound Publish operations are permitted alongside unbound operators.

### 2. Five SQL Sink Forms (`crates/brightfield-shell/src/operation_ui/`)

All five operations sit under `Stage::Publish`, keep on Enter (`Keeps::OnEnter`), start from `Start::DestinationModal`, add no column-header menu row, and use verified Tabler icons present in `meridian-egui::icons::ALL`.

#### `write-xlsx` (`operation_ui/write_xlsx.rs`)

- **Start:** `Start::DestinationModal { default_ext: "xlsx", allow_directory: false, allow_remote: false }`.
- **Icon:** `"table"`.
- **Name rule:** `NameRule { word: "xlsx", from: By::Nothing, with_by: false }` (`<table>_xlsx`).
- **Draft & Form:**
  - `DESTINATION`: `draft_field` for local `.xlsx` file (`directory: false`, `allow_directory: false`, `allow_remote: false`, `inside_only: false`).
  - `SHEET NAME`: `text_field` for `sheet` (hint `"Sheet1"`), with a calm note stating Excel's 31-character limit and forbidden characters (`[ ] : * ? / \`), plus a note that writing replaces any existing workbook at that path and that Excel keeps 15 significant digits on numbers.
  - `HEADER ROW`: `bool_toggle` (`header`, on by default; omitted when on so `arc`'s default applies, `"false"` when off).
  - Previews the table rows (`SELECT * FROM <table>`) on the locked connection without creating the output folder; `excel` is compiled into the managed edition too, so both editions run it.

#### `write-xml` (`operation_ui/write_xml.rs`)

- **Start:** `Start::DestinationModal { default_ext: "xml", allow_directory: false, allow_remote: true }`.
- **Icon:** `"hierarchy"`.
- **Name rule:** `NameRule { word: "xml", from: By::Nothing, with_by: false }` (`<table>_xml`).
- **Draft & Form:**
  - `DESTINATION`: `draft_field` for local or remote `.xml` file (`allow_directory: false`, `allow_remote: true`).
  - `ROOT ELEMENT`: `text_field` for `root` (hint `"rows"`).
  - `ROW ELEMENT`: `text_field` for `row` (hint `"row"`).
  - Calm note explaining valid XML element names, that each column becomes a child element, and that `write-xml` uses the `webbed` extension (installed automatically on trusted Studio Protocols; Studio-only in the managed edition).
  - Previews the generated XML lines (`xml_lines`) via `PreviewOp::Sink` with `webbed` loaded pre-lock.

#### `write-html-table` (`operation_ui/write_html_table.rs`)

- **Start:** `Start::DestinationModal { default_ext: "html", allow_directory: false, allow_remote: true }`.
- **Icon:** `"world-www"`.
- **Name rule:** `NameRule { word: "html", from: By::Nothing, with_by: false }` (`<table>_html`).
- **Draft & Form:**
  - `DESTINATION`: `draft_field` for local or remote `.html` file (`allow_directory: false`, `allow_remote: true`).
  - `TITLE AND CAPTION (OPTIONAL)`: `text_field` for `title` (hint `"Table title"`).
  - `OUTPUT`: `bool_toggle` ("Write a complete web page", `page` on by default; omitted when on, `"false"` when off to write a bare `<table>` fragment).
  - Calm note noting `webbed` extension usage.
  - Previews the generated HTML lines (`html_lines`) via `PreviewOp::Sink` with `webbed` loaded pre-lock.

#### `write-feed` (`operation_ui/write_feed.rs`)

- **Start:** `Start::DestinationModal { default_ext: "xml", allow_directory: false, allow_remote: true }`.
- **Icon:** `"world"`.
- **Name rule:** `NameRule { word: "feed", from: By::Nothing, with_by: false }` (`<table>_feed`).
- **Draft & Form:**
  - `begin` sets `on`, `title` to the table name, and `item_title` to the first column named `title`/`name`/`headline`/`subject` (case-insensitive), else the cursor column, else the first column. `link` starts empty so Brightfield never invents a placeholder feed URL.
  - `FORMAT`: `choice_row` `("", "RSS 2.0")` and `("atom", "Atom")`. Switching back to RSS clears `author` (forbidden in RSS mode by `arc`). Switching to Atom proposes the first temporal column for `item_date` when `item_date` is currently unset.
  - `DESTINATION`: `draft_field` for local or remote `.xml` file (`allow_directory: false`, `allow_remote: true`).
  - `FEED DETAILS`: `title` (required), `link` (required, hint `"https://example.com"`), `description` (optional), and `author` (shown and required only in `atom` mode).
  - `ITEM COLUMNS`: bounded `column_single_select` pickers for `item_title` (required), `item_link` (optional, or required with `item_id` in Atom), `item_description` (optional), `item_date` (optional in RSS, required in Atom), and `item_id` (optional).
  - Previews the generated feed XML lines (`feed_lines`) via `PreviewOp::Sink` with `webbed` loaded pre-lock.

#### `write-map` (`operation_ui/write_map.rs`)

- **Start:** `Start::DestinationModal { default_ext: "geojson", allow_directory: true, allow_remote: false }`.
- **Icon:** `"map"`.
- **Name rule:** `NameRule { word: "map", from: By::Nothing, with_by: false }` (`<table>_map`).
- **Draft & Form:**
  - `begin` sets `on` and proposes `geometry` from the first `GEOMETRY`-typed column in `b.facts` (preferring `b.column` if it is `GEOMETRY`), falling back to `b.column` or the first column when no `GEOMETRY` column is present.
  - `FORMAT`: `choice_row` over all eight formats `arc` supports: `geojson` (`GeoJSON`), `gpkg` (`GeoPackage`), `shp` (`Shapefile`), `fgb` (`FlatGeobuf`), `geojsonl` (`GeoJSONL`), `gml` (`GML`), `kml` (`KML`), `gdb` (`FileGDB (.gdb)`). Picking a format rewrites the extension on `path` (preserving directory and stem) and seeds `geometry_type = "POINT"` if switching to `.gdb` with no `geometry_type` set.
  - `DESTINATION`: `draft_field` with `directory = is_gdb`, `default_ext = active_ext`, `allow_directory = is_gdb`, `allow_remote = false`, `inside_only = false`.
  - `GEOMETRY COLUMN`: bounded `column_single_select` for `geometry`, with a calm note when no column in `b.facts` has `GEOMETRY` storage explaining `ST_Point` or `ST_GeomFromText`.
  - `CRS (OPTIONAL)`: `text_field` for `crs` (hint `"EPSG:4326"`).
  - `GEOMETRY TYPE`: `choice_row` offering `Auto` (omitted; hidden for `.gdb` where `geometry_type` is required) plus `POINT`, `LINESTRING`, `POLYGON`, `MULTIPOINT`, `MULTILINESTRING`, `MULTIPOLYGON`.
  - Calm format-specific note matching `arc`'s notes (Shapefile sidecars & 10-character names, GML `.xsd`, FlatGeobuf non-null geometries, KML WGS84, FileGDB folder).
  - Previews the table rows (`SELECT * FROM <table>`) on the locked connection; `spatial` is compiled into the managed edition too, so both editions run it.

### 3. Three Export Operator Slots (`crates/brightfield-shell/src/operator_ui/`)

All three register in `operator_ui::OPERATORS`, sit under `Stage::Publish`, already appear as `None` (pure Rust inside `arc`, runnable in both full and managed editions) in `beyond_edition::OPERATORS`, and already appear in `preview_writes::PUBLISHERS`.

#### `stata_write` (`operator_ui/stata_write.rs`)

- **Ref / Verb / Icon:** `stata_write@1`, `op-stata-write`, `"chart-histogram"`.
- **Start:** `OperatorStart::Table { role: "input" }`.
- **Defaults:** Seeds `dest` to `destination_picker::default_destination(&slug_step_name(table), "dta", false)` (`exports/<table>.dta`), passing `arc::spec::check_operator_with` immediately once `input` is pre-filled.
- **`field_widget`:** Routes `"dest"` to `destination_picker::operator_field(key, cx, ui, "dta", false)` (inside-Protocol-folder Browse… with `.dta` default extension).
- **`name_rule`:** `export_<slug(input)>_stata` (fallback `export_stata`).

#### `google_sheets_write` (`operator_ui/google_sheets_write.rs`)

- **Ref / Verb / Icon:** `google_sheets_write@1`, `op-google-sheets-write`, `"grid-dots"`.
- **Start:** `OperatorStart::Table { role: "input" }`.
- **Defaults:** Seeds `sheet` to the active table name (`table`, fallback `"Sheet1"`) and `credentials_env` to `"GOOGLE_SHEETS_KEY"`. Leaves `spreadsheet` empty so the analyst provides their real spreadsheet ID or URL.
- **`field_widget`:** Routes `"credentials_env"` to the shared `draw_secret_env_widget` (Keychain single-secret picker, binding status, **New secret…**, **Manage credentials…**, staging `SecretPick` written to `credentials.json` only after Save succeeds).
- **`name_rule`:** `publish_<slug(input)>_sheet` (fallback `publish_sheet`).

#### `archive_create` (`operator_ui/archive_create.rs`)

- **Ref / Verb / Icon:** `archive_create@1`, `op-archive-create`, `"package"`.
- **Start:** `OperatorStart::Protocol`.
- **Defaults:** Seeds `dest` to `destination_picker::default_destination(&slug_step_name(protocol_name.unwrap_or("archive")), "zip", false)` (`exports/<protocol>.zip` or `exports/archive.zip`). Leaves `files` empty so the analyst chooses the exact files or glob patterns to pack.
- **`field_widget`:** Routes `"dest"` to `destination_picker::operator_field(key, cx, ui, "zip", false)` (inside-Protocol-folder Browse… with `.zip` default extension).
- **`name_rule`:** `pack_<dest_stem>` (stripping `.tar.gz`, `.tgz`, `.tar`, or `.zip`, mirroring `archive_extract`'s `unpack_<stem>`; fallback `pack_archive`).

### 4. Existing Test Suite Updates

- `crates/brightfield-keys/src/operations.rs`: update `an_operations_verb_is_its_long_name_and_writes_nothing` to include the five unbound Publish operations (`binding_specs.is_empty()` and `scores.is_none()` for Publish sinks).
- `crates/brightfield-keys/src/registry.rs`: add `"HTML"`, `"RSS"`, `"Atom"`, and `"Sheets"` to the proper-noun allowlist in `every_verb_has_a_unique_label_in_sentence_case` so the new catalogue-matched labels (`"Write an HTML table"`, `"Write an RSS or Atom feed"`, `"Write to Google Sheets"`) pass sentence-case validation.
- `crates/brightfield-keys/src/menus.rs`: allow unbound operations in `every_menu_command_is_a_built_verb_with_a_key` (unbound Publish operations and operators both legitimately have empty `binding_specs`).
- `crates/brightfield-shell/src/operator_ui/mod.rs`: update `default_production_built_slots_match_registered_operators` to include `stata_write`, `google_sheets_write`, and `archive_create`.
- `crates/brightfield-shell/tests/palette_words.rs`: update the `baseline` operator list in `registered_operator_slot_interleaves_seamlessly_under_its_stage` to include `stata_write`, `google_sheets_write`, and `archive_create`.
- `crates/brightfield-shell/tests/operation_registry.rs`: add `Stage::Publish` arm in `each_built_operation_is_filed_under_its_stage`, and confirm the default destination with `Enter` in `every_place_names_an_operation_by_its_title` when starting a `DestinationModal` operation opens `"destination"`.
- `crates/brightfield-shell/tests/overlay_wiring.rs`: allow `Some("destination")` overlay when confirming a `DestinationModal` operation verb from the chart palette if a runner is present.

### 5. New End-to-End Tests (`crates/brightfield-shell/tests/`, registered in `tests/shell.rs`)

- `tests/operation_write_xlsx.rs`: palette start -> Destination modal -> non-writing preview (no `exports/` created) -> sheet name & header toggle -> Keep -> Save -> reopen -> Run -> verify `.xlsx` workbook via `calamine` (sheet name, header, cell values) & post-Run Inspector summary + Reveal in Finder -> Edit step in place -> Stale transition.
- `tests/operation_write_xml.rs`: palette start -> Destination modal -> non-writing XML preview with `webbed` -> custom `root` and `row` elements -> Keep -> Save -> reopen -> Run -> verify written XML file & post-Run Inspector summary -> Edit step in place.
- `tests/operation_write_html_table.rs`: palette start -> Destination modal -> non-writing HTML preview with `webbed` -> `title` caption and `page = false` fragment toggle -> Keep -> Save -> reopen -> Run -> verify written HTML file & post-Run Inspector summary -> Edit step in place.
- `tests/operation_write_feed.rs`: palette start -> Destination modal -> RSS and Atom mode switching (verifying `author` cleared on RSS switch, Atom requirements enforced) -> non-writing feed XML preview -> Keep -> Save -> reopen -> Run -> verify written RSS and Atom XML files & post-Run Inspector summary -> Edit step in place.
- `tests/operation_write_map.rs`: on a Protocol with a `GEOMETRY` table (`ST_Point`), palette start -> Destination modal -> `geometry` auto-selected -> format switching (`.geojson`, `.gpkg`, `.gdb` seeding `geometry_type`) -> non-writing preview -> Keep -> Save -> reopen -> Run -> verify GeoJSON/GeoPackage read back through DuckDB `ST_Read` & post-Run Inspector summary -> Edit step in place.
- `tests/operator_stata_write.rs`: palette start -> `input` and `exports/<table>.dta` seeded -> Browse… modal enforces inside-Protocol-folder rule -> Keep -> Save -> Run -> verify `.dta` file written on disk (ending with `</stata_dta>`) & post-Run Inspector summary + Reveal in Finder -> Edit step in place.
- `tests/operator_google_sheets_write.rs`: palette start -> `input`, `sheet`, and `GOOGLE_SHEETS_KEY` seeded -> pick saved single Keychain secret -> enter spreadsheet URL -> Keep -> Save -> verify `arcform.yaml` holds only `credentials_env` and `credentials.json` holds explicit binding -> Edit step in place -> verify post-Run Inspector summary + Copy URI from a recorded remote contract.
- `tests/operator_archive_create.rs`: palette start -> default `exports/...zip` seeded -> add files/glob patterns -> Browse… modal enforces inside-Protocol-folder rule -> Keep -> Save -> Run -> verify `.zip` archive written on disk holding expected members & post-Run Inspector summary + Reveal in Finder -> Edit step in place (switching to `.tar.gz`).

## Calls Made on Hugh's Behalf

Each call is reversible and leaves what gets built unchanged from the issue, repo docs, and accepted decisions:

1. **Palette-, ribbon-, and menu-first (unbound) for the five `write-*` operations.** Every bare letter, shifted letter, and cross-platform-safe Control letter in `BindingContext::Grid` is already allocated. Leaving `write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, and `write-map` unbound matches the palette-first pattern for operators and avoids cross-platform chord collisions while multi-key chords remain deferred.
2. **Distinct step-name words.** `<table>_xlsx`, `<table>_xml`, `<table>_html`, `<table>_feed`, `<table>_map`, `export_<table>_stata`, `publish_<table>_sheet`, and `pack_<dest_stem>` (mirroring `archive_extract`'s `unpack_<stem>`), so multiple exports from the same table read clearly on the spine.
3. **`op-stata-write` and `op-google-sheets-write` start from a table (`OperatorStart::Table { role: "input" }`), while `op-archive-create` starts from the Protocol (`OperatorStart::Protocol`).** Both Stata and Google Sheets export a table in the pipeline database, matching `parquet_export` and the SQL sink operations, whereas `archive_create` packs files in the Protocol folder and reads no table.
4. **Publishing operators reuse the post-Run sink output summary.** Extending `ProtocolModel::is_sink_step` to recognise `preview_writes::PUBLISHERS` gives `stata_write`, `archive_create`, and `google_sheets_write` the exact same post-Run destination, byte size, **Reveal in Finder**, and **Copy URI** summary that SQL sink steps show.
5. **`write-feed`'s `link` and `google_sheets_write`'s `spreadsheet` start empty rather than with placeholder URLs.** This avoids ever recording or publishing a fabricated URL while keeping required-field validation clear.
6. **`google_sheets_write` tests do not call Google's live API.** Automated tests verify form authoring, Keychain-safe secret binding, Save, Edit step, and recorded post-Run remote summary without needing Google credentials in CI, matching `read-google-sheet`'s test boundary.
7. **No column-header menu rows for the five sink operations.** Sink forms export the whole table, so they start from the palette, the Publish ribbon tab, and the Data menu without lengthening column-header menus.
