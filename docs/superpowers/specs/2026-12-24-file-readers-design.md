# Opening archives, statistics files, PDF, YAML, logs, ODS, Google Sheets, XML and HTML tables

## Goal

arc gained readers for files DuckDB does not open by itself. Each of them becomes reachable in Brightfield's window: found from the palette, configured in a form, kept, saved through arc, and run.

| Reads | arc's step | In the window |
|---|---|---|
| YAML | `read-yaml` operation | a form in the Operation section |
| Web-server access logs, syslog | `read-log` operation | a form |
| OpenDocument spreadsheets | `read-ods` operation | a form |
| Google Sheets | `read-google-sheet` operation | a form |
| XML records | `read-xml` operation | a form |
| HTML tables | `read-html-table` operation | a form |
| zip, tar, gzipped tar, gzip | `archive_extract@1` operator | an operator slot, drawn by the shared schema form |
| SAS, SPSS, Stata | `statistics_read@1` operator | an operator slot |
| PDF text and metadata | `pdf_read@1` operator | an operator slot |
| Windows event logs | `evtx_read@1` operator | an operator slot |

It follows `docs/operation-forms.md`: Brightfield writes no operation's SQL, a preview runs the model arc writes, and Save records what `arc operation record` or `arc operator record` writes.

## Non-goals

- New file kinds in the Add sources sheet. See the first call below.
- Forms for the other operations the new arc holds: `read-elements`, `parse-address`, `write-xlsx`, `write-xml`, `write-html-table`, `write-feed`, `write-map`. Each gets a slot that answers `None`, as the four `write-*` operations have now.
- Slots for the other new operators (`opendal_list`, `opendal_put`, `bun`, `uvr`, `standardise_contact`, `parse_international_address`, `reconcile`, `archive_create`, `stata_write`, `google_sheets_write`). Each gets its key-registry entry, unbuilt, as the registry tests require.
- A secret picker on the Google Sheets form. A private sheet takes its credential from the step's own secret, set after Save as any step's is.
- Audio and video files, which arc does not read.

## Parts

### 1. The arc pin

The pin moves to the arc commit that merged the readers. That commit is before arc's change that makes a Protocol's step list private, which Brightfield does not build against yet.

The move brings 13 new SQL operations (62 to 75) and 13 new operators (17 to 30), and two operator titles change (`archive_extract` is now "Unpack an archive", `opendal_fetch` "Fetch from a store or file server"). The move therefore also:

- widens `OPERATIONS` to 75 slots in arc's order, the new ones unbuilt until their task builds them;
- adds an unbuilt key-registry entry for each new operator, with arc's title and stage, and corrects the two changed titles;
- adds `beyond_edition::OPERATORS` rows for the new operators, by what each needs to run (in-process ones allowed, ones that start an outside runtime refused);
- settles `Cargo.lock`, `deny.toml` (arc's `evtx` pin brings the unmaintained `encoding` crate, RUSTSEC-2021-0153, which arc accepted for the reason its manifest states) and the licence notices for the crates `file-readers` brings in.

### 2. Previewing a local file read

`read-columnar` previews a local file on a bounded fresh connection: the model is validated as one read of one whitelisted table function over the resolved path, its declared extensions are loaded first, and external access is shut after. That path is generalised from "columnar" to "a local file reader" so the same validation admits:

| Operation | Table function | Extension |
|---|---|---|
| `read-yaml` | `read_yaml` | `yaml` |
| `read-ods` | `read_sheet` | `rusty_sheet` |
| `read-xml` | `read_xml` | `webbed` |
| `read-log` | `read_text` | none |

Each keeps the 256 MiB ceiling and the local-path rule (no `://`, no leading `~`), and each says its own name in a refusal. The same mapping applies to a draft (`operation_ui/reads.rs`) and to a kept or saved step (`generated.rs`), so a saved step previews as its draft did.

`read-html-table`'s model is several statements with the read outside the `CREATE`, and `read-google-sheet` reads a URL. Neither is previewed: the grid is empty and the status band says Run reads it, in the words the columnar reader uses for a URL. A saved `read-google-sheet` step opens again: reading a generated step back accepts its model's leading sign-in check.

### 3. Six forms

Each is `Stage::Connect`, needs only an editable Protocol (`NEEDS_PROTOCOL`), starts from its key, the Connect ribbon tab, the Protocol menu or the palette, adds no column-header menu row, keeps on Enter, and names its step `table_<word>`.

| Operation | Key | Opens as | Asks |
|---|---|---|---|
| `read-yaml` | `ctrl-y` | empty `path` | path; `records` (the key holding the list, optional); typed columns (name and type rows) |
| `read-log` | `ctrl-e` | empty `path`, `format = access` | path; format as two words (access log, syslog); a file-name column toggle |
| `read-ods` | `ctrl-u` | empty `path` | path; sheet; range; first row is headers; typed columns |
| `read-google-sheet` | `ctrl-h` | empty `sheet` | the sheet's address; tab id; first row is headers; read everything as text |
| `read-xml` | `ctrl-i` | empty `path` | path; record element; columns; everything as text; a file-name column toggle |
| `read-html-table` | `ctrl-f` | empty `path` | path; which table (from 1); first row is headers |

A form with an empty path cannot be kept, and Enter says arc's own need (`read-yaml needs path`). A value a mode forbids is cleared when the mode changes, as the other forms do. The typed-columns editor is the bounded name-and-type row list `read-delimited` already draws, shared.

### 4. Four operator slots

Each is a declarative `OperatorUi` with `OperatorStart::Protocol`, under Connect, with no key, drawn by the shared schema form and checked in process by `check_operator_with`.

| Operator | Defaults | Step name |
|---|---|---|
| `archive_extract` | `dest: raw/` | `unpack_<archive stem>`, else `unpack_archive` |
| `statistics_read` | `output: statistics` | `read_<file stem>`, else `read_statistics` |
| `pdf_read` | `output: pdf_pages` | `read_<file stem>`, else `read_pdf` |
| `evtx_read` | `output: events` | `read_<file stem>`, else `read_event_log` |

`output` follows the file's stem, slugged, while it still equals the value last derived from the path (the default at first), through a hook on the slot that the shared form runs after each change; a name the analyst typed is left alone. So two PDF steps in one Protocol do not both write `pdf_pages`. On the graph the three readers carry the DuckDB badge, since each loads a table into the Protocol's database, and not the shell's. The three readers run inside arc, so the managed edition runs them; `archive_extract` already does.

### 5. Editions

The managed edition cannot load `yaml`, `rusty_sheet` or `webbed`, so a `read-yaml`, `read-ods`, `read-xml` or `read-html-table` step is kept and saved there with the existing sentence that the full edition runs it. `read-log` (no extension) and `read-google-sheet` (`httpfs`, compiled in) run there. Nothing new is written for this: `beyond_edition` already decides it from a step's declared extensions.

## Tests

- **Registry tests** (`operation_registry`, `operation_availability`, the keys crate's own, `keys_answered`, `palette_words`) hold after the pin move and after each slot is built.
- **Each operation form** has `tests/operation_<name>.rs`: started from its key and from the palette, filled, kept, saved, the manifest read back, reopened, and run with the result table read from the Protocol's database. Fixtures are small files written for the tests.
- **Each operator slot** has a test in `tests/operator_reader_slots.rs`: started from the palette, filled, kept, saved and run, with the output table (or the extracted files) read back.
- **Engine tests** hold the generalised validator: each admitted function passes over its own path and fails over another path, a second table function, or an unlisted function.

Tests that install `yaml`, `rusty_sheet` or `webbed` need the network the first time, as the `parse-xml` and `tokenise-text` tests already do; they run in the nightly's shell suite, not the pull request gate.

## Calls made on the owner's behalf

Each is reversible.

1. **Forms and operator slots, not places in the Add sources sheet.** The sheet adds a file with a FineType profile and a data package through the engine's own connection, which cannot load a community extension or run an operator. A form records the step arc writes, which is what makes it re-runnable and shareable. Adding these kinds to the sheet later would sit on top of these steps.
2. **Operations get forms; operators get the shared schema form.** That is the split arc made, and the ruling that one form draws every operator.
3. **Keys** `ctrl-y` (YAML), `ctrl-e` (logs), `ctrl-u` (ODS), `ctrl-h` (Google Sheets), `ctrl-i` (XML) and `ctrl-f` (HTML tables): the six Control letters left that clash with no clipboard chord and no Command binding off the Mac. No operator takes a key.
4. **Four of the six reads preview; HTML tables and Google Sheets are left to Run.** The first would need a second validated model shape; the second is a network read at each keystroke.
5. **A private Google Sheet's credential is not asked in the form.**
6. **The Google Sheets test does not run the step**, since a run reads `docs.google.com`. It keeps, saves and reads the recorded step back. Every other form and slot is run.
7. **The other new operations and operators stay unbuilt** in this change.
8. **Reader fixtures are copied from arc's own test fixtures** where one exists (the statistics files, the PDF, the event log, the archives), with their provenance recorded beside them.
