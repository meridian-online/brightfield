# Forms for matching records and standardising addresses, names and phone numbers: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `parse-address`, `standardise_contact`, `parse_international_address`, `reconcile` and `splink` are each found from the palette, configured in a form, kept, saved through arc and run from Brightfield's window.

**Architecture:** One new operation slot under `operation_ui/` and four operator slots under `operator_ui/`, each a declarative `static` read by the shared forms. arc owns every schema, title, alias, check and model; Brightfield adds defaults, step names, one optional notes hook on `OperatorUi`, and tests. The download confirmation for libpostal's model is the existing pack gate.

**Tech stack:** Rust; egui; arc as a rev-pinned library and as a child process of Brightfield's own binary; DuckDB.

**Spec:** `docs/superpowers/specs/2026-12-24-matching-and-standardising-forms.md`

## Global constraints

- Brightfield writes no operation's SQL and no operator's schema. A form's fields come from `arc operation describe`; a fault's words come from `arc::spec::check_operator_with`.
- Read `docs/operation-forms.md` ("Adding an operation", "Operator steps", "Adding an operator") before a task, and `docs/downloaded-assets.md` before Task 5.
- The public repo rule: no private planning identifiers in code, comments, commits, branch names or pull request text. Name no other company's product as the one a change follows.
- One cargo build at a time on this Mac. Before each commit: `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, and the tests the task names. After each commit: `cargo xtask ci --step comment-citations`. Never `cargo fmt --all`.
- A new test file in `crates/brightfield-shell/tests/` is declared in its suite's root (`docs/shell-tests.md`). Run one file with `cargo nextest run -p brightfield-shell --test shell <file>::`.
- Every test must be able to fail: assert on what the code under test produced, never on a constant the test wrote.
- Never insert an item between a `///` block and the item it documents.

## Review focus

1. **The test-only Splink slot.** `tests/operator_form_flow.rs` registers a `splink` slot of its own with a Spine start under the verb `op-splink`. Once production holds that verb, `built()` lists production first and the test's slot is shadowed. Expected: the Spine-start test still exercises a Spine start (Task 6).
2. **A table that already holds an `address_city` column.** arc has no check for it: its model renames a column to a name taken, and DuckDB refuses that when the preview runs. Expected: the grid keeps its last good rows faded, the status band carries DuckDB's reason naming `address_city`, and the draft is not kept (Task 7).
3. **A `reconcile` draft with a column but no service.** Expected: the note does not print an empty host, and the form does not keep (Task 4).
4. **A Run of the international form with the model absent.** Expected: the sheet, and no download until Download & run (Task 5).
5. **Both Splink thresholds set.** arc's fault for it has no path, so the form draws it below the fields. Expected: the fault among `unmatched_faults()` and in the drawn text, and `can_keep()` false (Task 6).

## Order and dependencies

| Task | Needs |
|---|---|
| 1. Move the arc pin, with every registry consistent and nothing new built | none |
| 2. A slot's notes on the operator form | 1 |
| 3. `standardise_contact` | 1 |
| 4. `reconcile` | 2 |
| 5. `parse_international_address` | 2 |
| 6. `splink` | 1 |
| 7. `parse-address` | 1 |
| 8. Fold into the docs | 3 to 7 |

Tasks 3 to 7 each add a line to the same registries (`operator_ui::OPERATORS`, `brightfield-keys/src/operations.rs`), so they are built one after another, not side by side.

---

### Task 1: Move the arc pin

**Files:** `Cargo.toml`, `Cargo.lock`, `crates/brightfield-shell/Cargo.toml`, `crates/brightfield-shell/src/operation_ui/mod.rs`, `crates/brightfield-keys/src/operations.rs`, `crates/brightfield-shell/src/beyond_edition.rs`, `README.md`, `deny.toml` and the licence notices if a check asks, and each test that counts arc's operations or operators.

- [ ] Set `arc`'s `rev` to `e4c83a72cc62cee2e9994723f9e53975e8d24d25`; add `libpostal` to the shell's arc features; `cargo update -p arcform`.
- [ ] Add `("parse-address", unbuilt)` to `OPERATIONS` after `tokenise-text`, and an unbuilt key entry (`PARSE_ADDRESS_BUILT = false`, key `ctrl-u`, `NEEDS_COLUMN`) to `all_operation_entries` in the same place.
- [ ] Add unbuilt operator entries for `op-standardise-contact` (Shape, table), `op-parse-international-address` (Shape, table) and `op-reconcile` (Model, table), with labels equal to arc's catalogue titles.
- [ ] List `standardise_contact`, `parse_international_address` and `reconcile` in `beyond_edition::OPERATORS` with `None`.
- [ ] Fix each test that the newer arc changes: counts of operations and operators, palette word lists, the managed edition's operator list, the licence allow-list.
- [ ] README's arcform section names `libpostal` beside `cli` and `opendal`, and what it needs to build: `make`, a C compiler, and for GCC 14 and later `CFLAGS=-Wno-incompatible-pointer-types`. `CONTRIBUTING.md`'s build prerequisites say the same. Do not set `CFLAGS` in `.cargo/config.toml`.

**Verify:** `cargo build --locked -p brightfield-shell` succeeds. `cargo nextest run -p brightfield-keys -p brightfield-protocol` and `cargo nextest run -p brightfield-shell --lib` pass. `cargo nextest run -p brightfield-shell --test shell operation_registry:: operation_availability:: palette_words:: beyond_edition::` pass. `cargo xtask ci --step deny` passes (use the step name `cargo xtask ci --list` prints for cargo-deny).

### Task 2: A slot's notes on the operator form

**Files:** `crates/brightfield-shell/src/operator_ui/mod.rs`, `operator_ui/convert_charset.rs`, `operator_ui/encrypt_column.rs`, `crates/brightfield-shell/src/operator_form.rs`, each test that builds an `OperatorUi`.

- [ ] Add `pub notes: Option<fn(&OperatorDraft) -> Vec<String>>` to `OperatorUi`, documented; set `None` on every existing slot and test slot.
- [ ] In `operator_form.rs`, draw each line under the "No live preview" notice (Create and Edit modes), in the notice's ink, wrapped to the rail's width.
- [ ] Test: a test slot whose notes read a draft value is drawn with that value in its text, the text changes when the value is edited, and a slot with `None` draws no extra line.

**Verify:** `cargo nextest run -p brightfield-shell --lib operator_` and `cargo nextest run -p brightfield-shell --test shell operator_form_flow::` pass.

### Task 3: `standardise_contact`

**Files:** create `crates/brightfield-shell/src/operator_ui/standardise_contact.rs`; create `crates/brightfield-shell/tests/operator_matching_forms.rs` (declared in the `shell` suite's root, with the window harness `operator_column_forms.rs` uses, shared rather than copied where a `support` module fits); modify `operator_ui/mod.rs`, `brightfield-keys/src/operations.rs`.

- [ ] Slot: `OperatorStart::Table { role: "input" }`, Shape, defaults and step name as the spec says. Flip `OP_STANDARDISE_CONTACT_BUILT`. Update `default_production_built_slots_match_registered_operators`.
- [ ] Unit tests: defaults over `(id, full_name, phone)` propose `name_column: full_name` and `phone_column: phone` and pass `check_operator_with`; `mobile_number` and `home_tel` read as phone columns; over `(id, hotel_name, hotel)` the name is `hotel_name` and no phone column is proposed; the cursor on a phone-like column wins; one column is never proposed for both; a table with neither proposes the cursor's column as the name.
- [ ] End-to-end: open a CSV of names and phone numbers (arc's own known inputs: `DR. JOHN QUINCY PUBLIC JR.` / `(02) 9374 4000`, `van der Berg, Anna` / `+44 20 7031 3000`), find the form from the palette by `E.164`, choose `AU` in the region drop-down, keep, Save, Run, and read `name_family`, `phone_e164` and `phone_valid` from the Protocol's database.

**Verify:** `cargo nextest run -p brightfield-shell --lib standardise_contact` and `cargo nextest run -p brightfield-shell --test shell operator_matching_forms::` pass.

### Task 4: `reconcile`

**Files:** create `operator_ui/reconcile.rs`; modify `operator_ui/mod.rs`, `brightfield-keys/src/operations.rs`, `tests/operator_matching_forms.rs`.

- [ ] Slot: Table start, Model, defaults and step name as the spec says, `notes` as the spec says (the host of `service` when it parses as a URL; no empty host).
- [ ] Unit tests: defaults; the note with neither value, with a column only, with both.
- [ ] End-to-end: a reconciliation service the test serves on `127.0.0.1` (one thread, answering each batch's `queries` with a candidate list, as the Reconciliation Service API's batch form gives it). Find the form by `Wikidata`, see the note name the column, type the service and a threshold, see the note name `127.0.0.1`, keep, Save, Run, and read `match_status` and `match_id`: one value `matched`, one for `review`, one `none`. Assert the service was asked.

**Verify:** `cargo nextest run -p brightfield-shell --lib reconcile` and `cargo nextest run -p brightfield-shell --test shell operator_matching_forms::` pass.

### Task 5: `parse_international_address`

**Files:** create `operator_ui/parse_international_address.rs`; modify `operator_ui/mod.rs`, `brightfield-keys/src/operations.rs`, `tests/operator_matching_forms.rs`, `scripts/nightly-network.sh`, and `xtask/src/nightly.rs`.

- [ ] Slot: Table start, Shape, defaults, step name and note as the spec says.
- [ ] Unit tests: defaults (cursor column; else the first holding `address`; else the first) pass `check_operator_with`.
- [ ] End-to-end, with `ARCFORM_ASSETS_DIR` on an empty temporary folder and arc's built-in catalogue (see how `tests/assets_preflight_flow.rs` isolates the store): find the form by `libpostal`, keep, Save; the canvas band reads `Needs International addresses (libpostal) (<size>)`, the pack's name as arc's catalogue gives it; Run raises the Download confirmation sheet under the same name with its download and on-disk sizes and the step; Cancel leaves the Protocol unrun and the assets folder empty.
- [ ] A test marked `#[ignore]` that runs the saved step with the real model, from the store `ARCFORM_ASSETS_DIR` names or arc's default store when it is unset, and reads `address_city` and `address_postcode` for addresses from three countries. It fails, and does not pass, where the pack is absent. List it in `scripts/nightly-network.sh` in that file's own form. The nightly runs its steps with `HOME` on a scratch folder that is deleted when the run ends, so the pack needs a folder that outlives a run: `xtask/src/nightly.rs` hands the network step `<gate dir>/assets` (`~/.cache/meridian/gate/assets`) as `BRIGHTFIELD_LIBPOSTAL_ASSETS_DIR`, set where it sets `BRIGHTFIELD_DUCKDB_MANAGED_DIR` and `BRIGHTFIELD_PARITY_DIR` from the gate's folder. The name stays outside `BRIGHTFIELD_NIGHTLY_*`, which the isolated run strips, and a pull request's gate never carries it. A unit test holds the nightly's command to carrying the variable under the gate's folder. The script sets `ARCFORM_ASSETS_DIR` to it for two commands only, so every other test keeps its isolated store: the pull, and this test. The pull is Brightfield's own binary as arc: build `brightfield-shell`'s binary honouring `CARGO_TARGET_DIR`, then run it with `BRIGHTFIELD_RUN_AS_ARC` set and the arguments `assets pull libpostal`, which downloads nothing when the pack is installed. A failed pull fails the step and the script's later tests still run, as for its other network failures. Run by hand with the variable unset, the script and the test use arc's own default store. Hold the test's executed count to one, so a filter that matches nothing cannot pass. Check as the nightly runs it: two runs of the pull with different scratch `HOME` folders and the same `BRIGHTFIELD_LIBPOSTAL_ASSETS_DIR`, with `--json`. An installed pack prints the same start and complete lines as a download, so the second run must emit no progress, verifying or extracting event.

**Verify:** `cargo nextest run -p brightfield-shell --lib parse_international_address` and `cargo nextest run -p brightfield-shell --test shell operator_matching_forms::` pass; the ignored test passes when run by hand with `--run-ignored only` once the pack is in the machine's store.

### Task 6: `splink`

**Files:** create `operator_ui/splink.rs`; modify `operator_ui/mod.rs`, `brightfield-keys/src/operations.rs`, `tests/operator_form_flow.rs`, `tests/operator_matching_forms.rs`, `scripts/nightly-network.sh`.

- [ ] Slot: `OperatorStart::Protocol`, Model, defaults and step name as the spec says. Flip `OP_SPLINK_BUILT`.
- [ ] Keep `operator_form_flow.rs`'s Spine-start coverage: give the test's Spine slot a verb and operator that production does not hold, or make a thread's test slot take the place of a production slot with its verb. Whichever is chosen, the test must still open the spine's pick and fill a second role.
- [ ] Unit tests: defaults give one input card and `out`; a filled draft passes `check_operator_with`; both thresholds set is a fault.
- [ ] End-to-end: find the form from the palette by its title, fill two inputs, the model file and `threshold_match_probability`, set `threshold_match_weight` too and see arc's fault drawn below the fields with `can_keep()` false, clear it, keep, Save, and read the step back from `arcform.yaml`.
- [ ] A network test marked `#[ignore]`: two small Parquet files and a Splink settings file as fixtures, Run through `uv`, and predictions in `build/matches.parquet`. List it in `scripts/nightly-network.sh` beside the others, in that file's own form.

**Verify:** `cargo nextest run -p brightfield-shell --lib splink` and `cargo nextest run -p brightfield-shell --test shell operator_matching_forms:: operator_form_flow::` pass; the ignored test passes when run by hand with `--run-ignored only`.

### Task 7: `parse-address`

**Files:** create `crates/brightfield-shell/src/operation_ui/parse_address.rs`, `crates/brightfield-shell/tests/operation_parse_address.rs`; modify `operation_ui/mod.rs`, `brightfield-keys/src/operations.rs`, and `generated.rs` or `brightfield-engine/src/preview.rs` only where the model does not yet read back or preview.

- [ ] Slot: starts `Start::Cell` and a header menu row as `parse-xml` does, Shape, `Keeps::OnEnter`, form and name rule as the spec says. Flip `PARSE_ADDRESS_BUILT`.
- [ ] End-to-end, from `tests/support/operations.rs`'s `OpWindow` as `operation_parse_xml.rs` does: start from `ctrl-u`, from the header menu and from the palette by `ZIP code`; the preview holds `address_city`, `address_state` and `address_zip` for `1600 Pennsylvania Ave NW, Washington, DC 20500`, and an empty address row gives NULL parts; change the prefix and see the columns renamed; turn off keep-source and see the column go; over a table that already holds `address_city`, the grid fades, the status band's reason names `address_city` (DuckDB's refusal of the rename) and Enter keeps nothing; keep, Save, reopen, Run, and read `address_city` from the database.

**Verify:** `cargo nextest run -p brightfield-shell --test shell operation_parse_address:: operation_registry:: operation_availability::` and `cargo nextest run -p brightfield-keys` pass.

### Task 8: Fold into the docs

**Files:** `docs/operation-forms.md`, `docs/downloaded-assets.md`, `docs/pull-request-gate.md`, `docs/palette-search.md` and `docs/ribbon.md` where they list operators, `CHANGELOG.md`, `README.md`; delete this plan and its spec.

- [ ] `docs/operation-forms.md`: every sentence that states a count ("a catalogue of 62 operations", "has 58 of them built", "The 58 are the original 13", "the 3 extension-backed forms", "`OPERATIONS` lists all 62 slots") now says 63 slots, 59 built and 4 extension-backed forms; `parse-address` in the extension-backed forms, `ctrl-u` in the key list, the four operator slots and the notes hook in "Operator steps", and the spec's calls made on the owner's behalf with their reasons.
- [ ] `docs/downloaded-assets.md`: libpostal is the first pack arc's built-in catalogue holds, which operator reads it, and the test that holds the band and the sheet to it.
- [ ] `docs/pull-request-gate.md`: `nightly-network` also runs the real libpostal model; the pack is kept in `~/.cache/meridian/gate/assets` (1.9 GB) because the run's `HOME` is deleted; how the folder reaches the script.
- [ ] `CHANGELOG.md`: one entry under the unreleased heading.
- [ ] Delete `docs/superpowers/specs/2026-12-24-matching-and-standardising-forms.md` and this file.

**Verify:** `cargo xtask ci --step comment-citations` and `cargo xtask ci --step fmt` pass; `grep -rnE "62 operations|58 of them|The 58 are|all 62 slots|3 extension-backed" docs` prints nothing.
