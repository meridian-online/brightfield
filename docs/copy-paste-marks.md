# Copying, pasting and marking rows

Three things an explorer does by hand over the grid, none of which is a step: they take rows out, bring a table in, and mark rows to come back to. Read this before changing `grid_copy.rs`, `paste_table.rs`, `row_marks.rs`, or the window's `paste_sheet.rs` and `marks_sheet.rs`.

| What | Key | Also reached from |
| --- | --- | --- |
| Copy the cell, row or column under the cursor | `⌘C`, `,`, `\|` in the grid | the Edit menu, the ribbon's Grid tab, the palette |
| Copy the rows | `*` in the grid | the same |
| Paste a table | `⌘V` | the Edit menu, the ribbon's Connect tab, the palette |
| Mark the row selected, flagged or starred | `1`, `2`, `3` in the grid | the Edit menu, the ribbon's Grid tab, the palette |
| Mark the rows shown | `4` in the grid | the same |
| Show marked rows | `5` in the grid | the same, and a click on the count at the grid's foot |

The keys are digits and symbols because each bare and shifted letter over the grid already starts an operation on the cursor's column. The digits follow the order a row draws its marks in. Each digit, `|` and `*` is read from the text it types, not from its key, since a layout may put another symbol on a digit's key.

## Copying

- **A copy is tab-separated text**, which a spreadsheet, an editor and a message all take. A value holding a tab, a line break or a quote is quoted.
- **It is the stored value, not the formatted one.** The grid rounds and groups for reading; a copy is for working with. A missing value is empty. A list, object or binary value the grid cannot print is copied as the text DuckDB writes for it, and refused from a preview, which holds no such text.
- **The rows copied are every row the grid shows**, on screen or not, under its filter, its sort and a chart's selection. A copy stops at 100,000 rows or a million cells, and its toast says how many rows it took. With no rows shown it says so and leaves the clipboard alone.
- **A column and the rows carry their names on the first line; a cell and a row do not**, since a row is mostly pasted under others like it.
- **`⌘C` is the grid's only while the grid has the keys** and no text field does. Text highlighted in a label, such as why a preview was refused, is copied before the cell.

## Pasting

- **`⌘V` anywhere no field takes typing reads the clipboard as a table** and shows it over the window: a name, how the values are split, whether the first row holds the names, and the first rows. Nothing is written until Add.
- **Add writes a CSV file into the Protocol's folder and adds it as a source**, as a file chosen in the sources browser is added. The Protocol then holds its own copy, so it reruns and travels without the clipboard.
- **The file is written only once the add goes ahead**, after any question about a new chart, and is taken away if the add is refused. An existing file is never written over: a second paste of one name is `pasted_2.csv`. `marks` is refused as a name, since `marks.csv` is where the row marks are kept.
- **One row is not a table.** A sentence pasted by accident says so and opens nothing. The clipboard is read up to 20 MB.

## Marking rows

- **A mark is kept against the row's values, not its place.** The key is 64 bits of the MD5 of the row's values, leaving out the columns that say which file and line it came from. Only the table's own columns are read, by name: a column a chart derives beside them would give one row a different key in another chart or in the header band's own read. A column the open casts is read as the text it was cast from, since a chart over the same file may read that text uncast. The key is made from the JSON of the unnamed `row(...)`, which writes a time with a zone in UTC, so it is the same wherever the Mac is. A named struct's JSON would use the Mac's zone. A mark so stays on its row through a sort, a filter, a run and a reopen, with no key column asked of the explorer. Two rows holding the same values are marked together, and a row whose values change loses its marks.
- **Marks are saved at once, in `marks.csv` in the Protocol's folder**: a table's name, a mark and a row's key on each line. They are notes, not a step, so Save has nothing to record and no run reads them. The file is read again before each change, so two windows keep each other's marks; one that does not read as marks is refused and left alone. With no mark left the file goes.
- **The grid draws them at the row's leading edge**, a square, a flag and a star, each in its own place and in the text's ink. Colour in the grid means a column's kind and nothing else.
- **The foot counts them.** The count is of the table's rows, read on a worker since it reads the whole table; until it lands, the foot shows how many the file holds. A click on it, or `5`, offers the marked rows alone, each mark's alone, or every row.
- **Showing marked rows is not a filter to save.** It narrows what the grid reads and is not text in `where`, so the title is not marked unsaved. Moving to another table ends it. The header band and the Columns tab describe the marked rows while they are shown alone, as they do under a `where`.
- **Up to 100,000 rows of a table can be marked**, because the rows shown alone are named one by one in the grid's query.
- The page reads its rows' keys only once the table has a mark, so a table with none reads as it did.

`tests/grid_copy.rs`, `tests/paste_a_table.rs` and `tests/row_marks.rs` hold each of these by key and by command.
