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
- **`shape_columns(begin)`**: the table's columns whose storage type's base is `GEOMETRY`, from `ColumnFacts::storage` read through `chart_kinds::type_base`, in the table's order. A shape column that carries a coordinate system is stored as `GEOMETRY('EPSG:4326')`, so the type is never compared whole.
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
- **`test-geometry-relation` needs two shape columns.** It refuses to begin only when every column's storage is known and fewer than two are shapes, saying it compares two shapes in the same row and that Join tables by place compares two tables. When storage is unknown, as over a kept step's preview, it opens on the cursor's column, takes as `other_geometry` another column named like a shape when there is one, and otherwise leaves it for the analyst to pick.
- **`geocode-address` and `route-network` open without an answer** until their required values are given (`address_columns` and `address_geometry`; `start`, and `end` for a path). The shared path sends every draft to arc as it does today, and no gate is added: the grid keeps the table's rows, and the status band carries arc's own sentence naming the value it needs. Guessing a start place or an address table's columns would preview a wrong answer.
- **Units are said where a number is asked.** Under `distance` and `tolerance` the form says the number is in the unit of the coordinates, or in metres when `surface` is `earth`. The words are Brightfield's own, written to `docs/copy-standard.md`.
- **A new column's name is offered, not required.** Each `into` shows arc's default as its hint.

## Step names

`<table>_shapes` (make), `<table>_measured_<geometry>`, `<table>_buffered_<geometry>`, `<table>_changed_<geometry>`, `<table>_overlaid_<other>`, `<table>_related_<geometry>`, `<table>_geocoded`, `<table>_gridded_<geometry>`, `<table>_routed`, `<table>_joined_by_place_<other>`. Columns are given bare (`By::Name`) since arc takes each as a name; the two-table names read the table under its role (`By::Read`).

## Keys and needs

Every bare and shifted grid letter is an operation's already, and the free Control letters are too few for ten. The ten take Control with Shift. On Linux and Windows the window's Cmd chords are Control chords, so three sets of letters are not free: those a global `cmd-shift-` command holds (`b`, `c`, `d`, `e`, `h`, `l`, `m`, `p`, `r`, `u`, `y`); the clipboard's (`c`, `v`, `x`), which the window's event layer turns into Copy, Paste and Cut before any key is read, Shift held or not; and `q`, `s` and `z`, left to quit, save and undo. The chords are `ctrl-shift-g` make shapes (geometry), `ctrl-shift-a` measure (area), `ctrl-shift-f` buffer (fatten), `ctrl-shift-t` transform, `ctrl-shift-o` overlay, `ctrl-shift-i` relation (intersects), `ctrl-shift-k` geocode (look up), `ctrl-shift-n` grid cell (a net of cells), `ctrl-shift-w` route (way) and `ctrl-shift-j` join by place.

Three of those letters have an unshifted global chord whose reader does not look at Shift today (`cmd-o` opens a file, `cmd-j` shows the console, `cmd-n` makes a new Protocol), so off the Mac Control-Shift-O would open the file picker. Those three readers are made to refuse a held Shift, as the readers of `cmd-b`, `cmd-p` and `cmd-w` already do; the plain chords keep working. The grid's key reader maps each chord by hand and gains a Control-Shift arm per letter. Three tests hold this: the key-collision test is extended to read a Global `cmd-` chord as the `ctrl-` chord it is off the Mac and to check Grid bindings against it; a new test holds that the window answers every Grid keystroke the registry lists; and a new test sends each of the ten chords as Linux and Windows report it (Control, the command modifier and Shift together) with the grid in front, and asserts that the operation starts and no global command does.

All ten are filed under Model in `operation_stage` and in the registry test's list, which otherwise file an unlisted operation under Shape. Needs are declared on each verb's registry entry: `NEEDS_COLUMN` for the seven one-table forms, and the same with `Condition::AnotherTable` for `overlay-geometry`, `geocode-address` and `join-spatial`. That a column is a shape is asked by `begin`, not by a new condition, because a step's preview has no storage types to check a condition against.

## Preview and extensions

Each of the ten declares DuckDB's `spatial` extension on its step, `grid-cell` declares the community `h3` beside it, and `route-network` declares the community `onager` alone; a step that measures on the earth sets `geometry_always_xy` first. The preview path already reads a step's declared extensions and any leading `LOAD` statements, and loads verified extensions before it locks the connection, installing a vetted one on a trusted Protocol in the download edition. It has no way to take a setting: a model runs after the connection's configuration is locked, and DuckDB v2.0.1 then answers `SET geometry_always_xy = true;` with "the configuration has been locked" (checked by hand). Three things change:

1. **The preview connection takes the axis order before it is locked.** When any step a preview runs, the draft's model included, opens (after its `LOAD` lines) with exactly `SET geometry_always_xy = true;`, the connection is given that setting after its extensions load and before it is locked, and the line is passed over when the model runs. A warm connection opened without the setting is opened again when a draft first needs it, and again without it when the draft stops needing it, as it is opened again for a newly needed extension; an edit that does not change the need costs nothing. Every other `SET` is refused as before. On a run arc sets the order from the first step that asks for it onward; a preview sets it for every step it runs once any of them asks. The two differ only for a hand-written step that runs earlier in the same preview and depends on the other order, which no step arc generates does.
2. `generated::parse_any_generated` accepts arc's `SET geometry_always_xy = true;` line after the `LOAD` lines, exactly as arc writes it, and still refuses any other `SET`. Today it accepts only `SET VARIABLE`, so a saved step that measures on the earth (a `measure-geometry` on `earth`, a reverse `geocode-address`, an earth `within_distance`) would not open again.
3. A shape cell in the grid reads as its well-known text, cut to the cell's width. This one is checked first and fixed only if it fails: if the preview's page hands the grid bytes, the page's query casts a column whose type's base is `GEOMETRY` to text for display only; the step's own table is untouched.

## Tests

- **A unit test per slot** in its own file: `begin`'s defaults, and that each choice switch empties what the new kind forbids.
- **A unit test of the driver**: a field is drawn only under its condition, and `switch` empties each field whose condition stopped holding.
- **An end-to-end test per operation** (`tests/operation_<op>.rs`, declared in the `shell` suite): started from the palette, its preview's columns asserted against a small fixture with known coordinates and a known answer, kept, saved, the manifest and model read back, and the Protocol run with the step's table read. The header menu and the key start the same draft for one operation of each start kind. `grid-cell` and `route-network` need their community extension on the machine, as `parse-xml`'s test needs `webbed`.
- **The registry tests** (`operation_registry.rs`, `operation_availability.rs`, the key-collision test) then hold each slot to arc's description. One of them, `every_place_names_an_operation_by_its_title`, starts every built form over a loaded table that holds no shape and looks for its heading, which a form that needs a shape rightly refuses. It is changed to start an operation that needs shapes over a table holding two shape columns and still read the title in the form's heading, and to assert that the refusal over the table with no shape opens with the operation's title.
- **An engine test** previews a model that opens with the axis-order line and reads rows, and one that opens with another `SET` and is refused.
- The managed suite gains one test: `grid-cell`'s preview in the managed edition says the edition cannot load `h3`, and keeps nothing.

## Docs

`docs/operation-forms.md` gains the ten in its opening count, their keys in the keys decision, and one numbered decision for the map forms with the calls below. `docs/maps.md` gains a line pointing at the forms. A `changelog.d/map-operation-forms.md` entry says what an analyst can now do. The spec and plan are deleted on this branch before it is called ready.

## Calls made on the owner's behalf

Each is reversible and leaves the ten operations and what they record unchanged.

1. One table-driven form for all ten, in place of ten hand-written ones.
2. Control-Shift chords on letters no global command holds on any platform, since no bare, shifted or Control letter is left for ten operations.
3. "Is this a shape" is asked by `begin` with a sentence that names the fix, not by a new registry condition.
4. `transform-geometry` opens on `centroid` and `buffer-geometry` on distance `1`, so each previews at once; `grid-cell` opens on resolution `7` (cells of about 5 square kilometres).
5. `make-geometry` proposes `EPSG:4326` only when FineType found a longitude and latitude pair.
6. `geocode-address` and `route-network` open with nothing guessed for their required values, and arc's sentence says what is missing.
7. A taken table's shape column is guessed from its name alone, and left to arc when no name fits.
8. A shape cell is shown as well-known text in the grid.
9. Step names as listed above.
10. A preview sets the axis order for its whole connection once any step it runs asks for it.
