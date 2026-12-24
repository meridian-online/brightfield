# Forms for the ten map operations

## Goal

arc's catalogue holds ten operations over map shapes: `make-geometry`, `measure-geometry`, `buffer-geometry`, `transform-geometry`, `overlay-geometry`, `test-geometry-relation`, `geocode-address`, `grid-cell`, `route-network` and `join-spatial`. Brightfield's window offers none of them. This work gives each a slot, so an analyst can make shapes from coordinates, measure and change them, cut one table's shapes by another's, and join two tables by place, without writing spatial SQL.

Each form is found from the palette, previewed as it is made, kept on Enter, recorded through arc on Save and run, as `docs/operation-forms.md` says every operation is.

## What must be true first

The ten operations are in arcform from commit `90531700` (arcform pull request 368). Between Brightfield's pin (`5e2bc254`) and that commit, arcform made a Protocol's step list private (arcform pull request 397), and Brightfield does not compile against an arc after that change until its own readers of the step list are moved. That move is separate work, in progress, and is not part of this change. **This build starts once `main` compiles against an arcform commit at or after `90531700`.** If `main`'s pin is already there, this branch adds slots only. If `main` compiles against the new step list but its pin is still short of `90531700`, this branch moves the pin forward to the newest arcform `main` commit and adds an `unbuilt` slot for each operation arc gained that no one has built.

## Non-goals

- No new chart or map drawing. A table of shapes is drawn by the `geo` mark as it is today (`docs/maps.md`).
- No geocoding service. `geocode-address` looks an address up in a table the analyst supplies, as arc defines it.
- No change to arc's SQL, checks or words. Brightfield writes no operation's SQL.
- No install of `h3` or `onager` in the managed edition, which loads no extension. There `grid-cell` and `route-network` are offered and their preview says calmly that the edition cannot load the extension, as `parse-xml` does for `webbed`.
- No move of Brightfield's readers of the step list (see above).

## The shared form

Nine of the ten ask the same way: pick the column of shapes, pick a kind, give the numbers that kind needs. One driver draws all nine from a table of fields, so nine files hold a table and a `begin`, not nine hand-written forms. `join-spatial` uses the same driver and the same fields.

`crates/brightfield-shell/src/operation_ui/map_shapes.rs` holds the driver:

- **`Field`**: one row of the form. Its kinds are a column of the table in front, a column of the table read under a role, a list of columns of that table, one word of a few (chips), a number, a line of text, and a new column's name. Each carries its draft key, its caption, and an optional condition `when: (key, values)` naming the choice it is shown under.
- **`form(draft, ui, cx, fields)`**: draws each field whose condition holds, inside `scroll_form`, with the pickers `form.rs` already has (`column_single_select`, `column_checklist`, `choice_row`, `text_field`).
- **`switch(draft, fields, key, value)`**: sets a choice and empties every field whose condition no longer holds, so a value arc refuses under the new kind never stays in the draft. A choice set to arc's default is stored empty, as the other forms store it.
- **`shape_columns(begin)`**: the table's columns stored as `GEOMETRY`, from `ColumnFacts::storage`, in the table's order.
- **`shape_or_refuse(begin, title)`**: the column a draft opens on: the cursor's column when it is a shape, else the first shape column. When every column's storage is known and none is a shape it refuses with "`<title>` needs a column of map shapes. Make one first with `<make-geometry's title>`." When storage is unknown (a step's preview with no profile) it opens on the cursor's column and lets arc or DuckDB refuse.

Each operation's own file (`operation_ui/<op>.rs`) holds its `static FIELDS`, its `begin`, a three-line `form` that calls the driver, and its `OperationUi`, so the registry's one-file-per-operation rule holds and the operations can be built side by side.

## The ten slots

All ten are `Stage::Model` (arc's stage), `Keeps::OnEnter`, with a form in the Operation section and no in-place field.

| Operation | Starts | Opens as | Fields (shown under) |
|---|---|---|---|
| `make-geometry` | cell, header menu | `coordinates` with `x` and `y` from the table's coordinate pair when FineType found one, and `crs` `EPSG:4326`; else `wkt` on the cursor's column when it is text; else `coordinates` with `x`, `y` empty | format; x, y (`coordinates`); column (others); crs; unreadable; into |
| `measure-geometry` | cell, header menu | `area` on the shape column | geometry; measure; surface; other_geometry (`distance`); into |
| `buffer-geometry` | cell, header menu | distance `1` on the shape column | geometry; distance; segments; into |
| `transform-geometry` | cell, header menu | `centroid` on the shape column, which needs no number | geometry; change; to_crs, from_crs (`reproject`); tolerance (`simplify`); into |
| `overlay-geometry` | spine (`other`), cell, header menu | `intersection`, with `other_geometry` the taken table's column of the same name, else its first column named like a shape | geometry; other_geometry; kind; prefix (`intersection`, `union`) |
| `test-geometry-relation` | cell, header menu | `intersects` on the first two shape columns | geometry; other_geometry; relation; distance, surface (`within_distance`); into |
| `geocode-address` | spine (`addresses`), cell, header menu | `forward` with `address` the cursor's column | mode; address (`forward`); geometry (`reverse`); address_columns; address_geometry; postcode_column (`forward`); max_distance (`reverse`); into; matched_on_column, match_count_column (`forward`); distance_column (`reverse`) |
| `grid-cell` | cell, header menu | resolution `7` on the shape column | geometry; resolution; into; boundary_column |
| `route-network` | cell, header menu | `path`, with `from_column` and `to_column` the first two columns named like link ends (`from`, `to`, `source`, `target`, `origin`, `destination`), else the table's first two | from_column; to_column; cost_column; directed; mode; start; end (`path`); max_cost (`reach`) |
| `join-spatial` | spine (`other`), cell, header menu | `intersects`, `left`, `other_geometry` as overlay picks it | geometry; other_geometry; relation; distance, surface (`within_distance`); kind; prefix |

Notes on particular rows:

- **A taken table's shape column.** The spine hands `begin` a taken table's column names and not their types. `other_geometry` is left empty when the taken table has a column of the same name as `geometry` (arc's default), and otherwise is the first of its columns named `geometry`, `geom`, `shape`, `wkb_geometry` or `the_geom`, compared without case; with none of those it is left empty and arc's refusal names the column.
- **`test-geometry-relation` needs two shape columns** and refuses to begin with one, saying it compares two shapes in the same row and that Join tables by place compares two tables.
- **`geocode-address` and `route-network` do not preview until a required value is typed** (`address_columns` and `address_geometry`; `start` and `end`). The form opens, the status band says what the draft needs, and the grid keeps the table's rows. Guessing a start place or an address table's columns would preview a wrong answer.
- **Units are said where a number is asked.** Under `distance` and `tolerance` the form says the number is in the unit of the coordinates, or in metres when `surface` is `earth`. The words are Brightfield's own, written to `docs/copy-standard.md`.
- **A new column's name is offered, not required.** Each `into` shows arc's default as its hint.

## Step names

`<table>_shapes` (make), `<table>_measured_<geometry>`, `<table>_buffered_<geometry>`, `<table>_changed_<geometry>`, `<table>_overlaid_<other>`, `<table>_related_<geometry>`, `<table>_geocoded`, `<table>_gridded_<geometry>`, `<table>_routed`, `<table>_joined_by_place_<other>`. Columns are given bare (`By::Name`) since arc takes each as a name; the two-table names read the table under its role (`By::Read`).

## Keys and needs

Every bare and shifted grid letter is an operation's already, and the free Control letters are too few for ten. The ten take Control with Shift, each by a letter of its own word: `ctrl-shift-g` make shapes (geometry), `ctrl-shift-m` measure, `ctrl-shift-b` buffer, `ctrl-shift-t` transform, `ctrl-shift-o` overlay, `ctrl-shift-r` relation, `ctrl-shift-a` geocode (address), `ctrl-shift-h` grid cell (hexagon), `ctrl-shift-w` route (way), `ctrl-shift-j` join by place. The key-collision test in `brightfield-keys` decides whether each is free; a chord it refuses is replaced by another Control-Shift letter of the operation's words.

Needs are declared on each verb's registry entry: `NEEDS_COLUMN` for the seven one-table forms, and the same with `Condition::AnotherTable` for `overlay-geometry`, `geocode-address` and `join-spatial`. That a column is a shape is asked by `begin`, not by a new condition, because a step's preview has no storage types to check a condition against.

## Preview and extensions

Each of the ten declares DuckDB's `spatial` extension on its step, `grid-cell` declares the community `h3` beside it, and `route-network` declares the community `onager` alone; a step that measures on the earth sets `geometry_always_xy` first. The preview path already reads a step's declared extensions and any leading `LOAD` and `SET` statements, and loads verified extensions before it locks the connection, installing a vetted one on a trusted Protocol in the download edition. Two things are checked and fixed only if they fail:

1. `generated::parse_any_generated` accepts each of the ten models, including a `SET geometry_always_xy = true;` line before the table is made.
2. A shape cell in the grid reads as its well-known text, cut to the cell's width. If the preview's page hands the grid bytes, the page's query casts a `GEOMETRY` column to text for display only; the step's own table is untouched.

## Tests

- **A unit test per slot** in its own file: `begin`'s defaults, and that each choice switch empties what the new kind forbids.
- **A unit test of the driver**: a field is drawn only under its condition, and `switch` empties each field whose condition stopped holding.
- **An end-to-end test per operation** (`tests/operation_<op>.rs`, declared in the `shell` suite): started from the palette, its preview's columns asserted against a small fixture with known coordinates and a known answer, kept, saved, the manifest and model read back, and the Protocol run with the step's table read. The header menu and the key start the same draft for one operation of each start kind. `grid-cell` and `route-network` need their community extension on the machine, as `parse-xml`'s test needs `webbed`.
- **The registry tests** (`operation_registry.rs`, `operation_availability.rs`, the key-collision test) then hold each slot to arc's description.
- The managed suite gains one test: `grid-cell`'s preview in the managed edition says the edition cannot load `h3`, and keeps nothing.

## Docs

`docs/operation-forms.md` gains the ten in its opening count, their keys in the keys decision, and one numbered decision for the map forms with the calls below. `docs/maps.md` gains a line pointing at the forms. A `changelog.d/map-operation-forms.md` entry says what an analyst can now do. The spec and plan are deleted on this branch before it is called ready.

## Calls made on the owner's behalf

Each is reversible and leaves the ten operations and what they record unchanged.

1. One table-driven form for all ten, in place of ten hand-written ones.
2. Control-Shift chords, since no bare, shifted or Control letter is left for ten operations.
3. "Is this a shape" is asked by `begin` with a sentence that names the fix, not by a new registry condition.
4. `transform-geometry` opens on `centroid` and `buffer-geometry` on distance `1`, so each previews at once; `grid-cell` opens on resolution `7` (cells of about 5 square kilometres).
5. `make-geometry` proposes `EPSG:4326` only when FineType found a longitude and latitude pair.
6. `geocode-address` and `route-network` open without a preview until their required values are given.
7. A taken table's shape column is guessed from its name alone, and left to arc when no name fits.
8. A shape cell is shown as well-known text in the grid.
9. Step names as listed above.
