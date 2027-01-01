# Hand-written Protocols

A hand-written Protocol is a Protocol folder Brightfield did not make: one a person, a colleague or an agent wrote or edited by hand. It opens whenever arc loads it. Its steps, spine and graph are drawn from arc's own reading of it, each step that falls outside the open standard carries a mark saying what is missing and how to fix it, and once trusted it takes new steps from the window through arc. Read this before changing which Protocols open, the route that reads one through arc, the marks or their words, what the window refuses, or how a table of such a Protocol is held and edited.

Brightfield's own Protocols are a data file's load followed by steps arc generated from operations or single-query SQL steps (`crates/brightfield-shell/src/generated.rs`). They keep their own route through the data file, their previews and their pixel baselines, and get no marks. `docs/opening-a-protocol.md` covers that route's open.

## The two rules the design rests on

- **A Protocol stays a standard spec.** Writing or editing one by hand must not bend it so far that a step's operator is unclear or the graph cannot be drawn. So the window does not open anything arc accepts with no account of it: it states what a step must satisfy, and marks a step that does not.
- **The spec works the same whatever client reads or writes it.** An agent and the app must get the same reading of a Protocol, and an edit from either must leave the other able to work on it. So Brightfield keeps no rules of its own for what a step of someone else's Protocol reads and makes. It asks arc.

## Opening through arc's reading

arc publishes one call, `arc::spec::read_protocol`, which reads a Protocol folder without running anything. For each step in run order it returns the step's kind, its operator name and version, each SQL statement with what it reads, creates and changes (or arc's reason for not reading it), and what the step declares under `depends_on:` and `produces:`. It also returns each asset with the step that creates it and the steps that change it. The same reading is `arc protocol read --json` on the command line and the `protocol_read` tool over MCP, so an agent sees what the window sees.

`protocol::load_protocol_through_arc` turns that reading into the Protocol's steps, spine and graph (`brightfield_protocol::build_graph_from_reading`), and adopts the newest run record in the folder when one matches (including `b6/1` records carrying blocks and waits, where `condition_no` and `upstream_skipped` read as not run rather than up to date), so a Protocol that has run shows each step's state from that run. Three routes use it, which between them are every route that lays out a Protocol Brightfield did not generate:

- the open of a manifest that is neither a one-step data file nor Brightfield's generated shape;
- the restricted open, before the Protocol is trusted;
- the steps a Protocol with agent-written panels lays out beside its panels. The panels still open first.

What the reading gives the window:

- **Each SQL statement is its own node**, joined to others by the data it reads, creates and changes. `COPY … TO` and a declared `produces:` file are file nodes. A statement arc could not read is drawn as its own chip carrying arc's words, and the statements arc did read are still drawn.
- **A change is an edge into the asset, not a second node.** `INSERT`, `MERGE`, `UPDATE` and `DELETE` wire their inputs into the asset they change. Every production route that builds a Protocol graph (folder opens, Brightfield's own Protocols, shipped starts, and the offline manifest route) now reads through arc's reading, so all four behave the same everywhere.
- **A web-sourced file shows its remote origin ahead of the local file**, even when a cached copy sits on disk. arc reports remote origins on `StepReading::sources` and `arc::spec::operator_roles`, so fetch operators (`http_fetch`, `opendal_fetch`, `opendal_list`, `html_link_discover`, `dlt`, and remote `lake_descriptor` catalogues) draw a `Source` node wired into the downloaded file on both the folder-reading route and the offline graph route. arc's catalogue lists every operator in every build, so an operator whose transport feature is left out of a build still opens and draws like any other, and arc refuses it when a run starts. Brightfield builds with the features `http_fetch` and `opendal_fetch` need.
- **The spine groups steps into topological stage bands**, each open band listing its asset rows first and its nodeless steps (such as an upsert, check, or earlier creator of a shared asset) after them, while folded stages and closed plumbing drawers hide their steps until opened (`docs/protocol-grouping-and-filtering.md`).

Three things hold on this route:

- **Opening starts no run, writes no file in the Protocol's folder and creates no Protocol database.** A step the last run produced shows that run's state, and a step never run reads *not run*. Brightfield does not fetch from the web or run a step to fill a grid, because a Protocol drawn as if it ran when it did not would mislead, and opening a stranger's Protocol must not run a stranger's code.
- **The DuckDB that reads is the one that runs.** arc reads DuckDB SQL with DuckDB's own parser, by asking the DuckDB command line to parse the text, which runs none of it. `run::reading_duckdb` names the same DuckDB the run child gets (the bundled helper in an app). When none is reachable the reading is arc's own fallback parser, so the window still matches arc. Brightfield has no fallback reader of its own here.
- **Trust and the edition's limits are unchanged.** A Protocol Brightfield did not make opens restricted until the reader trusts it, and the trust record lives in Brightfield's config folder, never in the Protocol's. In the managed edition a step that starts an outside program or installs an extension cannot run however the Protocol is trusted. Such a Protocol still opens and reads.

### Why arc's reading and not Brightfield's own

Two other ways were weighed. Widening Brightfield's own SQL reader needed no work in arc, but the graph could then disagree with what arc runs, and an agent asking arc would get a different reading from the app's. Running the `arc` program on each open gives the same reading, but the App Store build links arc as a library and ships no `arc` program. A published library call is the only one of the three that gives an agent and the app one reading through code both already share.

## The standard and the marks

A Protocol opens when arc loads its manifest. Within it each step is held to the standard below. A step that meets it is drawn plainly, and a step that does not is drawn with a mark. Nothing in this table refuses a Protocol.

| Step | Meets the standard when | Otherwise the mark says |
|---|---|---|
| `sql:` | arc reads each statement: what it reads and what it creates or changes. | `Statement {n} (line {l}) was not read: {arc's reason}` |
| `op:` | It names an operator and version the pinned arc holds, and arc knows what it reads and makes. | `arc does not know what {name}@{version} reads or makes` |
| `command:` | It declares what it reads (`depends_on:`) and what it makes (`produces:`). | `Does work but declares no data` |
| a step with no declaration that sits between steps that read and make data | | The same words, then a warning that it may change what a later step reads, and what to write under `depends_on` and `produces` |
| a step that reads nothing | It says so with an explicit empty list, `depends_on: []`. It is drawn with no incoming edges and no mark. | |
| an asset two steps create | | That the asset is created by more than one step, naming them, and to keep one creator and have the others insert into it. Both creators are marked. |
| a step that changes an asset | An earlier step creates the asset, or the step lists it under `depends_on:`, which says it comes from outside the Protocol. | That the step changes an asset no earlier step creates, so it would fail or write into what a previous run left behind, and to list it under `depends_on` if it comes from outside. |

The marks are computed once, from arc's reading, in `crates/brightfield-protocol/src/marks.rs` (`step_marks`, with each mark's words in `StepMark::words`). The window computes none of its own.

Where a mark shows:

- **Spine.** A marked step's row draws a warning flag after its name, and hovering the row gives the marks' words. A row a pick has disabled still gives them.
- **Graph.** The node the mark is about carries the amber issue badge. A mark about one asset (two creators, a change to an uncreated asset) badges that asset's node. A mark about the whole step badges the nodes the step makes, never the sources it reads. An unread statement adds no second badge, since it is already its own chip carrying arc's words.
- **Inspector.** The Issue field gives the words.

Details of the rules:

- An asset named under `depends_on:` matches whatever its case, and with or without the `main.` schema, as arc's graph already lowercases names.
- A `depends_on:` key with no value is treated as declaring nothing, the same as leaving the key out. Only `[]` is an explicit empty list.
- A step that creates an asset and then changes it in the same model file creates it first, so it is not marked.
- A step that declares no data has no edges, so editing it marks no later step out of date: Brightfield cannot know what depends on it. It is placed by its position in the run order, as a different kind of thing from a data step.

### Creating an asset is not changing it

A step creates an asset when it brings it into being or replaces it whole: `CREATE TABLE`, `CREATE OR REPLACE`, `CREATE VIEW`, `COPY … TO` a file, and a declared `produces:` on an operator or `command:` step. A step changes an asset when it writes into one that already exists: `INSERT` (with `OR REPLACE` or `ON CONFLICT` too), `MERGE`, `UPDATE` and `DELETE`. arc tells the two apart from each statement's own verb.

The ruling was that creation and changing are different. An upsert is a deliberate act, and SQL already says it is one, so "create, then upsert" across two steps is the ordinary shape and carries no mark. This keeps one creator for each asset, so "where did this come from" has one answer. A later `CREATE OR REPLACE` of an asset an earlier step created is a second creator and is marked, because it throws away what the first step made, except when each creator sits in its own distinct conditional (`only_if:`) block, where each branch produces the table under its own condition.

A change to a table from outside the Protocol is declared under `depends_on:`. Without the declaration the window cannot tell a deliberate write into an outside table from a step that would fail or write into a previous run's leftovers, so the declaration is what clears the mark.

A declaration names an asset but no verb, so only a `sql:` statement can be read as changing one. An operator or `command:` step that writes into an existing table therefore shows as a second creator until arc has a way to declare a change.

## What the window refuses

Only what arc refuses to load: a manifest that will not parse, a step kind arc does not know, an operator or version the pinned arc does not hold, and a step that reads data only a later step makes. The window says what arc said, naming the step and the file, before and after trust. On the agent-panels route, the panels still open and a warning banner carries arc's words.

Brightfield adds one refusal of its own: a Protocol manifest must be named `arcform.yaml` to open through arc, since arc reads a folder by that name and a manifest under another name would have a sibling read in its place.

`BRIGHTFIELD_PROTOCOL_OFFLINE` stays for the screenshot tools and Brightfield's own shipped starts: when it is set, the open uses the offline loader as before. No text a person sees on the hand-written route names it.

## Editing after trust

Once trusted, a hand-written Protocol takes new steps as any other does, and only arc writes its manifest.

- **A step is added from a table's grid.** In a trusted Protocol the grid of a table the last run made opens with its rows, and that table becomes the one the window holds. An operation or typed SQL started from that grid is kept as an unsaved step after the author's own steps.
- **Composed `dashboards/` and `charts/` open directly.** When a trusted hand-written Protocol has run and holds files under `dashboards/` (preferred) or `charts/`, opening the Protocol composes and opens the first dashboard or chart whose table the last run made, copying that table and any other tables the dashboard reads into `RunTableCopy` outside the Protocol's folder so nothing is written into the folder. From the Protocol graph before any table is held, `View -> Chart` (⌥⌘C) or clicking a chart or dashboard row in the spine holds its table from the last run and opens the composed YAML file directly without opening Grid first. Holding a table via Grid never claims an unread authored dashboard file as the held chart, so `View -> Chart` afterwards always reads and composes the dashboard's YAML file instead of falling back to the auto-generated dashboard.
- **Save records through arc.** Save runs arc's record path (`arc operation record`, `arc sql record`, or `arc operator record`) and writes none of the manifest itself, so every byte before the new step is unchanged, and the step and its model are byte for byte what arc writes when asked directly. This works both when a table is held and on a trusted, writable manifest-opened Protocol that holds no table.
- **A held table is a source over a copy of the run's rows.** The rows are copied out of the Protocol's database into a folder of the window's own, outside the Protocol's folder, and removed when the window lets go of the table (`RunTableCopy` in `crates/brightfield-shell/src/window/node_move.rs`). Holding it as a source means the operations, previews, Save and Run work as they do for any table. Keeping the copy outside means opening a grid writes nothing into a folder someone else wrote.
- **A kept, unsaved step is added to arc's reading before Save** (`load_protocol_through_arc_with_typed`). A SQL or operation step is overlaid as a single `CREATE` of its table from the tables it reads; a kept `op:` operator step is overlaid as an `op` step with its declared typed reads, outputs, and remote sources (and no asset node when it writes nothing, such as `finetype_validate`). arc has not read a step no file holds. Once recorded, arc reads it as any other.
- **Closing without saving keeps pending steps out of `arcform.yaml`'s history.** On a manifest-opened Protocol with no draft or saved chart open, Close without saving records pending steps under a dedicated companion history key (`.brightfield-unsaved-steps.yaml` in the Protocol folder) rather than against `arcform.yaml`, writing nothing into the folder and leaving `arcform.yaml`'s own version history untouched.
- **Gate and write-nothing steps appear as step-only rows in their stage band (or inside a publish drawer).** On a Protocol opened through arc's reading, manifest steps that own no asset node (including gate and write-nothing steps such as `finetype_validate`, upserts/updates, and earlier creators of a shared asset) appear in their resolved stage band after the band's asset rows, or inside a publish-gates plumbing drawer when attached to a terminal dataset.
- **Only steps carrying arc's generated header are read back as steps the window made.** Every other step is its author's and is drawn from arc's reading alone, whatever its SQL reads.
- **A step whose file changed since the last run is marked out of date**, with a table held or without one, and so are the steps after it. What the run counted no longer describes them, so their loss counts are held back until the next run (`docs/inspector.md`).
- **A table whose copy does not open under the Protocol's own name for it is refused with a banner**, since arc records the step on that name.
- **Run works before a table is held.** Once trusted, a hand-written Protocol opened through arc's reading with no table held counts as a Protocol Run acts on, and its folder counts as the one the window holds (so Untrust and the folder-gone check see it). When pending steps are held on a trusted, writable manifest-opened Protocol, Run saves them through arc first; otherwise Run starts `arc run` on the folder as written without writing the manifest. When the run lands, Brightfield reloads the Protocol through arc's reading and lets the grid of any table the run made open.
- **After a run lands, the held table's rows are read again**, unless the chart document holds unsaved work. If the rows cannot be read again, or the run no longer makes the table, a banner says so while the grid keeps the previous run's rows.

Tables of such a Protocol open the Grid directly from their own row before one is held, restricted or not, with no `grid` sub-row, so there is a place to say why a grid has no rows. The grid then says one of:

- the Protocol is not trusted, so its tables are not opened, and to trust it from the restricted Protocol's banner and its Trust actions;
- this edition cannot run the Protocol, which trust does not lift, and Brightfield Studio runs it;
- no run of the Protocol has made the table yet;
- the table's rows could not be read from the last run, with the reason.

A restricted Protocol holds no table and nothing is recorded into it, and each operation says it needs the Protocol trusted. Opening one of its SQL steps in `StepPane` renders the step file in `Access::ReadOnly` mode and runs no DuckDB preview (`StepPreviewStatus::NeedsTrust`), preserving the trust gate; once the user trusts the Protocol from the banner, the open step is restored in editable mode with live preview enabled. A greyed Run says why it is restricted rather than asking for a Protocol to be opened: that it needs trusting, or, when a step is beyond this edition or this Brightfield, the step and the reason, as in "This Protocol is restricted: step fetch_gleif_sec_registrations runs uv, which this edition cannot run." (`Restricted::run_refused`).

The editing offered is what the window offers for its own Protocols and no more: SQL and grid operations start from a held table's grid, while kept `op:` operator steps, the ones that run a script or another Protocol among them, and a `command:` step from the Run a command form can also be added directly on a trusted, writable manifest-opened Protocol (`docs/operation-forms.md`). A new `command:` step is appended to the file's steps and the rest of the file is left as it was. No way of editing the line, the reads or the outputs of a saved `command:` step is built, whoever wrote it: Step settings edits its retry, time limit, conditions and description, and the rest is changed in the Protocol's file. The inspector's Step section shows the line (`docs/inspector.md`).

## What this leaves out

- **A read-only Protocol**, and forking a managed one.
- **How arc orders a run.** arc runs steps in the order the manifest lists them and checks that order against its asset graph. The window draws whatever arc's order is.
- **Limits on `command:` steps in arc**, such as a shell arc ships at a pinned version.

## Tests and fixtures

`crates/brightfield-shell/tests/data/hand-written/` holds one Protocol in each shape the standard names: SQL steps of several statements, operator steps that fetch and export, a `command:` step that declares its data, one that declares none between data steps, an explicit empty declaration, a table created then upserted, a change before any create, two creators, and a manifest arc refuses. `crates/brightfield-shell/tests/open_hand_written.rs` opens each, and covers the refusal's words, that opening runs and writes nothing, the open with no DuckDB reachable, adopting the newest run, the restricted and agent-panels routes, the marks, running a never-run Protocol from the window (with Untrust and the folder-gone check), and holding a table and recording a step. The marks' own tests are in `marks.rs`.

The gate tests these fixtures only. Which Protocols on open-analytics' `main` the pinned arc refuses is the nightly's `sibling-manifests` report, outside the gate's verdict.
