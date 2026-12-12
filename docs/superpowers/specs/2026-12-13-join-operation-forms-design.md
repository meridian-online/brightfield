# Window operation forms for the eight join operations

## Goals

Expose all eight remaining join and record-matching operations from arc's catalogue in Brightfield's window, matching `docs/operation-forms.md` and the live-preview pattern of the existing operation forms:

1. `join-positional` ("Put tables side by side")
2. `set-operation` ("Intersect or subtract tables")
3. `compare-tables` ("Compare two tables")
4. `join-range` ("Join on a range or nearest time")
5. `join-fuzzy` ("Join on approximate matches")
6. `group-matches` ("Group matched records")
7. `merge-tables` ("Merge into a table")
8. `pick-survivor` ("Pick a surviving record")

Each operation starts from its Grid shortcut, a column header's menu, the Model ribbon tab, the Data menu, and the command palette (finding it by catalogue title, long name, sentence, or alias). Operations requiring a second table (`other`) open the spine pick first (`Start::Spine { role: "other" }`) and propose sensible live-preview defaults from the Protocol model and shared columns. Each form draws in the inspector's Operation section with bounded scrollable lists (`operation_ui/form.rs`), clears mode-forbidden parameters on mode switches, previews arc's generated SQL live on `WarmPreview`, keeps an unsaved step on `Enter`, saves through `arc operation record`, and reopens cleanly as an unrun generated step.

## Non-goals

- Adding SQL generation in Brightfield: every preview and save uses arc's own SQL model.
- Changing `join-tables` or `append-rows` behaviour or shortcuts.
- Changing how the spine pick ranks or loads candidates.
- Building the nine remaining statistical or ML operation forms (`find-similar` through `resample-series`).

## Shared infrastructure changes

1. **Single-line `CREATE OR REPLACE TABLE ... AS SELECT ...;` in `generated::parse_any_generated` (`crates/brightfield-shell/src/generated.rs`):** `merge-tables` emits `CREATE OR REPLACE TABLE "<step>" AS SELECT * FROM <table>;` on a single line inside `BEGIN TRANSACTION; ... COMMIT;` ahead of its `MERGE INTO` / `DELETE` / `UPDATE` / `INSERT` statements. `parse_any_generated` accepts `line == want_create || line.starts_with(&format!("{want_create} "))` while still requiring no second `CREATE ` statement afterwards and only `BEGIN TRANSACTION;`, `SET VARIABLE `, or `SELECT CASE WHEN ` statements ahead of it.
2. **Dynamic upstream table reload and `other_tables` on `BegunWith` / `FormCx`:** Generalise `operation_host.rs`'s `patch_reads_tables` check to track `reads_tables` for every non-Grid-patch draft so selecting or clearing an optional table role (such as `group-matches`'s optional `nodes` table) reopens `DraftReads` over the updated tables. Carry `other_tables: Vec<(String, Vec<String>)>` on `BegunWith` and expose `other_tables: &'a [(String, Vec<String>)]` on `FormCx` (populated from `OperationContext::tables` excluding the table in front) without altering `Begin`.
3. **Key registry, stage mapping, and token dispatch:** Register all eight operations in `crates/brightfield-keys/src/operations.rs` in arc's order (right after `append-rows`), file all eight under `Stage::Model` in `operation_stage` (matching `arc operation describe`), add `consume_unshifted` arms for the new bare Grid keys (`c`, `d`, `g`, `n`, `p`) and `shift-j` in `crates/brightfield-shell/src/window/keys.rs`, and document the keys in `crates/brightfield-keys/tests/data/keymap-research.md`.

## Per-operation design

| Operation | Key | Needs | Starts | Step name | Defaults and mode rules |
|---|---|---|---|---|---|
| `join-positional` | `p` | `AnotherTable` | Spine (`other`), Cell, Header Menu | `<table>_beside_<other>` | No required args; optional `order_by`, `other_order_by`, `prefix` |
| `set-operation` | `n` | `AnotherTable` | Spine (`other`), Cell, Header Menu | `<table>_set_<other>` | `kind = intersect`, optional `all` toggle; seeds `columns` to shared columns when table column counts differ so preview runs live |
| `compare-tables` | `d` | `AnotherTable` | Spine (`other`), Cell, Header Menu | `<table>_compared_to_<other>` | `mode = rows` with proposed key (or `summary` when no shared column); clears `include_same` and `status_column` off `rows`; seeds/requires `columns` in `cells`; clears `columns` in keyless `summary`; keeps `keys` and `columns` disjoint |
| `join-range` | `r` | `AnotherTable` | Spine (`other`), Cell, Header Menu | `<table>_range_joined_<other>` | `mode = asof` on cursor/shared column (seeding `other_on` if `other` lacks `on`); clears `end_column`/`range_start`/`range_end`/`bounds` in `asof`, clears `direction`/`other_on`/`tolerance` in `between`/`overlap`, clears `end_column` in `between` |
| `join-fuzzy` | `z` | `AnotherTable` | Spine (`other`), Cell, Header Menu | `<table>_fuzzy_joined_<other>` | Text `left_column`, `right_column` if `other` lacks it, `metric = jaro_winkler`, `threshold = 0.8`; switches default threshold between `0.8` (similarity) and `2` (edit distance) when changing metric family |
| `group-matches` | `g` | Table | Cell, Header Menu | `<table>_grouped` | Pairs `left_column` and `right_column` (preferring matching storage family); optional `nodes` selector from `FormCx::other_tables` with `node_column` (cleared when `nodes` is unset) |
| `merge-tables` | `shift-j` | `AnotherTable` | Spine (`other`), Cell, Header Menu | `<table>_merged_with_<other>` | `mode = upsert` with proposed `keys`; supports all 6 modes (`upsert`, `update_only`, `insert_new`, `sync_flag`, `replace_slice`, `history`), clearing mode-forbidden args and keeping `slice_by`/`range_column` mutually exclusive in `replace_slice` |
| `pick-survivor` | `c` | Table | Cell, Header Menu | `<table>_survivor_by_<group>` | `group_by` = cursor/first column, structured JSON `rules` seeded with `max` per non-group column; supports all 12 strategies, clearing `order_by` off ordered strategies, `separator` off `concat`, and `ignore_nulls = false` on `longest`/`shortest`; optional `default_order_by` and `count_column` |

## Calls made on the owner's behalf

All calls below are reversible without changing what gets built:

- **Grid shortcuts:** `p` (`join-positional`, paired with `shift-p` pivot), `n` (`set-operation`, `∩` intersect, paired with `shift-n` normalise), `d` (`compare-tables`, diff, paired with `shift-d` fill rows), `r` (`join-range`, range, paired with `shift-r` rename), `z` (`join-fuzzy`, fuzzy, paired with `shift-z` scale), `g` (`group-matches`, group, paired with `shift-g` rollup), `shift-j` (`merge-tables`, merge/upsert, paired with `j` cursor down), and `c` (`pick-survivor`, collapse to survivor, paired with `shift-c` add check). Every bare letter refuses a held Shift so shifted operations never collide.
- **Stage placement:** All eight operations sit under `Stage::Model` in the ribbon and Data menu, matching `arc operation describe`'s `"stage": "model"`.
- **Optional `nodes` table in `group-matches`:** Because `nodes` is optional in arc, `group-matches` starts directly in its form without forcing a spine pick and offers an inline `nodes` table selector populated from the Protocol's other tables.
- **Live-preview defaults:** `set-operation` pre-selects shared columns when the two tables have different column counts; `join-fuzzy` swaps threshold defaults (`0.8` vs `2`) across similarity vs edit-distance metric families; `pick-survivor` seeds `max` rules so previews evaluate on any table without needing `order_by` first.
