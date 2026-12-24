# Plan: forms for the ten map operations

Spec: `docs/superpowers/specs/2026-12-25-map-operation-forms-design.md`. Read `docs/operation-forms.md` ("Adding an operation") and `docs/shell-tests.md` before Task 1.

## Before any task

`main` must compile against an arcform commit at or after `90531700`. Check with `git fetch origin && git show origin/main:Cargo.toml | grep 'package = "arcform"'` and, in a clone of arcform, `git merge-base --is-ancestor 90531700 <rev>`. Until that holds, nothing below can be built or tested, and this plan waits.

## Tasks

Tasks 3 to 12 each touch three files of their own plus one line in shared lists (`OPERATIONS`, the `*_BUILT` flag, `tests/shell.rs`), so they may be built side by side after Task 2. Each cargo command is one build slot; run one at a time.

| # | Task | Depends on |
|---|---|---|
| 1 | Bring `main` in; move the arc pin if it is short of `90531700`; add `unbuilt` slots, unbuilt key entries, the Control-Shift key arms and the Model stage for the ten; adapt the registry's heading test | none |
| 2 | The shared driver, `operation_ui/map_shapes.rs`, with its unit tests; previewing and reopening a step that sets `geometry_always_xy` | 1 |
| 3 | `measure-geometry` | 2 |
| 4 | `buffer-geometry` | 2 |
| 5 | `transform-geometry` | 2 |
| 6 | `make-geometry` | 2 |
| 7 | `test-geometry-relation` | 2 |
| 8 | `grid-cell`, with the managed-edition refusal test | 2 |
| 9 | `route-network` | 2 |
| 10 | `overlay-geometry` | 2 |
| 11 | `join-spatial` | 2 |
| 12 | `geocode-address` | 2 |
| 13 | Preview checks: every one of the ten reopens from a folder arc wrote; a shape cell reads as text | 3 to 12 |
| 14 | Docs, changelog entry, delete the spec and plan | 3 to 13 |

### Task 1: pin and slots

- Merge `origin/main`. If its arcform `rev` already holds `90531700`, leave `Cargo.toml` alone. Otherwise set `rev` to arcform `main`'s head, run `cargo update -p arcform`, and follow README's "The arcform dependency".
- In `operation_ui/mod.rs`, add each of the ten to `OPERATIONS` in arc's order as `unbuilt`, with any other operation arc holds that has no slot, and correct the array's length.
- In `brightfield-keys/src/operations.rs`, add an entry per operation with `*_BUILT = false` and its Control-Shift chord from the spec, and list it in `all_operation_entries` and the order test.
- Add the ten names to the Model arm of `operation_stage` and to the matching list in `tests/operation_registry.rs` (`each_built_operation_is_filed_under_its_stage`).
- Extend `no_operation_key_is_taken_in_its_context` so a Global `cmd-` chord counts as its `ctrl-` chord and a Grid binding is checked against it. Write it first and see it fail on a Grid `ctrl-shift-h` entry, then pass on the spec's list.
- In `window/keys.rs`, give `consume_token` `ctrl-shift-<letter>` arms that require Shift and refuse Alt and the Mac's Cmd, as its `ctrl-` arms do, and make the `cmd-o`, `cmd-j` and `cmd-n` arms refuse a held Shift, as `cmd-b`, `cmd-p` and `cmd-w` do. Tests first: every Grid keystroke in the registry, built or not, is one `consume_token` answers; each of the ten chords sent with Control, the command modifier and Shift set, the grid in front, starts its operation's verb and no global command (asserted on the unbuilt entries' verbs through the key reader, before any slot exists); and plain Cmd-O, Cmd-J and Cmd-N still do what they did.
- In `tests/support/operations.rs`, make `OpWindow::press` read `ctrl-shift-<letter>` as Control with Shift, ahead of its plain `ctrl-` arm, which takes a token's last letter and would send Ctrl-G for `ctrl-shift-g`. Check: `press("ctrl-shift-g")` does not start `generate-rows`, and `press("ctrl-g")` still does.
- Change `every_place_names_an_operation_by_its_title` in `tests/operation_registry.rs` so an operation that needs shapes is started over a fixture table holding two shape columns, with the heading still asserted, and so the refusal over a table with no shape is asserted to open with the operation's title. No operation is skipped.
- Verify: `cargo xtask ci --step fmt`, `--step clippy`, `cargo nextest run -p brightfield-keys`, and `cargo nextest run -p brightfield-shell --test shell operation_registry::` plus the new key test. Expected: pass, with `every_operation_arc_holds_has_one_slot` green and no key collision.

### Task 2: the driver

- Write `map_shapes.rs` as the spec's "The shared form" says: `Field`, `form`, `switch`, `shape_columns`, `shape_or_refuse`, and `named_like_a_shape` for a taken table's columns.
- Unit tests in the file: a field is offered only under its condition; `switch` empties each field whose condition stopped holding and stores arc's default as empty; `shape_or_refuse` prefers the cursor's shape column, falls back to the first, refuses when storage is known and holds no shape, and opens on the cursor's column when storage is unknown.
- A shape is told by its type's base (`chart_kinds::type_base`): a unit test lists a column stored as `GEOMETRY('EPSG:4326')` as a shape and a `VARCHAR` column as none.
- In `brightfield-engine/src/preview.rs`, give the preview connection the axis order before `lock_preview_connection` when a step it runs opens with exactly `SET geometry_always_xy = true;` after its `LOAD` lines, and pass over that line when the model runs. `WarmPreview` records whether it was opened with the setting, and `DraftReads` opens it again when a draft's need changes either way, as it does for `has_extensions`. Engine tests first: a `PreviewOp::Model` opening with the line reads rows from `ST_Distance_Spheroid`; one opening with `SET threads = 1;` is refused; a planar model on a connection opened without the setting is unchanged.
- In `generated.rs`, accept exactly `SET geometry_always_xy = true;` after the `LOAD` lines and keep refusing any other `SET`. Test first: record through arc a `measure-geometry` with `surface=earth` and a `geocode-address` with `mode=reverse` into a folder, and assert the folder opens, lays out and previews each; and that a model with another `SET` line is still refused.
- Verify: `cargo nextest run -p brightfield-engine preview` and `cargo nextest run -p brightfield-shell map_shapes:: generated`. Expected: pass.

### Tasks 3 to 12: one operation each

For each, in this order within the task:

1. Write the failing end-to-end test `crates/brightfield-shell/tests/operation_<op>.rs` from `tests/support/operations.rs`, and declare it in `tests/shell.rs`. The fixture is written by the test into its copy: a few rows with known coordinates and a known answer (for one-table forms, a `make-geometry` step recorded through `operation::record_step` or a `record_sql` table of `ST_Point` values gives the table of shapes). The test starts the form from the palette, asserts the draft's defaults and the preview's columns and one known cell, switches each choice once and asserts the forbidden values are emptied and the preview still holds, keeps, saves, reads the manifest and model back, reopens, and runs the Protocol and reads the step's table. Two-table forms start through the spine's pick as `operation_join_range.rs` does.
2. Fill the slot `operation_ui/<op>.rs` (fields, `begin`, `form`, `OperationUi`, `ui()`), with unit tests of `begin` and its switches; point `OPERATIONS` at it; flip its `*_BUILT`.
3. Verify: `cargo nextest run -p brightfield-shell --test shell operation_<op>:: operation_registry:: operation_availability::` and `cargo nextest run -p brightfield-keys`. Expected: pass. Then `cargo xtask ci --step fmt` and `--step clippy`, commit, and `cargo xtask ci --step comment-citations`.

Per-task particulars are the spec's table row for the operation. Beyond it:

- **Task 3** also asserts the header-menu start and the key start give the palette's draft, for the one-table kind, and that switching `surface` to `earth` still shows rows (in metres, against a known distance) and switching back does too.
- **Task 8** adds a test to the `managed` suite (declared as `docs/shell-tests.md` says): in the managed edition, `grid-cell`'s preview says the edition cannot load `h3` and Enter keeps nothing. Verify with `cargo nextest run -p brightfield-shell --features managed-edition --test managed grid_cell::`.
- **Task 7** unit-tests both storage cases: known storage with one shape refuses, and unknown storage opens on the cursor's column. Its end-to-end test opens the form over a kept `make-geometry` step's preview.
- **Task 9** asserts that before `start` and `end` are typed the grid keeps the table's rows, nothing can be kept, and the status band names the missing value in arc's words; then the path's rows for a four-link network with a known cheapest route, and `reach` with `start` alone.
- **Task 10** also asserts the header-menu and key starts open the spine's pick, and the sentence said with no second table.
- **Task 12** asserts the same of `address_columns` and `address_geometry` before they are picked, then a forward match on a written address and on a postcode alone.

### Task 13: preview checks

- A test in `tests/generated_any_operation.rs` (or beside it) records each of the ten through arc into a folder, with its defaults and with each earth or reverse variant, and asserts the folder opens, lays out and previews each step.
- A test asserts a `GEOMETRY` cell in a preview's grid reads as well-known text (`POINT (1 2)`). If it reads as bytes, cast columns whose type's base is `GEOMETRY` to text in the page query the grid reads, for display only, and re-run.
- Verify: `cargo nextest run -p brightfield-shell --test shell generated_any_operation:: operation_measure_geometry::`. Expected: pass.

### Task 14: docs

- `docs/operation-forms.md`: the opening counts and list, the keys decision, and one new numbered decision for the map forms carrying the spec's calls. `docs/maps.md`: one line pointing at the forms. `changelog.d/map-operation-forms.md`. `docs/source-layout.md` if it lists `operation_ui`'s modules.
- Delete this plan and its spec.
- Verify: `cargo xtask ci --step changelog-entries` and `--step comment-citations`. Expected: pass.

## Before the pull request

Run the ten end-to-end files, `operation_registry::`, `operation_availability::`, `spine_pick::`, `palette_words::` and `overlay_wiring::` in the `shell` suite, and the managed test, since the gate leaves `brightfield-shell`'s suites to the nightly. Push, start `cargo xtask gate <pr>`, and put its totals in the pull request's description.

## What each check costs

- `cargo nextest run -p brightfield-keys`: under a minute warm.
- One `shell` suite file: a few minutes warm, longer after a pin move, which rebuilds arc and DuckDB's bindings.
- The managed suite builds the managed edition: tens of minutes cold.
- `cargo xtask gate <pr>`: the full gate, in its own lane.
