# Steps that run a script, a command or another Protocol: plan

Spec: `docs/superpowers/specs/2026-12-24-script-command-and-protocol-steps-design.md`.

Tasks run in order. Each ends in one commit. Before each commit: `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, and the task's verification command. After each commit: `cargo xtask ci --step comment-citations`. One cargo runs at a time.

Paths: `S/` is `crates/brightfield-shell/src/`, `T/` is `crates/brightfield-shell/tests/`, `K/` is `crates/brightfield-keys/src/`.

## Task 1: Move the arc pin and register what the newer catalogue adds

Depends on: nothing.

1. `Move `Cargo.toml`'s `arc` rev to `9bacb913e598ade4902fda637e0e6cd8ef1ca675`, in this task's commit with `Cargo.lock`. Build so `Cargo.lock` follows; pin back any transitive crate the resolver floats above the toolchain, as the README's "The arcform dependency" says. If arc's `duckdb` or `sqlparser` moved, move the workspace's with it.
2. Fix what no longer compiles against the newer arc.
3. `K/operations.rs`: an unbuilt entry for each operator the catalogue gained (`archive_create`, `bun`, `google_sheets_write`, `opendal_list`, `opendal_put`, `parse_international_address`, `reconcile`, `standardise_contact`, `stata_write`, `uvr`), with arc's title and stage; follow `opendal_fetch`'s new title.
4. `S/operation_ui/mod.rs`: an unbuilt slot for each new operation (`read-elements`, `parse-address`, `write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, `write-map`).
5. `S/beyond_edition.rs` `OPERATORS`: a row for every operator in `arc::spec::operator_catalog_names()` not yet listed, `Some(program)` or `None` as arc's operator code at that revision reads (`bun` starts `bun`, `uvr` starts `uvr`). Add a unit test that the list and arc's catalogue hold the same names.
6. `S/preview_writes.rs` `PUBLISHERS` (with each operator's destination keys) and `S/node_preview.rs` `NETWORK_OPS`: place each new operator by arc's stage and ingress marking at the new revision, and update the list in `docs/opening-a-protocol.md`.
7. Update `docs/operation-forms.md`'s opening count of operations.

Verify (expect PASS):

- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --lib beyond_edition operator_ui operation_ui preview_writes node_preview`
- `cargo nextest run -p brightfield-shell --test shell operation_registry:: palette_words::`
- `cargo nextest run -p brightfield-shell --test managed beyond_edition::` (the full edition's run of that file)
- `cargo nextest run -p brightfield-protocol`

## Task 2: The three script slots

Depends on: 1.

1. `S/operator_ui/mod.rs`: `OperatorUi` gains `check: Option<fn(&OperatorDraft, Option<&Path>) -> Vec<(String, String)>>` (key, sentence) and `full_edition: bool`. `verb_entry` adds `Need::Grant(Grant::FullEdition)` when `full_edition` is set. Existing slots and test slots take `None` and `false`.
2. `S/operator_form.rs`: after arc's check, run the slot's `check` with the form's Protocol folder and merge its faults, so they draw under their fields and `can_keep` is false.
3. `S/operator_ui/script.rs`: the `uv`, `bun` and `uvr` slots (`op-uv`, `op-bun`, `op-uvr`; Shape; `OperatorStart::Protocol`; `full_edition: true`), the shared `script` and `sha256` widgets, the file walk, the digest reading kept by path, modified time and length, defaults and name rule, as the spec's "The script slots" says.
4. `S/operator_ui/mod.rs` `OPERATORS` lists the three. `K/operations.rs`: flip `OP_UV_BUILT`, add built flags for `bun` and `uvr`, and give the three entries the full-edition need.
5. Update the two tests that pin the built set (`S/operator_ui/mod.rs`, `T/palette_words.rs`).
6. `T/script_step_forms.rs`, declared in `T/shell.rs`: for each of the three, open a Protocol folder holding a script, find the form from the palette, see the script and digest filled, fill reads and produces, keep, save, and run with a stand-in program first on the run's `PATH`; assert the saved step in the Protocol file and the produced file. One more test: editing the script on disk after the form opened shows the stale-digest fault and "Use the file's digest" clears it.

Verify (expect PASS):

- `cargo nextest run -p brightfield-shell --lib operator_ui operator_form`
- `cargo nextest run -p brightfield-shell --test shell script_step_forms:: operator_form_flow:: operation_registry:: palette_words:: overlay_wiring:: ribbon:: menu_commands::`
- `cargo nextest run -p brightfield-keys`

## Task 3: The Protocol slot

Depends on: 2.

1. `S/operator_ui/run_protocol.rs`: the slot (`op-run-protocol`; Shape; `OperatorStart::Protocol`; `full_edition: false`), the `protocol` widget with its folder chips, the child reading kept by reference, modified time and length, the `params`, `inputs` and `outputs` widgets, and the slot's `check` (a blank required input, a blank parameter with no default, a name the child does not declare), as the spec's "The Protocol slot" says. Unit tests: a missing required input and an undeclared name are faults; a blank optional input and a blank parameter with a default are not; an unreadable reference raises none.
2. List it in `OPERATORS`; flip `OP_RUN_PROTOCOL_BUILT`; `S/beyond_edition.rs` lists `run_protocol` with `None`.
3. Update the pinned built set again.
4. `T/run_protocol_form.rs`, declared in `T/shell.rs`: a parent folder with a child folder that declares a parameter, an input and an output; find the form from the palette, pick the child, see its declared rows, fill them, keep, save, run; assert the saved `with:` and that the child's output landed in the parent. A second test: a typed registry reference draws the shared key and value table.

Verify (expect PASS):

- `cargo nextest run -p brightfield-shell --lib operator_ui`
- `cargo nextest run -p brightfield-shell --test shell run_protocol_form:: operation_registry:: palette_words:: overlay_wiring:: ribbon::`

## Task 4: What the Mac App Store edition cannot run

Depends on: 3.

1. `S/beyond_edition.rs`: a reason for a child Protocol's step (step, child, inner step, inner reason) and one for a registry reference, their sentences as the spec's "Words" gives them, and the walk into a local child to the depth arc allows with a cycle guard. Every `match` on `Reason` in the crate is extended.
2. Unit tests: `bun` and `uvr` are beyond the managed edition; a parent whose local child holds a command step; a child of a child; a cycle ends; a registry reference; the full edition finds none of them.
3. `T/` managed suite: the three script verbs are refused with "… needs Brightfield Studio." and `op-run-protocol` opens its form.
4. `docs/app-sandbox.md`: what the edition does with each of the five.

Verify (expect PASS):

- `cargo nextest run -p brightfield-shell --lib beyond_edition`
- `cargo nextest run -p brightfield-shell --features managed-edition --test managed beyond_edition:: script_step`
- `cargo nextest run -p brightfield-shell --test managed beyond_edition::` (the full edition's run of that file)

## Task 5: The command form

Depends on: 2 (the full-edition need). Independent of 3 and 4.

1. `S/command_form.rs`: `CommandDraft` (name, description, command, reads, produces, programs, output name), the YAML list item built through `serde_yaml`, the in-process check that loads a one-step Protocol holding it through arc's loader plus the step-name rule against the Protocol's steps, and the form's drawing.
2. Wire it as the check form is wired, with no preview: the `add-command-step` verb in `K/registry.rs` (needs an editable Protocol and the full edition; no key), the Shape ribbon entry, the palette list, dispatch in `S/window/apply.rs`, state on the window and its clearing on every document change and in `close_open_forms`, the Operation section's choice of form, ⌘↵ and Esc, and Save keeping an open form first.
3. `S/typed_sql.rs`: `TypedStep` gains `command`; every literal and every `match` that asks a kept step's kind is extended. A kept command step is laid out for both a data-file Protocol (`S/one_step.rs`) and a folder (`S/protocol/load.rs`) from its declared reads and outputs.
4. `S/window/save.rs` `record_pending`: a command arm calling `manifest_edit::write` with an `Append` to `steps`, or a `Replace` of an empty list.
5. `S/generated.rs`: `parse_command_step` and a command effect, so a data-file Protocol holding one reopens and `writes_beside` lets a later Save through.
6. The inspector's Step section shows a command step's command line.
7. `T/command_form.rs`, declared in `T/shell.rs`: from the palette, fill a command that writes a file with `cp`, name what it produces, keep, see the not-recorded step, save, run, assert the file; reopen the saved data-file Protocol and save one more step; a command naming a program in "programs it uses" writes its `tool:` precondition; a blank command stops Keep; the programs hint is drawn with the words the spec gives; `remove-step` takes a kept one back. Managed suite: the verb is refused with the Studio sentence.
8. Update the pinned verb lists and counts the new verb moves (`K/registry.rs` longname snapshot, `T/overlay_wiring.rs`).

Verify (expect PASS):

- `cargo nextest run -p brightfield-keys`
- `cargo nextest run -p brightfield-shell --lib command_form generated typed_sql manifest_edit`
- `cargo nextest run -p brightfield-shell --test shell command_form:: check_form:: operator_form_flow:: operator_step_save:: overlay_wiring:: ribbon:: menu_commands:: keys_answered:: step_settings`
- `cargo nextest run -p brightfield-shell --features managed-edition --test managed command_form`

## Task 6: Fold into the docs

Depends on: 1 to 5.

1. `docs/palette-search.md`: the sentence naming the built production slots under Shape. `docs/operation-forms.md`: the built operator slots, the slot `check` and `full_edition` parts, a "Running a command" section beside "Recording a check step", and the calls made on the owner's behalf.
2. `docs/inspector.md` (the command line in the Step section), `docs/hand-written-protocols.md` (its line saying no command editing is built), `docs/app-sandbox.md` if Task 4 left anything, and `CLAUDE.md`'s lines for the docs whose scope grew.
3. `changelog.d/` entries, as `changelog.d/README.md` says.
4. Delete this plan and the spec.

Verify (expect PASS): `cargo xtask ci --step fmt`, `--step comment-citations`, `--step changelog-entries`, then `cargo xtask gate <pr>` once the pull request is open.
