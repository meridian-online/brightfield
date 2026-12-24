# Plan: file readers in the window

Spec: `docs/superpowers/specs/2026-12-24-file-readers-design.md`. Read `docs/operation-forms.md` ("Adding an operation", "Adding an operator") and `docs/shell-tests.md` before any task.

Tasks run in order, one at a time: they share `operation_ui/mod.rs`, `brightfield-keys/src/operations.rs`, `window/keys.rs` and `tests/shell.rs`, and one cargo build runs per session.

Before each commit: `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, and the task's own tests. After each commit: `cargo xtask ci --step comment-citations`.

## Task 1: Move the arc pin

Files: `Cargo.toml`, `Cargo.lock`, `deny.toml` and licence notice inputs as the build asks, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/src/beyond_edition.rs`, any source arc's API changes break.

1. `rev` on `arc` to `972d247b8836d04543d150ac498513190a6035d6`; build so `Cargo.lock` follows. Hold `sqlparser` and `duckdb` to arc's.
2. `OPERATIONS` to 75 entries in arc's order, the 13 new ones `unbuilt`.
3. An unbuilt key-registry entry for each of the 13 new operators with arc's title and stage; correct `archive_extract`'s and `opendal_fetch`'s titles.
4. `beyond_edition::OPERATORS` rows for the 13 new operators.
5. Fix what no longer compiles or passes.

Verify:
- `cargo nextest run -p brightfield-keys` passes.
- `cargo nextest run -p brightfield-shell --test shell operation_registry:: operation_availability:: palette_words:: keys_answered::` passes.
- `cargo nextest run -p brightfield-shell --test managed beyond_edition::` passes, and again with `--features managed-edition`, each reporting a non-zero count of `beyond_edition` tests.
- `cargo nextest run -p brightfield-protocol` passes.
- `cargo xtask ci --step deny-licenses` and `cargo xtask ci --step deny-advisories` pass.

## Task 2: Preview a local file read for YAML, ODS, XML and logs

Files: `crates/brightfield-engine/src/preview.rs`, `crates/brightfield-shell/src/generated.rs`, `crates/brightfield-shell/src/operation_ui/reads.rs`, `crates/brightfield-shell/src/extensions_ensure.rs`, `crates/brightfield-shell/src/column_profiles.rs`.

1. Generalise the columnar local-read path so the validator's function whitelist and refusal words are chosen by operation: `read_yaml`, `read_sheet`, `read_xml` with their extension loaded first; `read_text` for `read-log`. Keep `read-columnar`'s behaviour and words byte for byte.
2. A `*_op` in `generated.rs` for each of the four, used by the draft path and the kept or saved step path alike. `read-html-table` and `read-google-sheet` answer `NotPreviewed` with "Run reads …" words.
3. `generated::parse_any_generated` accepts `read-google-sheet`'s model: after any `LOAD` lines, one leading `SELECT CASE WHEN …;` pre-check, then exactly one `CREATE OR REPLACE TABLE` for the step's own table. Other leading statements stay refused. A unit test holds it over the model as the pinned arc writes it, and another over `read-html-table`'s (`SET VARIABLE` first).
4. Engine unit tests: each admitted function passes over its own path; another path, a second table function and an unlisted function are refused. A `read-log` model as arc writes it (CTEs over `read_text`) passes.

Verify:
- `cargo nextest run -p brightfield-engine preview` passes, the new tests among them.
- `cargo nextest run -p brightfield-shell --test shell operation_read_columnar:: operation_read_delimited:: operation_list_files::` passes unchanged.

## Task 3: Forms for `read-yaml` and `read-log`

Files: `operation_ui/read_yaml.rs`, `operation_ui/read_log.rs`, `operation_ui/mod.rs`, `operation_ui/form.rs` (the shared typed-columns row list, moved from `read_delimited.rs` if it lives there), `brightfield-keys/src/operations.rs` (entries, `*_BUILT`, `operation_stage`'s Connect arm, the ordered long-name test), `brightfield-keys/tests/data/keymap-research.md`, `window/keys.rs` (`ctrl-y`, `ctrl-e`), `tests/operation_registry.rs` (the Connect list), `tests/operation_read_yaml.rs`, `tests/operation_read_log.rs`, `tests/shell.rs`, fixtures under `tests/data/`.

Each test file: start from the key and from the palette; fill the path; the grid previews the file's rows; Enter keeps `table_yaml` / `table_log`; Save writes the step and the manifest names the operation; reopen previews it; Run writes the table and its row count is read from the Protocol's database.

Verify: `cargo nextest run -p brightfield-shell --test shell operation_read_yaml:: operation_read_log:: operation_registry:: keys_answered::` and `cargo nextest run -p brightfield-keys` pass.

## Task 4: Forms for `read-ods` and `read-google-sheet`

As Task 3, with `ctrl-u` and `ctrl-h`, `tests/operation_read_ods.rs` and `tests/operation_read_google_sheet.rs`. The Google Sheets test keeps and saves, reads the recorded step from the manifest, closes and reopens the Protocol, asserts the step is listed and the grid says Run reads it, and does not run.

Verify: `cargo nextest run -p brightfield-shell --test shell operation_read_ods:: operation_read_google_sheet:: operation_registry:: keys_answered::` and `cargo nextest run -p brightfield-keys` pass.

## Task 5: Forms for `read-xml` and `read-html-table`

As Task 3, with `ctrl-i` and `ctrl-f`, `tests/operation_read_xml.rs` and `tests/operation_read_html_table.rs`. The HTML table test asserts the grid says Run reads it before the run, then runs and reads the table.

Verify: `cargo nextest run -p brightfield-shell --test shell operation_read_xml:: operation_read_html_table:: operation_registry:: keys_answered::` and `cargo nextest run -p brightfield-keys` pass.

## Task 6: Operator slots for `archive_extract`, `statistics_read`, `pdf_read`, `evtx_read`

Files: `operator_ui/{archive_extract,statistics_read,pdf_read,evtx_read}.rs`, `operator_ui/mod.rs` (`OPERATORS`, the built-slots unit test, a `follow` hook), `operator_form.rs` (runs the hook after each change), `crates/brightfield-protocol/src/stage.rs` (badges), `brightfield-keys/src/operations.rs` (`OP_*_BUILT`), `tests/palette_words.rs` (the built-operators list), `tests/operator_reader_slots.rs`, `tests/shell.rs`, fixtures copied from arc's `tests/fixtures/readers/` with a README naming where each came from.

`OperatorUi` gains an optional `follow` hook the shared form runs after a change. The three readers use it to keep `output` on the file's stem, slugged, while `output` still equals the value last derived (the default at first); a name the analyst typed is left alone. A test fills `path` and reads the new `output`, then types an `output` and checks a later path edit leaves it.

In `stage.rs`, `statistics_read`, `pdf_read` and `evtx_read` take `KindBadge::DuckDb`, since each loads a table into the Protocol's database inside arc; `opendal_list` and `opendal_put` take `KindBadge::Http` beside `opendal_fetch`, and `archive_create` takes `KindBadge::Zip` beside `archive_extract`. The other new operators stay on `Shell`. A test in `brightfield-protocol` holds a step of each of the three readers to `DuckDb`.

Each test: start the slot from the palette, fill `path` (or `archive` and `pattern`), keep with Cmd+Enter, Save, read `op: <name>@1` from the manifest, Run, and read the output table's rows (or the extracted files) back.

Verify: `cargo nextest run -p brightfield-shell --test shell operator_reader_slots:: operator_form_flow:: palette_words:: operation_registry::` `cargo nextest run -p brightfield-shell --lib operator_ui` and `cargo nextest run -p brightfield-protocol` pass.

## Task 7: Docs, changelog, and the fold

1. `docs/operation-forms.md`: the counts in its first paragraph and the slots row, the six keys in decision 7, a decision for the six forms and the local-read preview with the calls made, the four operator slots in the operator section.
2. `changelog.d/file-readers.md`.
3. `docs/telemetry.md` and the operator-kind allowlist only if the new names should be told apart from "other"; otherwise leave them.
4. Delete this plan and its spec once their content is in `docs/`.

Verify: `cargo xtask ci --step changelog-entries` passes; then the pull request gate, `cargo xtask gate <pr>`, and the shell suite files this change touches, run by hand since the gate leaves them to the nightly.
