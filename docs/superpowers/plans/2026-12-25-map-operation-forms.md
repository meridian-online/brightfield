# Plan: forms for the ten map operations

Spec: `docs/superpowers/specs/2026-12-25-map-operation-forms-design.md`. Read `docs/operation-forms.md` ("Adding an operation") and `docs/shell-tests.md` before Task 1.

## Before any task

`main` must compile against an arcform commit at or after `90531700`. Check with `git fetch origin && git show origin/main:Cargo.toml | grep 'package = "arcform"'` and, in a clone of arcform, `git merge-base --is-ancestor 90531700 <rev>`. Until that holds, nothing below can be built or tested, and this plan waits.

## Tasks

Tasks 3 to 12 each touch three files of their own plus one line in three shared lists, so they may be built side by side after Task 2. Each cargo command is one build slot; run one at a time.

| # | Task | Depends on |
|---|---|---|
| 1 | Bring `main` in; move the arc pin if it is short of `90531700`; add `unbuilt` slots and unbuilt key entries for the ten | none |
| 2 | The shared driver, `operation_ui/map_shapes.rs`, with its unit tests | 1 |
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
| 13 | Preview checks: generated-step reopen of all ten models; a shape cell reads as text | 3, 8 |
| 14 | Docs, changelog entry, delete the spec and plan | 3 to 13 |

### Task 1: pin and slots

- Merge `origin/main`. If its arcform `rev` already holds `90531700`, leave `Cargo.toml` alone. Otherwise set `rev` to arcform `main`'s head, run `cargo update -p arcform`, and follow README's "The arcform dependency".
- In `operation_ui/mod.rs`, add each of the ten to `OPERATIONS` in arc's order as `unbuilt`, with any other operation arc holds that has no slot, and correct the array's length.
- In `brightfield-keys/src/operations.rs`, add an entry per operation with `*_BUILT = false` and its Control-Shift chord from the spec, and list it in `all_operation_entries` and the order test.
- Verify: `cargo xtask ci --step fmt`, `--step clippy`, `cargo nextest run -p brightfield-keys`, and `cargo nextest run -p brightfield-shell --test shell operation_registry::`. Expected: pass, with `every_operation_arc_holds_has_one_slot` green and no key collision. A chord the collision test refuses is swapped for another Control-Shift letter here, once, for all later tasks.

### Task 2: the driver

- Write `map_shapes.rs` as the spec's "The shared form" says: `Field`, `form`, `switch`, `shape_columns`, `shape_or_refuse`, and `named_like_a_shape` for a taken table's columns.
- Unit tests in the file: a field is offered only under its condition; `switch` empties each field whose condition stopped holding and stores arc's default as empty; `shape_or_refuse` prefers the cursor's shape column, falls back to the first, refuses when storage is known and holds no shape, and opens on the cursor's column when storage is unknown.
- Verify: `cargo nextest run -p brightfield-shell map_shapes::`. Expected: pass.

### Tasks 3 to 12: one operation each

For each, in this order within the task:

1. Write the failing end-to-end test `crates/brightfield-shell/tests/operation_<op>.rs` from `tests/support/operations.rs`, and declare it in `tests/shell.rs`. The fixture is written by the test into its copy: a few rows with known coordinates and a known answer (for one-table forms, a `make-geometry` step recorded through `operation::record_step` or a `record_sql` table of `ST_Point` values gives the table of shapes). The test starts the form from the palette, asserts the draft's defaults and the preview's columns and one known cell, switches each choice once and asserts the forbidden values are emptied and the preview still holds, keeps, saves, reads the manifest and model back, reopens, and runs the Protocol and reads the step's table. Two-table forms start through the spine's pick as `operation_join_range.rs` does.
2. Fill the slot `operation_ui/<op>.rs` (fields, `begin`, `form`, `OperationUi`, `ui()`), with unit tests of `begin` and its switches; point `OPERATIONS` at it; flip its `*_BUILT`.
3. Verify: `cargo nextest run -p brightfield-shell --test shell operation_<op>:: operation_registry:: operation_availability::` and `cargo nextest run -p brightfield-keys`. Expected: pass. Then `cargo xtask ci --step fmt` and `--step clippy`, commit, and `cargo xtask ci --step comment-citations`.

Per-task particulars are the spec's table row for the operation. Beyond it:

- **Task 3** also asserts the header-menu start and the key start give the palette's draft, for the one-table kind.
- **Task 8** adds a test to the `managed` suite (declared as `docs/shell-tests.md` says): in the managed edition, `grid-cell`'s preview says the edition cannot load `h3` and Enter keeps nothing. Verify with `cargo nextest run -p brightfield-shell --features managed-edition --test managed grid_cell::`.
- **Task 9** asserts no preview is asked for until `start` and `end` are typed, then the path's rows for a four-link network with a known cheapest route.
- **Task 10** also asserts the header-menu and key starts open the spine's pick, and the sentence said with no second table.
- **Task 12** asserts no preview until `address_columns` and `address_geometry` are picked, then a forward match on a written address and on a postcode alone.

### Task 13: preview checks

- A test in `tests/generated_any_operation.rs` (or beside it) records each of the ten through arc into a folder and asserts the folder opens, lays out and previews each step. Fix `generated::parse_any_generated` only for a model it refuses.
- A test asserts a `GEOMETRY` cell in a preview's grid reads as well-known text (`POINT (1 2)`). If it reads as bytes, cast `GEOMETRY` columns to text in the page query the grid reads, for display only, and re-run.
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
