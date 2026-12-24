# Copying, pasting, marking rows and the Protocol's versions

Four things an explorer does by hand over the grid, none of which is a step: they take rows out, bring a table in, mark rows to come back to, and go back to an earlier state of the Protocol. Read this before changing `grid_copy.rs`, `paste_table.rs`, `row_marks.rs`, `versions.rs`, `brightfield-protocol`'s `protocol_history.rs`, or the window's `paste_sheet.rs`, `marks_sheet.rs` and `protocol_versions.rs`.

| What | Key | Also reached from |
| --- | --- | --- |
| Copy the cell, row or column under the cursor | `⌘C`, `,`, `\|` in the grid | the Edit menu, the ribbon's Grid tab, the palette |
| Copy the rows | `*` in the grid | the same |
| Paste a table | `⌘V` | the Edit menu, the ribbon's Connect tab, the palette |
| Mark the row selected, flagged or starred | `1`, `2`, `3` in the grid | the Edit menu, the ribbon's Grid tab, the palette |
| Mark the rows shown | `4` in the grid | the same |
| Show marked rows | `5` in the grid | the same, and a click on the count at the grid's foot |
| List the Protocol's versions, or the chart's again | `p` in the Versions panel | the switch at the panel's head, the palette |

The keys are digits and symbols because each bare and shifted letter over the grid already starts an operation on the cursor's column. The digits follow the order a row draws its marks in.

## Copying

- **A copy is tab-separated text**, which a spreadsheet, an editor and a message all take. A value holding a tab, a line break or a quote is quoted.
- **It is the stored value, not the formatted one.** The grid rounds and groups for reading; a copy is for working with. A missing value is empty.
- **The rows copied are every row the grid shows**, on screen or not, under its filter, its sort and a chart's selection. A copy stops at 100,000 rows or a million cells, and its toast says how many rows it took.
- **A column and the rows carry their names on the first line; a cell and a row do not**, since a row is mostly pasted under others like it.
- **`⌘C` is the grid's only while the grid has the keys** and no text field does.

## Pasting

- **`⌘V` anywhere no field takes typing reads the clipboard as a table** and shows it over the window: a name, how the values are split, whether the first row holds the names, and the first rows. Nothing is written until Add.
- **Add writes a CSV file into the Protocol's folder and adds it as a source**, as a file chosen in the sources browser is added. The Protocol then holds its own copy, so it reruns and travels without the clipboard.
- **The file is written only once the add goes ahead**, after any question about a new chart, and is taken away if the add is refused. An existing file is never written over: a second paste of one name is `pasted_2.csv`. `marks` is refused as a name, since `marks.csv` is where the row marks are kept.
- **One row is not a table.** A sentence pasted by accident says so and opens nothing. The clipboard is read up to 20 MB.

## Marking rows

- **A mark is kept against the row's values, not its place.** The key is 64 bits of the MD5 of the row's values, leaving out the columns that say which file and line it came from. A mark so stays on its row through a sort, a filter, a run and a reopen, with no key column asked of the explorer. Two rows holding the same values are marked together, and a row whose values change loses its marks.
- **Marks are saved at once, in `marks.csv` in the Protocol's folder**: a table's name, a mark and a row's key on each line. They are notes, not a step, so Save has nothing to record and no run reads them. The file is read again before each change, so two windows keep each other's marks; one that does not read as marks is refused and left alone. With no mark left the file goes.
- **The grid draws them at the row's leading edge**, a square, a flag and a star, each in its own place and in the text's ink. Colour in the grid means a column's kind and nothing else.
- **The foot counts them.** The count is of the table's rows, read on a worker since it reads the whole table; until it lands, the foot shows how many the file holds. A click on it, or `5`, offers the marked rows alone, each mark's alone, or every row.
- **Showing marked rows is not a filter to save.** It narrows what the grid reads and is not text in `where`, so the title is not marked unsaved. Moving to another table ends it.
- **Up to 100,000 rows of a table can be marked**, because the rows shown alone are named one by one in the grid's query.
- The page reads its rows' keys only once the table has a mark, so a table with none reads as it did.

## The Protocol's versions

- **The Versions panel lists the chart's versions or the Protocol's.** A switch at its head goes between them. With no chart to list it lists the Protocol's, and the switch is not drawn. arc records the Protocol's versions as it writes `arcform.yaml`, and the panel says which steps each one added, changed or removed.
- **Stepping back writes the folder and opens the Protocol again**, where a chart's step back is an unsaved edit. A Protocol's tables are made by a run, so there is no preview to draw under the cursor.
- **A step's SQL goes back with it.** `arcform.yaml` names SQL files and does not hold them, so each is put back as the history says that version last held it, just before the next version. Editing a step's SQL alone writes no version, so the edit belongs to the version it was made in and goes back with it. SQL rewritten in the same action as a change to the steps, such as a join rewritten to do without its cleaning step, belongs to the version that action made. Removing a step, by a Save or by dropping a join, records its SQL before the file is deleted, so the step can come back. A version whose SQL was not kept is refused before anything is written.
- **A step back is undone the same way.** What it replaces is recorded first, so it is listed and can be stepped back to. A version that differs from now in its SQL alone is refused, because the history does not record the same steps twice in a row and what was replaced would be in no version.
- **It is refused over unsaved work, during a run, and to a version from before a source was added.** The folder's record of its sources is not part of a version, so such a version would leave the two disagreeing.

`tests/grid_copy.rs`, `tests/paste_a_table.rs`, `tests/row_marks.rs` and `tests/protocol_versions.rs` hold each of these by key and by command.
