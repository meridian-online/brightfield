# Open a hand-written Protocol: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Protocol folder Brightfield did not make opens whenever arc loads it. Its graph is drawn from arc's own reading, each step outside the standard carries a mark, and once trusted it is edited through arc like any other Protocol.

**Architecture:** arcform publishes one library call, `arc::spec::read_protocol`. It reads a Protocol folder without running anything and returns each step's kind, statements, reads, creates and changes, its declarations, and the assets with their creators. The same call is reachable as `arc protocol read --json` and as an MCP tool. Brightfield bumps its arc pin and draws a hand-written Protocol's graph and marks from that reading. The offline gate is replaced by this route for every manifest that is neither a one-step data file nor Brightfield's generated shape. Brightfield's own Protocols keep their route.

**Tech Stack:** Rust 2024. arcform (`arc` crate, DuckDB 2.0 CLI through `json_serialize_sql` and `sql_tokenize`, sqlparser-rs as its fallback). Brightfield (`brightfield-protocol`, `brightfield-shell`, egui/kittest end-to-end tests).

**Spec:** `docs/superpowers/specs/2026-11-30-open-a-hand-written-protocol-design.md`

## Global Constraints

- Opening a Protocol starts no run, writes no file in the Protocol's folder, and creates no Protocol database.
- The trust store (`trust.rs`) and the restricted band are unchanged. The managed edition's limits (`beyond_edition.rs`) are unchanged.
- Only arc writes a run record or a manifest step. Brightfield writes a hand-written Protocol's manifest only through arc's record path.
- The window refuses only what arc refuses to load, in arc's words, naming the step and file.
- `BRIGHTFIELD_PROTOCOL_OFFLINE` stays for the screenshot tools and Brightfield's own shipped starts. No text a person sees on the hand-written route names it.
- The DuckDB that reads a Protocol is the one that runs it: the run child's (`run.rs`, `ENGINE_ENV`, `Contents/Helpers/duckdb` in an app). Brightfield has no fallback reader of its own on this route.
- Creating an asset is not changing it. `CREATE TABLE`, `CREATE OR REPLACE`, `CREATE VIEW`, `COPY … TO` and an operator's or `command:` step's declared `produces:` create. `INSERT` (including `OR REPLACE` and `ON CONFLICT`), `MERGE`, `UPDATE` and `DELETE` change.
- Both repos are public. Commit messages and PR text say what the change does in plain words, with no Kata refs, planning ids or local paths.
- Agents never merge. Hugh merges each pull request in Kenn Forge.
- Brightfield: before each commit run `cargo xtask ci --step fmt` and `cargo xtask ci --step clippy` and the touched tests; after each commit run `cargo xtask ci --step comment-citations`. arcform: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` with `DUCKDB_LIB_DIR` pointing at the DuckDB v2.0.0 release library and its CLI first on PATH (arcform's CLAUDE.md).

## Review Focus

1. **A SQL step that mixes statement kinds**, for example `CREATE TABLE t AS …; INSERT INTO t …; UPDATE t SET …`. Expected: one creator for `t`, two changes from the same step, and no mark. Owner: Task 1, `one_step_that_creates_then_changes_is_one_creator`.
2. **Table names that differ only by case or schema** (`Orders`, `main.orders`). Expected: they are the same asset, as arc's graph already lowercases, so `INSERT INTO Orders` after `CREATE TABLE orders` is a change, not "changes an asset nothing earlier creates". Owner: Task 2, `a_change_matches_its_creator_whatever_the_case`.
3. **A manifest whose `depends_on:` is written `depends_on:` with no value (YAML null)**. Expected: treated as declaring nothing, the same as leaving the key out, since only `[]` is an explicit empty list. Owner: Task 2, `a_null_declaration_is_no_declaration`.
4. **A Protocol whose DuckDB is missing on the machine.** Expected: the reading is arc's sqlparser-rs fallback and the window still opens with arc's words where arc warns. No Brightfield-side reading is used. Owner: Task 6, `a_hand_written_protocol_opens_when_no_duckdb_is_reachable`.
5. **Reopening after a run**, when a run record exists beside a hand-written Protocol. Expected: the newest run is adopted and its step states are shown over the reading's graph, as on the agent-panels route. Owner: Task 6, `a_hand_written_protocol_that_has_run_shows_its_newest_run`.

---

## Part A: arcform (repo meridian-online/arcform, branch `publish-a-protocol-reading`)

Part A lands as one pull request in arcform. Part B starts from Task 4 once Hugh has merged it.

### Task 1: each statement says what it creates and what it changes

**Files:**
- Modify: `src/introspect.rs` (`SqlAssets`, the sqlparser-rs reading near `Statement::Insert`, `Statement::Merge`, and `from_duckdb`)
- Modify: `src/duckdb_lineage.rs` (`Form`, and the statement framing that assigns `Form::Unread` to `UPDATE`, `DELETE` and `MERGE` today)
- Test: unit tests beside each, in the files' existing `#[cfg(test)]` modules

**Interfaces:**
- Produces: two new fields on `introspect::SqlAssets`, `pub creates: BTreeSet<String>` and `pub changes: BTreeSet<String>`. Every name in `outputs` is in exactly one of them. `outputs` keeps its meaning (their union), so `AssetGraph::build` and every current reader of `outputs` is unchanged.
- Produces: `Form::Update`, `Form::Delete` and `Form::Merge` in `duckdb_lineage`, each reading what its `FROM`/`USING`/subqueries read and changing its target.

- [ ] **Step 1: Write the failing tests** (run under both readers, the way the existing `expect(Form::…)` cases are run through `Ask`):
  - `create_table_creates`: `CREATE TABLE t AS SELECT * FROM a` gives `creates == {"t"}`, `changes` empty.
  - `create_or_replace_creates`: `CREATE OR REPLACE TABLE t AS SELECT 1` gives `creates == {"t"}`.
  - `copy_to_creates_the_file`: `COPY (SELECT 1) TO 'out.parquet'` gives `creates == {"out.parquet"}`.
  - `insert_changes`: `INSERT INTO t SELECT * FROM a` gives `changes == {"t"}`, `inputs == {"a"}`, `creates` empty. The same holds for `INSERT OR REPLACE INTO t …` and `INSERT INTO t … ON CONFLICT DO UPDATE SET x = excluded.x`.
  - `update_changes`: `UPDATE t SET x = s.x FROM s WHERE t.id = s.id` gives `changes == {"t"}` and `inputs == {"s"}`.
  - `delete_changes`: `DELETE FROM t WHERE id IN (SELECT id FROM gone)` gives `changes == {"t"}` and `inputs == {"gone"}`.
  - `merge_changes`: `MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN UPDATE SET x = s.x WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.x)` gives `changes == {"t"}` and `inputs == {"s"}`.
  - `one_step_that_creates_then_changes_is_one_creator`: `read_sql("CREATE TABLE t AS SELECT 1 AS x; INSERT INTO t VALUES (2); UPDATE t SET x = 3;")` gives three statements whose `creates`/`changes` are `{t}/{}`, `{}/{t}`, `{}/{t}`, and `merged()` holds `t` in both sets.
- [ ] **Step 2: Run them to see them fail.** Run `cargo test --lib introspect:: duckdb_lineage::`. Expected: compile errors on `creates`/`changes`, and on `Form::Update` and the other new forms.
- [ ] **Step 3: Implement.**
  - Add the fields, and record into them at the one place each reader records an output: `record_output` takes the verb.
  - `merge` extends both sets.
  - DuckDB's `json_serialize_sql` gives no tree for `UPDATE`, `DELETE` or `MERGE`, so frame them from their tokens, as `Form::Insert` frames its target and query today. Keep a statement that the framing cannot take as `Form::Unread` with its first word.
- [ ] **Step 4: Run the tests.** Run `cargo test --lib`. Expected: all pass, including the existing `expect(Form::…)` cases unchanged.
- [ ] **Step 5: Commit.** `git commit -m "A statement's reading says which tables it creates and which it changes"`

### Task 2: `arc::spec::read_protocol` returns arc's reading of a Protocol

**Files:**
- Create: `src/protocol_reading.rs`
- Modify: `src/lib.rs` (`mod protocol_reading;`), `src/spec.rs` (re-export, plus the module's doc example)
- Modify: `src/introspect.rs` (take the DuckDB program from the options instead of only from `ARC_DUCKDB_BIN`/PATH)
- Test: `tests/protocol_reading.rs`, with fixture folders under `tests/fixtures/protocol_reading/`

**Interfaces:**
- Consumes: `SqlAssets.creates`/`changes` (Task 1); `Manifest::load`, `AssetGraph::build`, `AssetGraph::validate_order`, `AssetGraph::validate_no_case_collisions`.
- Produces (all `#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]`, re-exported from `arc::spec`):

```rust
pub struct ReadOptions { pub duckdb: Option<std::path::PathBuf> }

pub fn read_protocol(dir: &std::path::Path, options: &ReadOptions) -> Result<ProtocolReading>;

pub struct ProtocolReading {
    pub name: String,
    pub steps: Vec<StepReading>,          // in manifest (run) order
    pub assets: Vec<AssetReading>,        // sorted by lowercased name
    pub warnings: Vec<String>,            // AssetGraph::warnings, as arc prints them
}
pub struct StepReading {
    pub name: String,
    pub kind: StepKind,                   // Sql | Op | Command | Check | Measure | Hook
    pub operator: Option<OperatorRef>,    // op: name and version, and whether the pinned arc holds it
    pub statements: Vec<StatementReading>,// sql: steps only
    pub reads: Vec<String>, pub creates: Vec<String>, pub changes: Vec<String>, // lowercased, sorted
    pub depends_on: Declared, pub produces: Declared,
}
pub struct OperatorRef { pub name: String, pub version: String, pub known: bool }
pub struct StatementReading {
    pub index: usize,                     // from 1
    pub line: usize,                      // from 1
    pub byte_range: Option<(usize, usize)>,
    pub reads: Vec<String>, pub creates: Vec<String>, pub changes: Vec<String>, pub internal: Vec<String>,
    pub read_by: String,                  // ReadBy::as_str(): "duckdb" | "sqlparser" | "nothing"
    pub unread: Option<String>,           // arc's unread_warning text when read_by is "nothing"
}
pub enum Declared { Absent, Empty, Names(Vec<String>) }
pub struct AssetReading { pub name: String, pub kind: String, pub created_by: Vec<String>, pub changed_by: Vec<String> }
```

- `Err` carries arc's refusal in the words `arc run` uses: a manifest that will not parse or validate, a step whose data only a later step makes (`validate_order`), a case collision, or an `UnreadableStep::refusal`.
- `Declared` is read from the manifest's YAML as written, not from `Step`. `Step::depends_on` defaults to an empty `Vec` and cannot tell a missing key from `[]`. A key with a null value is `Absent`.
- An `op:` or `command:` step's declared `produces:` names go into `creates`. A declaration carries no verb, so only SQL can change an asset (spec, "Calls made").

- [ ] **Step 1: Write the fixtures**, one folder each with `arcform.yaml` and `models/*.sql`:
  - `several_statements`: one SQL step creating `a`, then a join creating `b` from `a` and `c`.
  - `create_then_upsert`: step 1 `CREATE TABLE orders …`; step 2 `INSERT INTO orders … ON CONFLICT …`.
  - `two_creators`: two steps that both `CREATE OR REPLACE TABLE orders`.
  - `change_before_create`: step 1 `INSERT INTO orders …`, with no step that creates `orders`.
  - `declarations`: a `command:` step with `depends_on: []`, one with no `depends_on:` key, one with `depends_on:` and a null value, and one declaring `produces: [out.csv]`.
  - `unknown_operator`: an `op: no_such_op@1` step.
  - `refused_order`: a step that reads a table only a later step creates.
- [ ] **Step 2: Write the failing tests** in `tests/protocol_reading.rs`:
  - `statements_are_read_one_by_one`: `several_statements` has two `StatementReading`s with byte ranges, the second with `reads == ["a", "c"]` and `creates == ["b"]`.
  - `a_change_is_not_a_second_creator`: in `create_then_upsert`, the asset `orders` has `created_by == ["step_1"]` and `changed_by == ["step_2"]`.
  - `two_creators_are_both_named`: `orders.created_by` has both steps.
  - `a_change_with_no_creator_is_listed_as_such`: `orders.created_by` is empty and `changed_by == ["step_1"]`.
  - `a_change_matches_its_creator_whatever_the_case`: `CREATE TABLE orders` then `INSERT INTO Orders` gives one asset, `orders`.
  - `explicit_empty_is_not_absent`: the four `declarations` steps read `Empty`, `Absent`, `Absent` (`a_null_declaration_is_no_declaration`) and `Names(["out.csv"])`, and the last one's `creates == ["out.csv"]`.
  - `an_unknown_operator_is_read_not_refused`, if arc's manifest validation does not already refuse an unknown `op:`; otherwise `an_unknown_operator_is_refused_in_arcs_words`. Check `manifest.rs`'s resolution of `op:` against the catalog and keep whichever matches arc's behaviour today. The spec says the window refuses what arc refuses.
  - `a_refused_order_returns_arcs_words`: the `Err`'s text equals the `arc run` refusal for the same folder.
  - `reading_runs_nothing`: after reading any fixture, the folder's file list is unchanged and no `.arc/` or database file exists.
- [ ] **Step 3: Run them to see them fail.** Run `cargo test --test protocol_reading`. Expected: unresolved `read_protocol`.
- [ ] **Step 4: Implement `read_protocol`.**
  - Build it from `Manifest::load`, `AssetGraph::build` and the per-step `introspect::read_sql` results already computed there. Expose what `build` holds per step instead of reading the SQL twice.
  - Thread `ReadOptions::duckdb` into the reader so a caller can name its DuckDB without setting an environment variable for its whole process. `None` keeps today's lookup.
- [ ] **Step 5: Run the tests.** Run `cargo test`. Expected: all pass.
- [ ] **Step 6: Commit.** `git commit -m "arc's library reads a Protocol without running it: each step's statements, reads, creates and changes"`

### Task 3: the reading from the command line and from MCP

**Files:**
- Modify: `src/cli.rs` (a `Read` variant under the existing `Protocol` subcommand), `src/main.rs` (dispatch)
- Modify: `src/mcp/mod.rs` (a `protocol_read` tool beside `operation_describe`)
- Modify: `README.md` (the command's one paragraph), and the skills text if `src/skills.rs` lists the protocol commands
- Test: `tests/protocol_reading.rs` (CLI), `src/mcp/mod.rs` tests (tool)

**Interfaces:**
- Consumes: `read_protocol`, `ProtocolReading: Serialize` (Task 2).
- Produces: `arc protocol read [--dir <dir>] --json`, which prints `ProtocolReading` as JSON and exits 0, or prints arc's refusal on stderr with an `error: ` prefix and exits non-zero. Also the MCP tool `protocol_read` with argument `{ "dir": string }`, returning the same JSON.

- [ ] **Step 1: Write the failing tests.**
  - `the_command_line_prints_the_reading`: `arc protocol read --dir <create_then_upsert> --json` parses as JSON equal to `serde_json::to_value(read_protocol(..))`.
  - `the_command_line_refuses_in_arcs_words`: on `refused_order`, the exit is non-zero and stderr carries the same text as Task 2's `Err`.
  - `protocol_read_tool_matches_the_library`: the MCP tool's result for `several_statements` equals the library's JSON.
- [ ] **Step 2: Run them to see them fail.** Run `cargo test --test protocol_reading` and `cargo test --lib mcp`.
- [ ] **Step 3: Implement** the variant, the dispatch and the tool.
- [ ] **Step 4: Run the full suite.** Run `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`. Expected: clean.
- [ ] **Step 5: Commit.** `git commit -m "arc protocol read and the protocol_read tool print arc's reading of a Protocol"`
- [ ] **Step 6: Open the pull request**: push, `gh pr create`, register it with Forge, then run roborev's branch review, fix it and close it. Report it ready to Hugh with its link and stop Part A. Hugh merges it.

---

## Part B: Brightfield (this repo, branch `open-a-hand-written-protocol`)

Task 4 may be written before Part A merges. Tasks 5 to 8 need the new arc pin.

### Task 4: hand-written Protocol fixtures in the shapes the standard names

**Files:**
- Create: `crates/brightfield-shell/tests/data/hand-written/<shape>/arcform.yaml` and `models/*.sql` for each shape below, each reading only files inside its own folder (small CSVs in `data/`)
- Create: `crates/brightfield-shell/tests/support/hand_written.rs` with `pub fn fixture(shape: &str) -> tempfile::TempDir`, which copies a shape into a fresh folder so a test never writes into the tree

**Shapes:** `several_statements` (a CREATE, then a join of two tables in one step); `op_fetch_and_export` (an `op:` read of a local file and a `COPY … TO` export); `command_declared` (`command:` with `depends_on:` and `produces:`); `command_undeclared_between` (a `command:` with no declarations between two SQL steps); `explicit_empty` (`command:` with `depends_on: []` first); `create_then_upsert`; `two_creators`; `change_before_create`; `refused` (a step that reads what only a later step creates).

- [ ] **Step 1: Write the fixtures and the helper.**
- [ ] **Step 2: Check each shape against the arc pinned today.** Run `target/duckdb-cli/duckdb --version`, then `arc validate` in each fixture if the pinned arc's binary is built, or arc's `Manifest::load` in a throwaway test. Expected: every shape loads except `refused`. Record any shape the current pin refuses in the task's commit message, since that is what Task 6 must show in arc's words.
- [ ] **Step 3: Commit.** `git commit -m "Test Protocols written by hand, in each shape the open standard names"`

### Task 5: bump the arc pin to the commit that publishes the reading

**Files:**
- Modify: `Cargo.toml` (`arc = { … rev = "<merged arcform commit>" … }`), `Cargo.lock`
- Modify: `crates/brightfield-protocol/Cargo.toml` if it pins arc separately; README §"The arcform dependency" if the bump procedure asks for a note

- [ ] **Step 1: Follow README §"The arcform dependency"** to move `rev` to arcform's merge commit for Part A, and update the lock with `cargo update -p arcform --precise <rev>`.
- [ ] **Step 2: Verify.** Run `cargo xtask ci --step fmt`, `cargo xtask ci --step clippy`, `cargo xtask ci --step test-default`. Expected: green with no source change. A test that changes because arc's reading of `INSERT`/`UPDATE` now differs gets fixed in this task, and the commit says why.
- [ ] **Step 3: Commit.** `git commit -m "Pin the arc that publishes its reading of a Protocol"`

### Task 6: one open route for a Protocol Brightfield did not make

**Files:**
- Modify: `crates/brightfield-protocol/src/graph.rs` (`build_graph` keeps its signature; a new `build_graph_from_reading`; `StepIr` filled from the reading)
- Modify: `crates/brightfield-protocol/src/sql_assets.rs` (`StatementAssets::Parsed` gains `changed: BTreeSet<String>`)
- Modify: `crates/brightfield-shell/src/protocol.rs` (new `load_protocol_through_arc`)
- Modify: `crates/brightfield-shell/src/window.rs`: `Boot::open`'s offline-gate branch near line 2055, `agent_protocol_inputs` (line 868) and `open_restricted` (line 19737)
- Modify: `crates/brightfield-shell/src/run.rs` (a `pub fn reading_duckdb() -> Option<PathBuf>` that returns the same DuckDB the run child is given)
- Test: `crates/brightfield-protocol/src/graph.rs` unit tests; new `crates/brightfield-shell/tests/open_hand_written.rs`
- Update: the tests that assert today's refusal of a hand-written folder: `tests/generated_steps.rs` (`a_hand_written_step_beside_a_recorded_sql_step_is_refused_by_name`), `tests/generated_reopen.rs` (the two `refused.contains(OFFLINE_VAR)` cases) and `tests/door_tree.rs`'s `hand_written_opened`. Each now opens, or shows arc's refusal where arc refuses. Keep `tests/front_door.rs`'s start-button case, which is Brightfield's own shipped start.

**Interfaces:**
- Consumes: `arc::spec::{read_protocol, ReadOptions, ProtocolReading, StepReading, StatementReading, Declared}` (Task 2).
- Produces:

```rust
// brightfield-protocol/src/graph.rs
pub fn build_graph_from_reading(manifest: &Manifest, reading: &arc::spec::ProtocolReading) -> AssetGraph;
// brightfield-shell/src/protocol.rs
pub fn load_protocol_through_arc(dir: &Path, duckdb: Option<&Path>) -> Result<ProtocolInputs, String>;
// ProtocolInputs gains:
pub reading: Option<arc::spec::ProtocolReading>,   // Some on this route only; Task 7 reads it
```

- `build_graph_from_reading` turns each `StatementReading` into a `StatementAssets::Parsed` in the same builder `build_graph` uses. Each SQL statement is its own node. A `changes` name gets an edge from its asset node into the step and one back out to that same asset node, and no new node. A statement with `read_by == "nothing"` becomes `StatementAssets::Opaque` carrying arc's `unread` text. `ctes` and `main_reads` stay empty here. My call: the CTE fold draws inside one step and changes no edge between steps, so on this route it keeps reading a step's top-level CTEs from the model text with the existing code. Report this call to Hugh with the plan.
- `load_protocol_through_arc` calls `read_protocol`, maps `Err(e)` to `e.to_string()`, builds the four graphs as `inputs_from` does, from `build_graph_from_reading`, and adopts the newest run (`adopt_newest_run`).

- [ ] **Step 1: Write the failing unit tests** in `graph.rs`, over readings built in the test:
  - `each_statement_is_its_own_node`: two statements creating `a` and `b` give two relation nodes, with an edge from `a` to `b`.
  - `a_change_draws_into_and_out_of_the_same_table`: `create_then_upsert` gives one `orders` node, with edges `orders → step_2` and `step_2 → orders` and no second `orders` node.
  - `an_unread_statement_is_an_opaque_chip_with_arcs_words`.
  - `a_join_is_drawn_as_a_join`: a saved two-table join gives both input edges into the produced table, and no opaque "statement 1".
  - `a_lone_insert_draws_its_table`: a step that is only `INSERT INTO t SELECT * FROM 'x.csv'` draws `x.csv → t`.
- [ ] **Step 2: Write the failing end-to-end tests** in `tests/open_hand_written.rs`, each opening a Task 4 fixture through the same entry `tests/door_tree.rs` uses:
  - `every_standard_shape_opens`: each shape but `refused` opens with no error banner, and its spine lists the manifest's steps in order.
  - `a_refused_protocol_shows_arcs_words`: `refused` shows an error banner whose body equals `arc::spec::read_protocol(..).unwrap_err().to_string()` and never contains `BRIGHTFIELD_PROTOCOL_OFFLINE`.
  - `opening_runs_nothing`: after opening each shape, the folder holds exactly the files it held before.
  - `a_hand_written_protocol_opens_when_no_duckdb_is_reachable`: with the reading DuckDB pointed at a missing path, `several_statements` still opens and draws arc's sqlparser-rs reading.
  - `a_hand_written_protocol_that_has_run_shows_its_newest_run`: copy a run record the fixture's own `arc run` wrote, generated once in the test with the pinned arc, and check the spine shows each step's state.
  - `the_restricted_route_reads_through_arc`: an untrusted `create_then_upsert` opens restricted and its graph equals the trusted open's graph.
  - `agent_panels_steps_read_through_arc`: a fixture with an agent's panel opens as panels, and its steps come from arc's reading.
- [ ] **Step 3: Run them to see them fail.** Run `cargo test -p brightfield-protocol graph::` and `cargo test -p brightfield-shell --test open_hand_written`.
- [ ] **Step 4: Implement.**
  - `Boot::open`'s fall-through branch calls `load_protocol_through_arc` in place of `offline_optin`/`run_less_manifest_refusal`. `agent_protocol_inputs` and `open_restricted` call it in place of `load_protocol_offline`.
  - `load_protocol_offline` stays for the screenshot tools and the shipped starts.
  - `reading_duckdb()` returns the path `run.rs` gives the run child under `ENGINE_ENV`.
- [ ] **Step 5: Run the touched tests.** Run `cargo test -p brightfield-protocol` and `cargo test -p brightfield-shell --test open_hand_written --test generated_steps --test generated_reopen --test door_tree --test front_door --test protocol_panels_window`. Expected: all pass.
- [ ] **Step 6: Commit.** `git commit -m "A Protocol Brightfield did not make opens through arc's reading of it"`

### Task 7: the marks

**Files:**
- Create: `crates/brightfield-protocol/src/marks.rs` (`pub mod marks;` in `lib.rs`)
- Modify: `crates/brightfield-shell/src/protocol.rs` (`ProtocolInputs.marks`, filled in `load_protocol_through_arc`; the inspector's facts near line 6351 show a step's marks)
- Modify: `crates/brightfield-protocol/src/graph.rs` (`build_graph_from_reading` sets `AssetNode.issue` on a marked step's nodes, so `asset_scene.rs` draws its badge)
- Modify: the spine row's drawing in `crates/brightfield-shell/src/spine.rs`, showing a marked step with the existing warning treatment
- Test: `marks.rs` unit tests; `tests/open_hand_written.rs`

**Interfaces:**
- Consumes: `ProtocolReading` (Task 2), `ProtocolInputs.reading` (Task 6).
- Produces:

```rust
pub enum StepMark {
    UnreadStatement { statement: usize, line: usize, reason: String },
    UnknownOperator { name: String, version: String },
    NoDeclaration { between_data_steps: bool },
    SecondCreator { asset: String, creators: Vec<String> },
    ChangesUncreated { asset: String },
}
impl StepMark { pub fn words(&self) -> String; }
pub fn step_marks(reading: &arc::spec::ProtocolReading) -> BTreeMap<String, Vec<StepMark>>;
// ProtocolInputs gains: pub marks: BTreeMap<StepId, Vec<StepMark>>
```

- Rules, from the spec's standard table:
  - `NoDeclaration` applies to a `command:` step whose `depends_on` and `produces` are both `Absent`. `between_data_steps` is true when a step before it and a step after it each read or create data. A `Declared::Empty` step carries no mark.
  - `UnknownOperator` applies when `operator.known` is false.
  - `SecondCreator` goes on every creator of an asset with more than one `created_by`.
  - `ChangesUncreated` goes on a step in an asset's `changed_by` when no step before it is in the asset's `created_by` and the step does not name the asset in its `depends_on:`. A `depends_on:` entry is how a step says the asset comes from outside the Protocol.
  - Nothing marks a step that changes an asset an earlier step created.
- Words (exact; each says what is missing and how to fix it):
  - UnreadStatement: `Statement {statement} (line {line}) was not read: {reason}`
  - UnknownOperator: `arc does not know what {name}@{version} reads or makes`
  - NoDeclaration: `Does work but declares no data`, followed when `between_data_steps` by `. It sits between steps that read and make data, so it may change what a later step reads: list what it reads under depends_on and what it makes under produces, or write depends_on: [] if it reads nothing.`
  - SecondCreator: `{asset} is created by more than one step ({creators joined by ", "}), so where it came from has no single answer. Keep one step that creates it, and have the others insert into it.`
  - ChangesUncreated: `This step changes {asset}, which no earlier step creates, so it would fail or write into what a previous run left behind. If {asset} comes from outside this Protocol, list it under depends_on.`
- A marked step's edits mark no later step out of date when the mark is `NoDeclaration`, as the spec says. Check whatever staleness the window computes on this route, and make it skip such steps.

- [ ] **Step 1: Write the failing unit tests**, one per mark from the Task 4 shapes' readings, plus `a_change_after_a_create_is_not_marked`, `a_change_to_a_declared_outside_table_is_not_marked` (`change_before_create` with `depends_on: [orders]` on its step) and `explicit_empty_is_not_marked`. Each asserts the exact words.
- [ ] **Step 2: Write the failing end-to-end test** `marks_show_in_the_row_and_on_the_node`: opening `two_creators` shows the SecondCreator words in the inspector for both steps, and the `orders` node carries an issue badge.
- [ ] **Step 3: Run them to see them fail.** Run `cargo test -p brightfield-protocol marks::` and `cargo test -p brightfield-shell --test open_hand_written`.
- [ ] **Step 4: Implement**, following `docs/ribbon.md`'s rule that what is greyed or flagged says why.
- [ ] **Step 5: Run the touched tests, then the snapshot targets** whose baselines the badge could change. Run `cargo test -p brightfield-shell --test workflow_graph_baseline --test inspector_contract`. Expected: unchanged baselines for Brightfield's own Protocols. A redrawn baseline is drawn on the Mac Studio only.
- [ ] **Step 6: Commit.** `git commit -m "A hand-written step outside the standard is marked with what is missing and how to fix it"`

### Task 8: a trusted hand-written Protocol is edited through arc

**Files:**
- Modify: `crates/brightfield-shell/src/window.rs`. On the Task 6 route the window holds the Protocol's folder as `self.protocol.doc.model.source()`, so `record_pending` records through `crate::operation::record_step` as it does for Brightfield's own Protocols. Find where the generated route sets the source and set it the same way here.
- Modify: `crates/brightfield-shell/src/one_step.rs`. `writes_beside`'s refusals stay for saving a data file over a folder. Save on a Protocol opened through the Task 6 route writes nothing itself: it records the pending work through arc.
- Test: `tests/open_hand_written.rs`

- [ ] **Step 1: Write the failing tests.**
  - `a_trusted_hand_written_protocol_takes_a_new_step_through_arc`: trust `create_then_upsert`, run it with the pinned arc, reopen it, add a `filter-rows` operation from the grid's `orders` table and Save. `arcform.yaml` now ends with the new step, in the form `arc operation record` writes, and every byte before it is unchanged.
  - `an_untrusted_hand_written_protocol_records_nothing`: the same gesture while restricted is greyed, with its reason, and the folder is unchanged.
  - `a_never_run_hand_written_protocol_offers_no_table_to_start_from`: the grid is empty and says the Protocol has not run, with no other failure.
- [ ] **Step 2: Run them to see them fail.** Run `cargo test -p brightfield-shell --test open_hand_written`.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the touched tests.** Run `cargo test -p brightfield-shell --test open_hand_written --test one_step_protocol --test save_records_operation --test cmd_s_saves_the_protocol --test versions_step_back`. Expected: all pass.
- [ ] **Step 5: Commit.** `git commit -m "A trusted hand-written Protocol takes new steps through arc's record path"`

### Task 9: fold the design into the repo's docs and make the branch ready

**Files:**
- Create: `docs/hand-written-protocols.md`, covering what a hand-written Protocol must satisfy to open, the marks and their words, creating versus changing, the refusal rule, and editing after trust. Each of Hugh's rulings goes in with its reason, in plain words, naming no planning ids.
- Modify: `CLAUDE.md`, adding one line under "Docs" saying when to read it.
- Delete: `docs/superpowers/specs/2026-11-30-open-a-hand-written-protocol-design.md` and this plan.

- [ ] **Step 1: Write the doc and the CLAUDE.md line. Delete the spec and plan.**
- [ ] **Step 2: Run the full gate.** Push, then run `cargo xtask gate <pr>` on the Mac Studio, which takes about 25–40 minutes. Also run the end-to-end targets touched in Tasks 6–8 locally, as the gate leaves them to the nightly.
- [ ] **Step 3: Review.** Run `roborev review --branch --wait`, fix or answer each finding at Medium and above, close the review, wait on `gh pr checks <pr> --watch`, and link the pull request to its Kata issue in Forge.
- [ ] **Step 4: Report the pull request ready to Hugh** with the gate's test totals and the rulings made during the build in its description. Then stop.

## Dependencies and costs

| Task | Needs | Verification | Rough cost |
|---|---|---|---|
| 1 | — | `cargo test --lib` in arcform | a few minutes |
| 2 | 1 | `cargo test` in arcform | 5–10 min |
| 3 | 2 | arcform fmt, clippy, full test | 10 min |
| 4 | — | fixture load check | under a minute |
| 5 | Part A merged by Hugh | `cargo xtask ci --step test-default` | 15–25 min |
| 6 | 4, 5 | `brightfield-protocol` tests plus six shell targets | 10–20 min |
| 7 | 6 | marks tests plus two snapshot targets | 10 min |
| 8 | 6, 7 | five shell targets | 10–15 min |
| 9 | 8 | `cargo xtask gate`, roborev, checks | 25–40 min gate |
