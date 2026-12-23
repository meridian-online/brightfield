# Forms for matching records and standardising addresses, names and phone numbers

## Goal

arc now splits United States addresses with a SQL operation (`parse-address`), and holds three new operators beside `splink@1`: `reconcile@1` (match a column to a reference service), `standardise_contact@1` (people's names and phone numbers) and `parse_international_address@1` (addresses from any country, through libpostal and a downloaded model). Brightfield's window offers none of the five. This change makes each one findable from the palette, configurable in a form, kept, saved through arc and run, following `docs/operation-forms.md`.

## What the analyst gets

| arc name | Kind | Catalogue title | Stage | Starts from |
|---|---|---|---|---|
| `parse-address` | operation | Split US addresses | Shape | `ctrl-u` on a cell, a column header's menu, the Shape ribbon tab, the Data menu, the palette |
| `standardise_contact` | operator | Standardise names and phone numbers | Shape | palette, Shape ribbon tab, Data menu, over a table |
| `parse_international_address` | operator | Split international addresses | Shape | palette, Shape ribbon tab, Data menu, over a table |
| `reconcile` | operator | Match names to a reference service | Model | palette, Model ribbon tab, Data menu, over a table |
| `splink` | operator | Score record pairs with Splink | Model | palette, Model ribbon tab, Data menu, on any editable Protocol |

Titles, sentences and search words come from arc's catalogue, so "libpostal", "Wikidata", "E.164" and "ZIP code" each find their form.

## Design

### The arc pin

- The workspace's `arc` rev moves to the commit that added the five (`e4c83a72`), with `Cargo.lock`.
- `brightfield-shell` turns on arc's `libpostal` feature beside `cli` and `opendal`. Without it arc refuses a `parse_international_address` step before any step of the run starts, so a form for it would record a step this app could never run. The feature compiles libpostal's C source with `make` and a C compiler, and links it statically (MIT). GCC 14 and later also need `CFLAGS=-Wno-incompatible-pointer-types`, which arc sets in its own `.cargo/config.toml`; Cargo does not apply that file to a dependency, so the README and `CONTRIBUTING.md` say it. It is not set in Brightfield's `.cargo/config.toml`, where it would reach every C build in the workspace, DuckDB's included.
- arc's DuckDB and sqlparser versions did not move, so no other pin moves.

### `parse-address`: an operation form

A 63rd slot in `OPERATIONS`, after `tokenise-text` and before the four file-writing slots, in arc's order.

- **Needs** a column (`NEEDS_COLUMN`), as `parse-xml` does.
- **Draft**: `column` is the cursor's column. `prefix` and `keep_source` are left unset, so arc's defaults (`address_`, keep the source) apply.
- **Form** in the Operation section: the column (single select), the prefix (text, shown as `address_` until typed), and a "keep the address column" toggle. A caption says the fifteen parts it adds.
- **Keeps** on Enter, with a live preview. The model loads DuckDB's `us_address_standardizer` community extension, which the preview verifies and loads before it locks its connection, and installs on a trusted full-edition Protocol, exactly as `parse-xml` does for `webbed`. The managed edition, which installs no extension, says so in the words it already uses.
- **Step name**: `<table>_address_<column>`.
- **Reopen**: the model is a guarded transaction that creates the table and then renames its columns. `generated::parse_any_generated` and the preview must read it; where they do not yet, they are extended, with a test on arc's real model text.

### Operator slots

Each is a `static OperatorUi` under `operator_ui/`, listed in `OPERATORS`, with its `OP_*_BUILT` flag on in the key registry. The shared schema form draws every field. No slot takes a key.

- **`standardise_contact`** starts over a table (`input`). Defaults: `output` is `<table>_contacts`; `name_column` and `phone_column` are proposed from the cursor's column and the table's column names, read as whole words split on `_`, spaces and a change of case: a name with the word `phone`, `mobile`, `tel`, `telephone` or `fax` is a phone column, and one with the word `name` is a name column, so `home_tel` is a phone column and `hotel` is not. A name with both words (`phone_name`) is a name column. The cursor's column wins for whichever it reads as, and one column is never proposed for both. `phone_region` is left unset, and the form's drop-down offers arc's 245 regions. Step name `<table>_contacts`.
- **`parse_international_address`** starts over a table (`input`). Defaults: `output` is `<table>_addressed`, `column` is the cursor's column, or the first whose name holds `address`, or the first. Step name `<table>_addressed_<column>`.
- **`reconcile`** starts over a table (`input`). Defaults: `output` is `<table>_matched`, `column` is the cursor's or first column. `service` and `threshold` start empty: the service receives the column's values, and each service scores on its own scale, so neither has a safe default. Step name `<table>_matched_<column>`.
- **`splink`** starts on any editable Protocol (`OperatorStart::Protocol`), since it reads Parquet files and not tables. Defaults: one empty `inputs` card, and `out` as `build/matches.parquet`. The form draws the inputs as cards (role and path), the model file, and both thresholds; arc refuses both thresholds set at once. That fault names no field, so the form draws it once below the fields, as it draws every fault without a path, and does not keep. Step name `score_pairs`.

### A slot's notes

`OperatorUi` gains an optional `notes: fn(&OperatorDraft) -> Vec<String>`. The form draws each line under its "No live preview" notice, in the same muted ink. Two slots use it:

- `reconcile`: "Sends the values of `<column>` to `<service host>`." Before either is given, it says the column's values are sent to the service named below.
- `parse_international_address`: "Needs the libpostal address model, downloaded once for this Mac. Run shows its size and asks before downloading."

### The download is said before it starts

Nothing new is built here: the pack gate in `docs/downloaded-assets.md` already covers it, and libpostal is the first real pack to pass through it.

- After Save, the open check runs its preflight and the canvas band reads `Needs International addresses (libpostal) (<size>)`: the band and the sheet print the pack's name as arc's catalogue gives it.
- Run raises the Download confirmation sheet with the pack's download and on-disk sizes, the step that reads it, and Download & run or Cancel.

A test holds both against arc's built-in catalogue, with an empty assets folder and no download.

### The managed edition

`beyond_edition::OPERATORS` lists `standardise_contact`, `parse_international_address` and `reconcile` with no outside program: each runs inside arc. `splink` stays listed under `uv`, so a Protocol holding its step opens restricted in the managed edition as it does today.

## Tests

`brightfield-shell`'s `shell` suite, which the nightly runs in full; each is run by hand before the push.

| Form | Found, kept, saved | Run |
|---|---|---|
| `parse-address` | key, header menu and palette; live preview with the address parts; Save; reopen | The saved Protocol runs through arc and the table holds `address_city` |
| `standardise_contact` | palette by "E.164"; defaults pass arc's check | Real run; names and phone numbers hold arc's known answers |
| `reconcile` | palette by "Wikidata"; the note names the column and host | Real run against a reconciliation service the test serves on `127.0.0.1` |
| `parse_international_address` | palette by "libpostal"; the note | Save shows the band with the pack's name and size; Run raises the sheet with both sizes; Cancel leaves it unrun. Running with the real model is a test marked `#[ignore]` that the nightly's network script runs against a store of the gate's own that outlives a run, fetching the pack the first time |
| `splink` | palette by "record linkage" or its title; inputs, model and threshold filled; both thresholds refused | Real run through `uv`, which fetches Splink from the network: a network test the nightly's network script lists |

Unit tests hold each slot's defaults to `check_operator_with`, and `operation_registry.rs` and `operation_availability.rs` cover the new operation as they do the others.

## Not in this change

- Training a Splink model, or drawing its match weights.
- A picker of known reconciliation services, or a secret picker for `headers_env`: the form's plain fields stand.
- A review workbench for `reconcile`'s `review` rows.
- Forms for the four file-writing operations.
- libpostal on Windows or Linux builds: macOS is the validated target, and the feature's build there is not tried.

## Calls made on the owner's behalf

Each is reversible.

1. **Brightfield builds arc with `libpostal` on.** The alternative, leaving the international form out, would drop a form the request names. The cost is a C library compiled into every build of the app, the managed edition included.
2. **`ctrl-u` for Split US addresses**, in the family of Control keys the other extension-backed operations use.
3. **`reconcile` has no default service or threshold.** A default service would send a column's values to a third party on one Enter.
4. **`splink` starts from the Protocol, not from a table.** Its inputs are Parquet files; a start that guessed `build/<table>.parquet` would name files that do not exist.
5. **The download's size is said by the band after Save and the sheet at Run**, not by a figure in the form, so one place states it and it cannot drift from arc's catalogue.
6. **Running libpostal with its real model belongs to the nightly's network script, not the gate.** The gate downloads nothing. The nightly runs with a scratch home folder, so the script keeps the pack in a folder of the gate's own (`~/.cache/meridian/gate/assets`, 1.9 GB) that outlives a run: it fetches the 763 MB pack there the first time and reuses it after, and its status is an alarm that does not make `main` red.
