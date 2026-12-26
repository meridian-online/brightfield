# Opening a saved Protocol

What the window does between being asked for a saved Protocol and drawing it, which thread does each part, and why.

## What an open reads

A saved Protocol whose one step reads a local data file opens as that file. The open does three things in DuckDB, and together they are the wait:

1. **Types the columns.** One aggregate over the file, then a check of each column a type was answered for.
2. **Draws the generated dashboard**, which gives the window its rails, its Protocol source and each tile's facts.
3. **Draws the saved chart** over it, when `dashboards/` (or the older `panels/`) holds one: every mark's query, run in turn.

## A small file is read once per session

A `file:` source is a DuckDB view over `read_csv` or `read_parquet`, and each statement over a view reads and parses the file again. For a CSV the read starts with DuckDB sniffing the file's dialect and types, so a statement that returns one row still costs a pass over the file.

Each of the three steps above has a session of its own, and each copies a file of 64 MiB or less into a table before it issues anything else over it (`MATERIALISE_UNDER_BYTES` and `MATERIALISE_BUDGET_BYTES` in `crates/brightfield-shell/src/data_file.rs`, whose module header says how the two limits were chosen). A copy DuckDB refuses leaves the view in place, and the open goes on off the file, slower and correct.

The saved chart's session and the typing session did not copy until this was measured. The saved chart is the one that mattered most: its marks are queried at open, and once it is on screen each frame's row count is too, so a chart over a view kept reading the file for as long as it was drawn.

Measured on an Apple M5 Max, release build, on a 2,676,577-byte CSV of 14,132 rows and 22 columns whose saved chart has 33 marks: the open took between 3.3 and 6.1 seconds before and between 0.7 and 1.2 seconds after, over runs of each taken in turn with other builds running on the machine (load average 25). On the M1 Pro the wait was first seen on, samples of the window's thread showed it busy for about 30 seconds across two opens of that Protocol.

The count that decides whether a chart is drawn from a sample, a statement per row-level mark, waits for the copy too. A session that copies its file is loaded with its sample undecided (`LiveDashboard::load_parsed_unsampled`), and the sample is decided once the copies are made (`UnsampledDashboard::sampled`), so each count reads the copy rather than the file. A table's session, which copies a step's snapshot the same way, does the same.

## A file inside a Protocol's folder

A file handed over by itself, by a double-click in the Finder, a drop or the picker, whose folder holds an `arcform.yaml` opens that Protocol rather than a new one made of the file (`open_queue::route`). An earlier Brightfield saved a Protocol's manifest beside the data it read, so that folder, and every file in it, is that Protocol's.

The window then shows a different dataset from the one asked for, so once the open lands (on the worker's frame, or at once when it ran on the window's thread) a banner titled `The file's Protocol was opened` names the file and the Protocol, and says to move the file out of that folder to open it by itself. It is raised after the open and not before, and only when the window then holds that Protocol, so it does not say a Protocol opened while it is still opening, after the open was dropped for another document, or beside the banner saying the open failed. A Protocol's folder or manifest handed over is the Protocol itself, and opens with no banner.

## A step file the system refuses

Opening a Protocol of the analyst's own files again runs it as a preview first, and arc stops that run at a step whose `sql:` file it cannot read. When the file the run names as refused is one of the Protocol's own step files, the open goes on over the tables the last run made (`own_files::run_preview_for_open`), rather than leaving the window on the front door. The refused-access banner names the file in one sentence, relative to the Protocol's folder: "Brightfield cannot read models/02_silver_titanic.sql: macOS blocked access. Check the file's permissions, then open the Protocol again." The step's spine row says `unreadable` in place of the word its last run recorded, since that run read a file this one cannot. The banner stands until the next run lands. This holds for a Protocol of one table and for one of several, which opens into the model pane, with one exception: the model pane's open writes its silver steps afresh before it runs, so a refused silver step file in a Protocol of several tables fails the open at that write.

A refusal of anything else, such as a source file, still fails the open, under the heading `Could not open that Protocol` and with the refusal said in one sentence rather than arc's output. Brightfield's own Protocols open under that heading when they fail; `Could not open that data file` is for data files.

Why: the folder was readable, since its manifest was, so a refused file in it is a permissions change on that one file. Keeping the explorer out of the whole Protocol for it, under a heading that named a data file and a body of engine output, said less than the window already knew.

## A possible copy beside the Protocol file

When a run's record lists files under `run.protocol.possible_copies` (other `.yaml` files beside `arcform.yaml` whose names start with `arcform`, such as a conflicted copy a synced drive set aside), the window raises a standing warning banner (`POSSIBLE_COPIES_BANNER`) naming every file the record lists (`MeridianApp::say_possible_copies`). The banner is synced on open, on every landed run (including the model pane and panel tiles), and on document swaps, and stays up across saves that add steps before a re-run. Dismissing it stays dismissed across in-place reloads and Model/Grid switches over the same run, and a newer run either raises it again if a copy still sits beside `arcform.yaml` or takes it down once none remain.

## Two Brightfield processes over one folder

A run writes the Protocol's DuckDB database, which DuckDB lets one process write at a time. The window's own checks stop it starting a second run of a folder, but say nothing to another Brightfield process. So a run holds an OS lock on `build/.arcform/brightfield-run.lock` in the Protocol's folder until it finishes (`crates/brightfield-shell/src/run_lock.rs`), and a run asked for meanwhile, from any Brightfield process, waits its turn on its worker. The window reads as running while it waits. A preview takes the lock before it reads which steps have run. One that leaves out a step's file keeps it until arc's record of that step is marked out of date.

A shipped start that has not run needs more than turns:

- **Its database is removed only under the lock.** An open removes a database with no successful run recorded, since a stopped run may have left it. A run under way has no record yet either, so without the lock the second process deleted the database the first was writing (`starts::first_run`, `starts::settle_run`).
- **Its database is opened only after a finished run.** The other process can begin its run straight after the second one looks, so the second never reads the database on the strength of that look (`MeridianApp::land_panels`).
- **The second process uses the first one's run.** It waits, then opens on that run's tables rather than running the Protocol again, because the first window is reading them by then (`Run::begin_first`). If the first run failed, the second process clears its database and runs the Protocol itself.

The system releases the lock when its process ends, so a crash leaves no folder that cannot run. The file itself stays, and means nothing without the lock. A folder that cannot be written, or a file system without locks, runs unlocked. `arc run` in a terminal does not take the lock.

In a Protocol of the analyst's own files, two writes of the database do not take the lock, so either can fail beside another process's run:

- **Reload data** runs the load steps in a temporary folder and then changes arc's record (`own_files::reload_one_source`).
- **Dropping the tables a model leaves out** opens the database before the run that follows it (`own_files::drop_unmade_silver`). An open of a Protocol of several tables does this first, whether or not there is a table to drop, so that open can fail while another process runs the Protocol.

Why: some callers make them on the window's thread, where waiting for another process's run would stop the window for as long as that run lasts. A caller that already waits on that thread for its run or preview to finish, as the Model view does, waits there for the lock too, so its window does not respond until the other run ends. A shipped start does neither write.

## A step that writes a file

Opening a Protocol of the analyst's own files runs it as a preview, and so does adding a file or a join to it, and moving the canvas to a table no run has made. None of those writes a file for the analyst: a step whose SQL is `COPY ... TO` or `EXPORT DATABASE`, or whose operator writes or publishes a file, is left to their own Run (`crates/brightfield-shell/src/preview_writes.rs`).

- **A step that only writes a file is left out**, and shows as not run. A step that also makes a table runs without its writing statements, so the table is there to look at. A hook is treated as a step is.
- **A step that makes a table and writes a file waits for Run unless its SQL rebuilds its tables from scratch**: each statement that makes something is a `CREATE OR REPLACE`, over a name the SQL has not mentioned before (`sql_assets::rebuilds`). arc knows a step by its SQL, so one a preview ran without its writing runs again at the next Run, where a plain `CREATE TABLE` fails on the table already there and an `INSERT INTO` adds its rows twice. arc repeats what follows from the step too, so a following step that does not rebuild its tables waits as well, and once it has run, the step before it stands with it. The rule is blunt on purpose. Taking an unsafe step for a safe one would double rows with no error, and the reverse only shows the step as not run until the analyst clicks Run. It does not apply to a hook, which runs at every run, nor to a scratch copy, whose database starts empty.
- **A step that reads a file not yet written is left out too**, with each step that reads or changes what it makes, since the run would stop at it. Once the file is there, a preview runs over it a step that reads it and has not run before, if the step only makes tables of its own.
- **A step that changes a table in place, such as by adding rows, waits for Run** when it reads such a file, or follows from a step that does. arc judges the reader by the file in a preview and not in a Run, so the next Run repeats it and what follows, and would add the rows again. This holds even for a step that first makes the table afresh, which a repeat would not harm: telling the two apart is not worth the rows a mistake would add.
- **A step that reads such a file and has run before is left to Run**, whether the file is still there or not, with each step that has run and reads, makes or changes the same tables, and what they made stands together as the last Run left it. arc judges a step by a file it reads only when no step makes that file, so with the export left out, a match or a model over it would run again at every open. Any one of those steps run without the others could add its rows to a table twice. So a change to a source, or to the SQL of one of those steps, does not show in their tables until the next Run.
- **The preview runs in a stand-in folder.** arc runs the whole manifest of the folder it works in, so Brightfield makes a temporary folder of links to everything in the Protocol's, with a manifest less the writing that names the Protocol's database by its path. The tables land in the Protocol's database and the run's record under its `build/`; `arcform.yaml` is not touched. What the run makes at the top of the stand-in is copied into the Protocol's folder. The manifest's `outputs:` and `report:` are left out too, since arc refuses each when it is a link. A Protocol that writes no file is previewed in its own folder.
- **The next Run writes the file afresh when its tables changed.** arc judges an export by its own SQL and file, not by the tables a preview has remade. So after a preview, arc's record is marked out of date (`own_files::forget_steps`) for a step left out that uses a table the preview remade, and for one arc knows no table of, such as an `EXPORT DATABASE` (`Without::to_run_again`). Another keeps its record, since marking it would repeat it for a change elsewhere in the Protocol. A preview arc refuses before its first step marks nothing, since what it ran is then read from arc's own record of each step.
- **The record is still the Protocol's.** The window takes on a record of the same steps only, so the names of the steps left out are kept in `.previews` beside the run's id (`run::records_these_steps`).
- **When the writing cannot be left out, the preview does not run**: a remaining step reads a path with `../` in it, which would lead out of the stand-in to another place, the manifest declares `inputs:`, which arc refuses as links, a remaining step is `ydf` or `run_protocol`, which arc refuses to run over links, a SQL file that may write does not read as SQL, or the links cannot be made. An open goes on over the tables the last run made; a load or a join says to click Run.
- **A scratch copy writes the files that stay in it.** A node preview that samples a source, or that leaves out a step arc generated, runs in a copy of the folder (`docs/charts-and-dashboards.md`). A file written inside the copy is not the analyst's, and a table may read it, so only a write that would land outside the copy, or into a lake, is left out.

Why not leave the statement in and undo it: arc would record the step as done, and the analyst's Run would then skip it as current and write nothing. Why not hold back the whole preview, as for a step that reads a secret: every Protocol with an export would open over old tables and refuse a new file or join.

The operators left out are `parquet_export`, `datapackage_describe`, `ducklake_write`, `ducklake_publish`, `lake_descriptor`, `opendal_put`, `archive_create`, `stata_write` and `google_sheets_write`: the ones arc stages as `publish`, less `finetype_validate` and `frictionless_validate`, which only check a file and still run once it is there. The operator decides, not the step's own `stage:`. A step that sends files to a remote store (`opendal_put`), replaces a Google Sheets sheet (`google_sheets_write`) or writes a lake is left out of a scratch copy's run as well, since what it writes is not in the copy. A `parquet_export` in the middle of a Protocol is left out too, though a later step may read its file, since a `COPY ... TO` there is; that later step waits for the first Run. Whether a preview needs secrets is asked of the manifest that is left (`secret_check::preview_needs_secrets`), so a secret declared only on a left-out step or server connection does not block previewing unrelated local steps. A unit test holds the list to arc's catalogue, so an operator arc adds to the stage has to be placed.

What a preview still runs: an operator that fetches, unpacks or models, whose file is a step on the way to a table; and a `command:` step, since what it writes cannot be read from the manifest. A `run_protocol` step also runs, in a Protocol that writes no file itself, and its own Protocol may hold an export.

## A step that reaches a database server or writes to a database

Previews never contact a database server and never write to any attached database, local SQLite and DuckDB files included (`crates/brightfield-shell/src/preview_connections.rs`).

- **A preview's manifest holds no server connection.** `arc` attaches every declared connection in each process, so leaving a step out would still sign in. `preview_connections::without_servers` removes every non-local connection from a preview or sample manifest (and resets a server top-level `engine:` to `duckdb`) and marks every kept local SQLite or DuckDB file connection `read_only: true`. Even SQL that `arc` cannot read statically (such as dynamic `query(...)`) fails to find the connection name rather than connecting, and any stray write against a local file database is refused by DuckDB.
- **Steps and hooks that reach a server or write to a database are left out.** `preview_connections::server_reached` checks each step and hook by its `connection:`, a server top-level `engine:`, an operator's `with.connection`, `arc`'s reading (`reads`, `creates`, `changes`), and its name in SQL. `preview_connections::written_to` checks `database_write` operators and any SQL step creating or modifying tables in a connection, local files included.
- **Downstream steps preview over already-landed rows.** If a left-out server step's tables already exist in the Protocol's database from an earlier Run, downstream steps stay in the preview and run against those landed rows; otherwise they wait for Run. Clicking an unrun table that needs an unlanded server step shows `Reads <connection>. Click Run.` (`PreviewPane::ReadsServer`) without starting a preview.
- **Secrets are checked against what is left.** Both `secret_check::preview_needs_secrets` and `secret_check::sample_needs_secrets` ask about the stripped preview manifest, so adding a local file beside a password-protected server connection previews the new file without touching Keychain or contacting the server. Local SQLite and DuckDB file connections preview as before.

## The read runs on a worker

An open asked for in a frame, from a door row, the open queue (the picker, a drop, a file the system hands over) or the launch's restore, does its DuckDB work on a worker thread (`MeridianApp::begin_opening`). macOS shows the wait cursor over a window that has not drawn for about two seconds, and an open's length grows with the table and the chart's mark count, so no fixed amount of tuning keeps it under that on every file.

What is decided before the read stays on the window's thread, because it raises panels and banners and changes the window: folder grants, trust, following a move made in the Finder.

A Protocol of the analyst's own files (one made by opening data into the Protocols folder) opens on the worker too. Its open runs the Protocol through arc, which reads each source file again, so it is the longest open of all on a larger file. Of one source, the worker also writes the table's grid copy, opens it and draws the saved chart over it, and the window takes the document as it takes a saved Protocol's. Of several tables, the worker runs the Protocol for the model its folder holds, and the window opens the model pane over it.

Opening new data, a file, a folder, a workbook or a database (or several handed over at once), makes its Protocol in the Protocols folder on the worker as well: the Protocol is written and run, its tables profiled, and one table's dashboard drawn or several tables' model found. On the managed Mac App Store edition before a Protocols folder has been granted, new data stages inside the app's sandbox container (`staged-protocols/` under the config directory) so cold launch and opening data stay modal-free, and moves into the explorer's chosen Protocols folder on first Save. A folder with two or more top-level data files (not counting `.json` files) opens the Add sources sheet first on the folder's own files, before making the Protocol, with every non-`.json` data file ticked and `.json` files listed unticked; only the ticked files load once confirmed, and both editions behave alike because the sheet lists the folder itself rather than its parent. A folder with one such data file skips the sheet. Once confirmed (or for single-file opens), the window takes the table, or opens the model pane, when the worker lands.

Adding sources to the open Protocol runs on the worker too (`MeridianApp::add_sources`, `OpenRead::Added`): the files are written into the Protocol, it is run, and the one table's dashboard or the several tables' model is read. It differs from an open in these ways, since it changes the Protocol the window holds:

- **A sheet stands over the window until it lands,** titled `Adding <file>`, in place of the `Opening` banner. It has no answer and `Esc` does not close it. When another open takes the add's place, the sheet stays for as long as the window holds the Protocol being added to. The add rewrites the manifest and the model file, so an edit made meanwhile could be lost to it.
- **It lands without asking.** The window's record of the Protocol and its canvas follow what is on disk (`MeridianApp::land_added`). Over a close question it waits for the answer, so the window is not left editing the Protocol as it was before the add. Work left unsaved is kept in Versions first, as a move inside the window keeps it.
- **Leaving the Protocol does not lose it.** The worker finishes the add, and when it lands the recent Protocols follow a folder the add renamed, and a failure is said, with the window left on what it holds (`MeridianApp::land_adds_left`).
- **It is not opened again until the add ends.** Opening a Protocol that was left during an add says sources are still being added and to open it again once they are in. Its files are half written until then, and one refusal here stands in for one on each run, reload and edit that could meet the add.
- **Save waits.** `⌘S` says sources are still being added, since the worker is rewriting the files a Save writes. The banner for a folder moved or deleted waits as well, as a first source renames the folder before the add lands.
- **It never runs beside a step's preview.** A preview of a step no run has reached runs it in the Protocol's own database, so an add asked for meanwhile says to add the source once it finishes, and no preview starts in that Protocol while an add runs.
- **An add that fails changes nothing.** Its banner says why, and the Protocol and its canvas stay as they were.

Measured on an Apple M5 Max, release build, with two other builds running, over a 300,000-row table of 7 columns (a 16 MB CSV, the same table in a DuckDB file and beside a second small table in a folder, and its first 100,000 rows in a workbook), the window was held on its thread for:

| Open | First open, making the Protocol | Opened again |
|---|---|---|
| CSV | 3.4 s | 1.0 s |
| Folder of two tables | 3.7 s | 1.1 s |
| DuckDB database | 3.3 s | 1.1 s |
| Workbook | 1.6 s | 0.7 s |

While the worker reads:

- **The window draws what it held**, under a banner titled `Opening <name>`. The banner shares its id with `Could not open that Protocol`, so a refusal replaces it and a success dismisses it.
- **The open queue waits.** A request behind the open is taken on the frame the open lands, over the document it brought.
- **Another document arriving first drops the open.** Any route that replaces the window's documents (`documents_changed`) drops the channel, and the worker's document is discarded when it finishes. So does an open that runs on the window's thread, such as one over unsaved work the analyst agreed to, before it reads: when it fails, its banner stands and the earlier open does not land over it. A second click on the row that is opening is ignored, and a click on another row replaces the open: the last one asked for wins. A change inside the document the window already holds is not a newer document and keeps the open (`documents_changed_within`): a panel opened from the Protocol's tiles, the way back to them, and a start's run that lands or fails while the open runs. The open lands over it, as it would have had it opened in the frame that asked.
- **Unsaved work made meanwhile is asked about.** A worker's open begins over no unsaved work: an open the analyst agreed to over a draft, by the close question, runs on the window's thread and replaces the draft in that frame, so no edit falls between the answer and the document. An open that lands over unsaved work made since asks the close question, and the document the worker read waits on the answer (`Leaving::Landed`). Agreeing lands it in that frame as it would have landed with no work made: nothing is read again, an internal open (the launch's restore, a held request) stays internal and records no `file_opened`, and a Protocol just made lands as a first open. Keep editing, another way out asked for, or another document arriving drops it. One case is still taken again as a request: an open landing while the close question is already up for something else is held behind it by its folder, and read again once taken.
- **A close waits for a worker that writes.** Making a Protocol and running an own-files one through arc write into the Protocols folder, so a close or quit while either runs waits for it, under the banner a run's wait shows, as it waits for a run (`MeridianApp::work_outstanding`). That holds for a worker whose open was dropped too. A second close or quit closes at once. A saved Protocol's read writes nothing, and a close does not wait for it. A rename, a move, a source added and the move into a new Protocols folder wait for such a worker as they wait for a run, and say that a Protocol is still being opened or made (`MeridianApp::open_writing`).
- **A second open of an own-files Protocol waits for the first.** An own-files open dropped for another document runs on to the end on its worker. Each own-files open holds a lock of its folder's for the whole of its run, profile and grid copy (`own_files::reopen_lock`), so the same Protocol asked for again before then waits for that run and opens, rather than finding arc's database held and saying it could not open. An open of it on the window's thread does not wait on a worker: it says the Protocol is still opening from an earlier ask, and to open it again once that finishes.

A rename or move of the open Protocol, from the title band or a move of the Protocols folder's Protocols, reopens it at its new folder on the worker too (`MeridianApp::reopen_moved`). The document the window holds names the folder's old path, which is gone once the move is made, so the window empties to the door under the `Opening` banner before the worker starts, rather than drawing a Protocol whose folder-gone guard would say it was deleted. Any unsaved work was already agreed to by the close question the move asks first, and the reopen replaced it on the window's thread as well. An own-files Protocol's reopen runs it through arc, which on a larger file held the window, and is the reason for the worker here.

`MeridianApp::poll_opening` takes the document at the head of the next frame, before the queue and before layout, and the rest of the open (adopting the document, remembering it in the layout, the `Opened` toast, telemetry) runs there on the window's thread.

The worker drops its end of the channel before it wakes the window, so a worker that panics is reported, under `Could not open that Protocol`, on the frame its wake-up draws rather than at the next input.

## Why tests open on the window's thread

`MeridianApp::open_protocol_path` opens before it returns, and a window opens on a worker only when `opening_protocols_on_a_worker` is set, which `main` does. A suite that asks for an open in one frame then reads the document in the next without waiting on a thread. The tests of the worker path turn it on and draw frames until the open lands (`crates/brightfield-shell/tests/chart_save_reopens_chart.rs`).

A test that needs something to happen between a worker's read and its landing holds the landing with `MeridianApp::hold_worker_opens`: the open reads, `worker_open_read` says so, the test makes its draft, opens a tile or asks for another open, and lets the landing go. The unsaved-work question, Keep editing, a failed open on the window's thread, a tile opened while the open reads and a folder made over a draft are tested this way (`tests/open_makes_a_protocol.rs`, `tests/open_gestures.rs`, `tests/sources_browser_view.rs`).

The launch's restore reports a folder the system refused rather than asking for it, and the ask is decided as the document is adopted, which for a worker's open is a later frame than the restore's own call, so `land_opened` puts the restore's rule back around the landing. `a_launch_restore_landing_from_a_worker_reports_a_refused_folder_without_asking` (`tests/refused_access.rs`, run in the managed edition, whose ask it is) holds it: a trusted, granted Protocol whose `models` links to an unreadable folder no grant reaches is restored with its landing held a frame, asks for nothing, and asks for that folder once the analyst opens it.

## Not covered

- New data whose open is dropped for another document while its worker runs still leaves the Protocol the worker made in the Protocols folder, unopened.
