# Open a hand-written Protocol

## Intent

An analyst who installs Brightfield should be able to open a Protocol they wrote themselves, or one an agent or a colleague wrote, and see it, run it once they trust it, and add steps to it from the window. Today Brightfield opens only the Protocols it made: a folder whose first step is Brightfield's own load of a data file in that folder, followed by steps arc generated from operations or single-query SQL steps in the shape `arc sql record` writes (`crates/brightfield-shell/src/generated.rs`, module documentation). Any other folder of several steps is refused with a message meant for developers: "… is a Protocol manifest, not an emitted Protocol+Run contract. To render it offline without a run, set BRIGHTFIELD_PROTOCOL_OFFLINE=1" (`protocol.rs`, `run_less_manifest_refusal`). None of the Protocols in the open-analytics repository opens; they are built from `op:` and `sql:` steps and most begin with a fetch from the web.

The constraint, ruled in the design session: **a Protocol stays a standard spec.** Writing or editing one by hand must not bend it so far that a step's operator is unclear or the graph cannot be drawn. So this work states what a Protocol must satisfy to open, and what the window shows for a step that falls outside it, instead of opening anything arc would accept with no account of it.

The principle behind the approach, also ruled in the design session: **the spec works the same whatever client reads or writes it.** An agent and the app must get the same reading of a Protocol, and an edit from either keeps the other able to work on it.

## Goals

1. A Protocol folder that arc loads opens in the window, whoever wrote it, with its steps listed in run order and its graph drawn.
2. The graph is arc's reading of the Protocol: each SQL statement read with DuckDB's own parser (sqlparser-rs for other dialects), each statement its own node, joined to others by the data it reads, creates and changes; each `op:` step by its operator name and version and the data it declares; each `command:` step by its one line and the data it declares.
3. A step that falls outside the standard opens, marked in its row and in the graph with what is missing and how to fix it, rather than refusing the Protocol.
4. A Protocol arc refuses to load is refused in the window with arc's reason in plain words. The developer variable's message is never shown to a person.
5. Once trusted, a hand-written Protocol is edited as any other: a step recorded from the window goes in through arc, which keeps every byte it does not need to change.

## Non-goals

- **A read-only Protocol.** Some Brightfield experiences, such as an iOS one, may show a Protocol without editing it; that is more likely served by interactive panels made from a managed Protocol, and is not built here.
- **Forking a managed Protocol.** Not built here.
- **Changing how arc orders a run.** arc runs steps in the order the manifest lists them and checks that order against its asset graph. Whether it should order by the graph, or let independent steps run early is a question for arcform, taken separately. This spec draws whatever arc's order is.
- **Showing each step's table as the last run left it.** Showing a run's tables on reopening is separate work already planned. This spec shows each step's run state from the run record, as Brightfield does today, and a step's grid shows the last run's table where that work provides it.
- **Guardrails on `command:` steps in arc,** such as a shell arc ships at a pinned version. That is arcform work, taken separately.
- **Rewriting open-analytics' Protocols.** Retiring its shell and Python steps for operators is that repository's work.

## Anti-goals

- **A Protocol drawn as if it ran when it did not.** A hand-written Protocol with no run shows every step as *not run*. Brightfield does not fetch from the web or run a step to fill a grid. The only preview is the one that exists today: a generated `filter-rows` or `sort-rows` step over a local data file under 256 MB, on a DuckDB connection with external access off and its configuration locked.
- **A second reading of the spec that can drift from arc's.** Brightfield does not keep its own rules for what a step reads and makes for a Protocol it did not generate.
- **Running a stranger's code on open.** Opening starts no run, and a Protocol Brightfield did not make opens restricted until the analyst trusts it (`trust.rs`). This spec adds no way around either.

## Constraints

- **Opening starts no run.** A step the last run produced shows that run's state; a step never run reads *not run*. Ruled on 15 Oct.
- **Trust is unchanged.** A Protocol Brightfield did not make opens restricted: its steps, spine and sources show, nothing runs until the analyst trusts it, and the trust record lives in Brightfield's config folder, never in the Protocol's (`trust.rs`).
- **The managed edition's limits are unchanged.** In the App Store build, a `command:` step, a shell precondition, an operator that starts an outside program such as `uv`, and a step that installs a DuckDB extension cannot run however the Protocol is trusted; the band names the first such step (`beyond_edition.rs`). Such a Protocol still opens and reads.
- **Only arc writes the run record,** and an edit to someone else's spec patches it rather than regenerating it.
- **This repository is public.** The spec, code and commit messages say what the change does in their own words.

## The standard: what a hand-written Protocol must satisfy to open

A Protocol opens when arc loads its manifest. Within it, each step is held to the standard below. A step that meets it is drawn plainly; a step that does not is drawn with a mark. Nothing in this list refuses the Protocol.

| Step | Meets the standard when | Otherwise, the mark says |
|---|---|---|
| `sql:` | arc reads each statement: what it reads, and the table or file it creates or changes. | Which statement arc could not read, and arc's reason. The statements arc did read are still drawn. |
| `op:` | It names an operator and version the pinned arc holds, and arc knows what it reads and makes from its `with:` and declarations. | That arc does not know what the operator reads or makes. |
| `command:` | It declares what it reads (`depends_on:`) and makes (`produces:`). The step shows its one line. | "Does work but declares no data". |
| any step that reads nothing | It says so with an explicit empty declaration (for example `depends_on: []`). It is drawn with no incoming edges and no warning. | — |
| any step with no declaration at all | — | "Does work but declares no data", and, when it sits between steps that read and make data, a warning that it may change what a later step reads, and how to declare it. |
| an asset two steps create | — | Each data file or table has one creator, so "where did this come from" has one answer. Both creators are named. |
| a step that changes an asset | An earlier step creates the asset, or the step names it in `depends_on:`, which says it comes from outside the Protocol. It is drawn with an edge into the asset and one out, and carries no mark. | That the step changes an asset no earlier step creates and that it does not declare, so it would fail or write into what a previous run left behind, and how to declare it. arc's reading gives each asset's creators and changers and each step's declarations; the mark is computed from those in one place in Brightfield. |

### Creating an asset and changing it

A step creates an asset when it brings it into being or replaces it whole: `CREATE TABLE`, `CREATE OR REPLACE`, `COPY … TO` a file, or an operator that writes a file. A step changes an asset when it writes into one that already exists: `INSERT`, `MERGE` or `INSERT … ON CONFLICT`, `UPDATE` and `DELETE`. arc tells the two apart from each statement's own verb, which the statement-level reading already gives it.

Hugh, 2026-11-30: "creation and changing are different". An upsert is a deliberate act, and SQL already says it is one, so the window does not get in its way. This keeps one creator per asset, which is what Dagster (one definition per asset key) and dbt (one model per table, its incremental strategy deciding how rows reach the table) enforce. The difference is that arc writes "create, then upsert" as two steps, where those tools fold the upsert into the one producer. A later `CREATE OR REPLACE` of an asset an earlier step created is a second creator and is marked, because it throws away what the first step made.

A step marked as declaring no data is drawn in its row in run order and in the graph apart from the data steps, with no edges. Editing it marks no later step out of date, because Brightfield cannot know what depends on it. This follows how the asset-centric tools treat a step with side effects only: a different kind of thing from a data step, placed by its position, and outside the staleness computed over data edges.

### What the window refuses

Only what arc refuses to load: a manifest that will not parse, a step kind arc does not know, an operator or version the pinned arc does not hold, and a step that reads data only a later step makes. The window says what arc said, naming the step and the file, in plain words. `BRIGHTFIELD_PROTOCOL_OFFLINE` stays for the screenshot tools and is never named to a person.

## Approaches

1. **Brightfield widens its own reader.** Drop the rule that only Brightfield's shapes open, and draw every Protocol with the reader `brightfield-protocol` already has (sqlparser-rs in its DuckDB dialect, `sql_assets.rs`). No arcform work. But the graph can disagree with what arc runs, the reader is the parser arc replaced for DuckDB SQL, and an agent asking arc would get a different reading from the app's.
2. **arcform publishes its reading, and Brightfield draws from it.** arc adds a library call that takes a Protocol folder and returns each step with its kind, operator, statements and their reads and makes, its declarations, and what arc refuses. Brightfield draws the graph from that and adds its marks on top. An agent gets the same answer by asking arc. arcform's call lands first.
3. **Brightfield runs the `arc` command for its reading on each open.** The same reading without a library change, but the window would depend on a second copy of arc beside the app, where the App Store build links arc as a library and ships no `arc` program.

**Chosen: the second**, in the design session, because it is the only one that gives an agent and the app the same reading of a Protocol, through the library both already share, which is the principle this work rests on. Approaches 2 and 3 start a DuckDB process on open, since arc's DuckDB reading asks the DuckDB command line to parse the SQL (`sql_tokenize`, `json_serialize_sql`); parsing reads the text and runs none of it.

## The design

### arcform: a published reading of a Protocol

arc's asset graph and SQL reader are private to arcform today; its library publishes the manifest, editing, recording and run results (`arc::spec`). arcform adds, under `arc::spec`, one call that reads a Protocol folder without running anything and returns, for each step in run order:

- its name and kind (`sql`, `op`, `command`, `check`, `measure`, hook), and for `op:` its operator name and version;
- for `sql:`, each statement with its byte range in the model file, what it reads (tables and files), what it creates and what it changes, or the reason arc could not read it;
- what the step declares (`depends_on:`, `produces:`), and whether it declares nothing at all or an explicit empty list;
- the assets arc's graph holds, each with the step that creates it and the steps that change it.

It returns arc's refusal when the manifest will not load, in the words `arc run` would use. It reads DuckDB SQL with DuckDB's own parser, the reader arc already defaults to on DuckDB 2.0. The same reading is reachable from `arc mcp` and the command line, so an agent sees what the window sees; that surface is arcform's call.

### Brightfield: one open path for a Protocol it did not make

- **The open route.** In `window.rs`, where a manifest that is neither a one-step data file nor Brightfield's generated shape now meets the offline gate, Brightfield asks arc's reading instead. A refusal shows in the window with arc's words. Otherwise the reading becomes the Protocol's steps, spine and graph (`ProtocolInputs`), with the newest run record adopted as the agent-panels route does today (`adopt_newest_run`). A Protocol with panels an agent wrote still opens as those panels, ahead of this route.
- **The graph.** For a Protocol Brightfield did not generate, nodes and edges come from arc's reading and not from `sql_assets.rs`. Each SQL statement is its own node. This also fixes a saved join drawn as an opaque "statement 1" box and a lone `INSERT` step that draws no table, where Brightfield's own reader failed.
- **The marks.** Computed from arc's reading when the Protocol opens and drawn in the step's row and on its graph node: an unread statement, an operator arc cannot describe, a step that declares no data (with the between-data-steps warning), an asset with two creators, and a step that changes an asset nothing earlier creates. Each mark says what is missing and how to fix it.
- **Restricted until trusted.** Unchanged: the restricted band and its origin note show as for any Protocol Brightfield did not make, and the managed edition's band names a step it cannot run.
- **Editing.** Once trusted, recording an operation or typed SQL from the window appends a step through arc's record path, as it does for Brightfield's own Protocols. The refusals in `one_step.rs` (`writes_beside`, "is a hand-written Protocol … not overwriting it") give way to that path for a Protocol opened through this route, and Save leaves the manifest to arc.
- **Brightfield's own Protocols** keep their route through the data file (`generated.rs`, `one_step.rs`) and their previews.

## Calls made on the builder's questions

These were settled by the author of this spec, from the design session's rulings and the code, and are open to correction.

- **Every route that lays out a Protocol Brightfield did not generate reads it through arc.** That is the restricted route before trust (`open_restricted`, which uses Brightfield's own reader today through `load_protocol_offline`), the route after trust that now meets the offline gate, and the steps an agent-panels Protocol lays out beside its panels (`agent_protocol_inputs`). Panels still open first on that route. A Protocol arc refuses shows arc's refusal on every route, before and after trust.
- **The DuckDB that reads is the one that runs.** The window names to arc's reading the same DuckDB the run child gets (`run.rs`, `ENGINE_ENV`, the bundled `Contents/Helpers/duckdb` in an app). When no DuckDB 2 is reachable, the reading is whatever arc does then, its sqlparser-rs fallback included, so the window still matches arc; Brightfield does not fall back to a reader of its own.
- **Editing means what it means for Brightfield's own Protocols, and no more.** A trusted hand-written Protocol takes new steps through arc's record path, and whatever editing of an existing step the window offers for its own Protocols applies to these too. No new way of editing an `op:` or `command:` step someone else wrote is built here.
- **A step is added from a table in the grid, as today.** A hand-written Protocol that has never run has no table to start from until the analyst trusts and runs it; once it has run, its tables are there to add steps to. Showing a previous run's tables on reopening, which is separate work, widens this when it lands. No way of adding a step without a grid is built here.
- **A declared `produces:` on an `op:` or `command:` step counts as creating the asset.** A declaration names an asset but not a verb, so only a `sql:` statement can be read as changing one. A non-SQL step that writes into an existing table therefore shows as a second creator until a way to declare a change exists, which is arcform's call.
- **Done is measured on fixtures in this repository,** written for the purpose in the shapes the standard names: SQL steps of several statements, `op:` steps that fetch and export, a `command:` step that declares its data, one that declares none between data steps, a table created in one step and upserted in a later one, a second creator, an explicit empty declaration, and a manifest arc refuses. The nightly `sibling-manifests` report stays the measure of which open-analytics Protocols the pinned arc refuses, outside the gate. Bumping the arc pin for arcform's new call is part of the work.

## Left to the builder

- The exact shape and name of arcform's reading call, and how it reports an explicit empty declaration apart from none.
- How the marks are drawn in the spine row and on a graph node, within the existing warning treatment and `docs/ribbon.md`'s rule that a greyed command says why.
- Whether Brightfield's own Protocols also draw their graph from arc's reading in this work or later; the generated route must not regress either way.
- The order of the tasks, with arcform's call first.
