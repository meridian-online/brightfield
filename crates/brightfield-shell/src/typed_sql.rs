//! **Typed SQL in the chart palette.** Text on the query line that reads as a
//! statement is previewed in the grid and, when kept, becomes a step of the
//! Protocol that Save records through arc. This module holds the parts of that
//! which need no window; the window drives them.
//!
//! **Detection.** Text is a statement when its first word, after leading
//! whitespace, is `select`, `with` or `from` in any case, followed by the end
//! of the text or a character that cannot continue an identifier
//! ([`crate::overlays::is_statement`]): `selection` is a search, and `select*`
//! is a statement. No key is added for it. The palette turns into the
//! statement form, a card with no scrim that stands where the palette stood
//! as it opened, as wide as the palette, and grows down towards the foot of
//! the window a line at a time, so the card does not move as the typed text
//! becomes a statement. Enter adds a line, Cmd+Enter keeps and Esc closes and
//! keeps nothing. Opening another document closes it and drops what was
//! typed. This is the chart palette of a window whose Protocol
//! came from a data file; anywhere else the text stays a search.
//!
//! **The pause and the stop.** [`TypedReads`] holds the text being typed, the
//! read of it under way, and the last answer whose rows read. A read starts
//! once the text has rested for [`TYPED_PAUSE`], 100 ms. It parses the
//! statement, runs it on the isolated connection with external access off and
//! under the preview's file limit and deadline, reads its first page, and asks
//! arc's library what it makes of the statement, which ends when the read is
//! stopped or after [`RECOGNISE_DEADLINE`]. So it runs on a
//! worker, and a frame starts, stops and collects reads without waiting on
//! one. An edit while a read is under way stops that read, and so does closing
//! the form. A statement that is not exactly one query that reads rows is
//! refused before it runs, and the row under the query line gives DuckDB's
//! reason once the text has rested for [`REFUSAL_PAUSE`], so the reasons for
//! half-typed text do not come and go between keys. Cmd+Enter gives it at once.
//!
//! **A refused statement fades the last good rows** ([`TypedReads::faded`]).
//! They stay in the grid, drawn at [`crate::data_grid::FADED_PREVIEW_OPACITY`],
//! from the first refusal the form says until a text answers or the line returns to the
//! statement they are of. The grid gives them up only when the form closes or
//! its text stops being a statement and the palette is a search again. A
//! statement that returns no rows is an answer, and the grid says so with
//! [`crate::data_grid::TYPED_NO_ROWS`]
//! (`a_statement_that_returns_no_rows_says_so` in
//! `tests/typed_sql_palette.rs`).
//!
//! **The file is loaded once for the form.** The reader keeps one preview
//! connection ([`brightfield_engine::WarmPreview`]) from the form's opening,
//! when [`TypedReads::warm_up`] loads the data file, until it closes. It holds
//! the loaded table and the steps the last statement read, and their steps,
//! made; each read runs only the statement, and the filter's count and page,
//! on it. A statement that reads other steps' tables drops the connection and
//! loads the file again with those steps. The table is held whole rather than
//! a sample of its rows, so an aggregate's preview is the figure a run gives.
//! A change to the file while the form is open is seen when the form next
//! opens (`the_file_is_loaded_once_while_the_form_is_open` in
//! `tests/typed_sql_reads.rs`).
//!
//! **Names are offered as they are typed** ([`TypedReads::names_at`]): the
//! Protocol's tables after `FROM` or `JOIN`, and elsewhere the columns of the
//! tables the statement reads. While they are listed at the caret, Up and Down
//! choose, Enter or Tab takes the chosen one, quoted where it must be, and Esc
//! closes the list and not the form; Ctrl+Space lists them with no letter
//! typed. With no list, those keys do what they do on the form.
//!
//! **The part at the cursor is previewed** (`typed_sql/part.rs`): with the cursor in a
//! CTE or a bracketed subquery, the grid shows that part's rows and its column
//! band, under a line naming the part by the CTE's name or the subquery's
//! alias. The field washes the query the cursor is in and boxes the
//! expression or name under it, over the syntax's own ink, as the step editor
//! does. Keeping and the row under the statement stay the whole statement's.
//!
//! **The statistics row is the preview's.** Once a read has sent its page, the
//! same worker profiles every row the statement returns, on the connection the
//! page was read on and from the table the page was read from, and sends the
//! profile after it: the page does not wait for the profile. The grid draws the plain header until the profile
//! lands, then the column band over the preview's own counts, ranges and
//! histograms, under [`crate::data_grid::PREVIEW_STATISTICS`]. A typed filter
//! is the statement's rows too, so its band is the filtered rows', never the
//! loaded table's. An edit stops a profile under way as it stops a read, and a
//! profile that fails says why in place of the band.
//!
//! **Cmd+Enter has two outcomes.** It keeps the statement once a read has
//! answered the text as it stands; until then it starts that read without
//! waiting out the pause, and the form stays open.
//!
//! - A statement arc reads as a `filter-rows` of the loaded table lands in the
//!   grid's `where` field, as the filter key leaves it: applied and
//!   unrecorded, with no step of its own, and recorded at Save as the step the
//!   filter key records (see [`crate::grid_foot`]). While it is on the form,
//!   the row under the query line says `filter-rows on <table> · <n> rows` and
//!   the grid previews the condition with that count over its first page, which
//!   is as far as the grid scrolls. When the page was refused, the grid
//!   keeps the rows it had, and the row says the filter's are not shown and why.
//! - Any other statement is kept as a SQL step. While it is on the form the
//!   row says `a SQL step`, or `replaces <name>` when it would correct the
//!   held step, and the grid previews its first page under the preview
//!   label; kept, it is laid out at the foot of the Protocol, its
//!   table is brought to the front in the grid with the cursor on its first
//!   cell, and its rows are counted on a worker. A count that was refused is
//!   tried again when the step's grid is next brought to the front. A palette opened over a kept
//!   statement's grid holds that statement, selected: kept again, it corrects
//!   the step in place under its name, unless it reads that step's own table,
//!   which makes it the step after it. When Save or Run recorded the held
//!   step while the form stood, the correction is kept as a step of its own
//!   under a fresh name, since recorded SQL is not edited.
//!
//! **The name rule** ([`typed_step_name`]): `<table it reads>_sql_by_<column>`
//! when the statement turns on one column, which is the single column of its
//! `GROUP BY`, else of a window's `PARTITION BY`, else the single column its
//! `WHERE` names; otherwise `<table it reads>_sql`. A name a step of the
//! Protocol already has, in any case, takes `_2`, `_3` and so on. The step's
//! table has the same name, so the spine draws the step's row as `sql`, as it
//! draws the load step's as `load`, rather than list one name twice
//! ([`crate::protocol::SpineRow::shown`]). A name is fixed when its statement
//! is kept, and Save does not change it.
//!
//! **An operation's draft is kept the same way.** A step an operation made is
//! a [`TypedStep`] too, carrying what arc is asked to record
//! ([`TypedStep::operation`]) with arc's model for it as its statement. It is
//! laid out, previewed and counted as a kept statement is, by running that
//! model, and Save records it through `arc operation record`
//! ([`crate::operation::record_step`]), so the file arc writes is the one any
//! other way of recording the operation writes. The spine's `remove-step` on a
//! kept step takes it back, since no file holds it.
//!
//! **Unsaved steps are in the Protocol graph.** A kept statement is a
//! [`TypedStep`]. The window lays the Protocol out again from its folder with
//! the kept steps after the folder's own
//! ([`crate::one_step::OneStepProtocol::inputs_with_typed`]), so the graph
//! draws each one's node and table, a later statement can read its table, and
//! a grid over it previews through the steps it reads. The graph is handed
//! `lineage_model` for each in place of the statement, so the node does not
//! depend on the graph's parser reading DuckDB's own syntax. In the spine the
//! step and its table carry the not-recorded mark, the foot row's filled dot,
//! and the table's row gives its count once the count is in. The unsaved mark
//! stays on while a step is kept, and the close question names it. A run's
//! record is matched against the steps less the kept ones, so a statement kept
//! after a run leaves that run's statuses on the steps it ran, and the Steps
//! sheet lists the kept step after them
//! (`a_run_record_leaves_the_typed_step_in_the_sheet` in
//! `tests/typed_sql_nodes.rs`).
//!
//! **Save records the work in the order it was made**
//! ([`crate::window::MeridianApp::record_pending`]): an applied grid view as
//! `filter-rows` and then `sort-rows`, and a kept statement through
//! `arc sql record` under the name it was kept with
//! ([`crate::operation::record_sql`]). arc writes a statement it reads as an
//! operation as that operation's generated step, and any other as
//! `models/NN_<name>.sql`, holding `CREATE OR REPLACE TABLE "<name>" AS`, a
//! newline, the statement as typed, and a final newline when it had none. A
//! refusal raises a banner in arc's words: what was recorded before it stays
//! recorded, and what it refused and what follows stay kept, under the unsaved
//! mark, for the next Save. A Run records the pending work first, as Save
//! does.
//!
//! **Reopening.** A folder holding SQL steps in the shape `arc sql record`
//! writes opens with them laid out after the load
//! ([`crate::generated::parse_sql_step`]). Each reads *not run* until a run's
//! record says otherwise, its grid previews its first page, and the palette
//! over it takes more statements, which read its table as they read a kept
//! step's.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use brightfield_engine::{
    preview_row_count_stoppable, statement_reading, FileReader, PreviewBounds,
    PreviewExtensionRequest, PreviewExtensions, PreviewOp, PreviewRefusal, PreviewStop,
    StatementReading, WarmPreview, PREVIEW_FILE_LIMIT_BYTES,
};

use crate::data_grid::{GridPage, PreviewHooks, PREVIEW_ROWS};
use crate::extensions_ensure::{
    check_edition_allows_requests, collect_preview_extensions, preview_mode,
    run_inside_gate_with_ensure, vetted_policy, EnsureContext, EnsureError, PreviewExtensionConfig,
};
use crate::generated::{
    declared_extensions_for_chain, sql_step_name_for, GeneratedStep, StepEffect,
};
use crate::one_step::ColumnFacts;
use crate::operation::{recognise_until, Recognised, RECOGNISE_DEADLINE};
use crate::run::Runner;

mod names;
mod part;

pub use names::NamesOffered;
pub use part::{CaretFocus, PartAnswer, PartView, StatementPart};

/// The name for a step made from the statement `reading` describes: the first
/// table it reads and the column it turns on, made free of `taken`.
#[must_use]
pub fn typed_step_name(reading: &StatementReading, taken: &BTreeSet<String>) -> String {
    sql_step_name_for(
        reading.tables.first().map(String::as_str),
        reading.name_column.as_deref(),
        taken,
    )
}

/// What a kept `check:` step carries beyond its name, query and reads: its
/// required one-line `risk:` and its `severity:`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckStep {
    /// One line saying what goes wrong if the check fails.
    pub risk: String,
    /// `error` (default) or `warn`.
    pub severity: crate::generated::CheckSeverity,
}

/// What a kept `patch-rows` step created from grid editing carries beyond its
/// `StepRequest` and arc model: the companion `read-file` step name, relative
/// patch path under `patches/`, DuckDB SQL constructing the patch table in
/// memory (for previews before Save and Parquet export at Save), and the
/// staged edits so reopening the kept step for correction restores them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchStep {
    /// Step and table name for the `read-file` step loading the patch file.
    pub patch_table: String,
    /// Protocol-relative path written at Save (`patches/<patch_table>.parquet`).
    pub patch_rel_path: String,
    /// DuckDB SQL constructing `patch_table` in memory.
    pub setup_sql: String,
    /// Key column(s) identifying rows, restored when correcting the kept step.
    pub keys: Vec<String>,
    /// Staged grid edits, restored when correcting the kept step.
    pub edits: Vec<crate::operation_ui::patch_rows::RowEdit>,
    /// DuckDB storage type per column captured from the base table's schema.
    pub column_types: std::collections::BTreeMap<String, String>,
}

/// One typed asset an unsaved operator step reads or produces, carrying the
/// asset kind reported by `arc::spec::check_operator_with` (`"table"`,
/// `"file"`, `"directory"`, `"pattern"`, or `"remote"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedAsset {
    /// Asset name or path, as resolved by the operator's typed config parser.
    pub name: String,
    /// Asset kind string (`"table"`, `"file"`, `"directory"`, `"pattern"`, or `"remote"`).
    pub kind: String,
}

impl From<arc::spec::OperatorStepAsset> for TypedAsset {
    fn from(asset: arc::spec::OperatorStepAsset) -> Self {
        Self {
            name: asset.name,
            kind: asset.kind,
        }
    }
}

/// What a kept `op:` operator step carries beyond its step name: its operator
/// ref (`name@ver`), `with:` JSON block, resolved typed reads/produces assets,
/// optional one-line step description, and any explicit secret bindings staged
/// by the operator form to record after Save writes `arcform.yaml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorStep {
    /// Operator reference written on record (for example `"parquet_export@1"`).
    pub op_ref: String,
    /// Candidate `with:` mapping passed to `arc operator record --with`.
    pub with: serde_json::Value,
    /// Typed assets this step reads (tables, files, directories, patterns, remotes).
    pub reads: Vec<TypedAsset>,
    /// Typed assets this step produces; empty for write-nothing operators
    /// (such as `finetype_validate` or `ducklake_publish`).
    pub produces: Vec<TypedAsset>,
    /// Optional one-line step description (`--description`).
    pub description: Option<String>,
    /// Explicit local-secrets bindings chosen in the operator form, keyed by
    /// `with:` property name, persisted to `credentials.json` only after
    /// `arc operator record` succeeds.
    pub secret_picks: std::collections::BTreeMap<String, crate::secrets_picker::SecretPick>,
}

/// What a kept `join-tables` step with inline key cleaning carries beyond its
/// `StepRequest` and SQL statement: the commit configuration recorded at Save
/// plus optional DuckDB prelude SQL creating temporary cleaned source tables so
/// previews work cleanly before Save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptJoinStep {
    /// Join commit configuration passed to [`crate::join_sync::record_grid_join_with_cleaning`].
    pub config: crate::join_sync::JoinCommitConfig,
    /// Optional DuckDB setup SQL creating temporary cleaned tables referenced by
    /// [`TypedStep::statement`] before Save materialises permanent clean steps.
    pub setup_sql: Option<String>,
}

/// **A statement kept from the palette and not yet saved**: a step of the
/// Protocol that no file records, with the tables it reads and, once counted,
/// the rows its table holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedStep {
    /// The step's name, which is also the table it makes (except for a check or operator step).
    pub name: String,
    /// The statement, as typed.
    pub statement: String,
    /// The tables the statement reads, in the order it names them.
    pub reads: Vec<String>,
    /// The rows of its table, once a count has come back.
    pub rows: Option<u64>,
    /// What arc is asked to record, for a step an operation made;
    /// [`Self::statement`] is then the model arc writes for it, and Save
    /// records the request and not the text.
    pub operation: Option<crate::operation::StepRequest>,
    /// Present for a kept `check:` step: Save writes its SQL file and appends
    /// the `check:` step to `arcform.yaml` through arc.
    pub check: Option<CheckStep>,
    /// Present for a kept `patch-rows` step built from inline grid editing:
    /// Save writes its Parquet file under `patches/`, records its `read-file`
    /// step, and then records the `patch-rows` step through arc.
    pub patch: Option<PatchStep>,
    /// Present for a kept `op:` operator step: Save records it through
    /// `arc operator record` without executing a live DuckDB preview.
    pub operator: Option<OperatorStep>,
    /// Present for a kept `join-tables` step that carries inline key-cleaning
    /// rules: previews run `setup_sql` ahead of `statement`, and Save records
    /// its pre-join clean step(s) and join step via
    /// [`crate::join_sync::record_grid_join_with_cleaning`].
    pub join_config: Option<KeptJoinStep>,
    /// Present for a kept `command:` step: the draft the command form made,
    /// which says what the step reads and produces. Save appends it to the
    /// Protocol file through [`crate::manifest_edit::write`]. A command is not
    /// run for a preview: the Protocol's run makes what it produces.
    pub command: Option<crate::command_form::CommandDraft>,
    /// DuckDB extensions declared for this step (from `DraftModel.extensions`
    /// when kept from an operation draft).
    pub extensions: Vec<String>,
    /// Where a step that writes a file writes it, with the saved credential
    /// set picked for it in the Destination modal: Save declares that set in
    /// the Protocol file and names it on the step
    /// ([`crate::sink_secret::ensure_remote_sink_secret_binding`]). `None` for
    /// a step picked with no set, and for one that writes no file.
    pub destination: Option<crate::destination_picker::ChosenDestination>,
}

impl TypedStep {
    /// Whether the step holds no SQL of its own: it runs an operator or a
    /// command, and its `statement` is empty.
    #[must_use]
    pub fn holds_no_sql(&self) -> bool {
        self.operator.is_some() || self.command.is_some()
    }

    /// The step as one of the steps after the load, on the first table it
    /// reads: a SQL step with the statement as its argument, a check step, an
    /// operator step, a command step, or, for a step an operation made, that
    /// operation's generated step with arc's model as its argument.
    #[must_use]
    pub fn as_generated(&self) -> GeneratedStep {
        if let Some(command) = &self.command {
            return crate::generated::command_step(&self.name, command.command.trim());
        }
        let effect = if let Some(check) = &self.check {
            StepEffect::Check {
                risk: check.risk.clone(),
                severity: check.severity,
            }
        } else if let Some(op) = &self.operator {
            StepEffect::Operator {
                op_ref: op.op_ref.clone(),
                produces_table: op
                    .produces
                    .iter()
                    .find(|a| a.kind.eq_ignore_ascii_case("table"))
                    .map(|a| a.name.clone()),
            }
        } else if let Some(request) = &self.operation {
            StepEffect::Generated(request.long_name.clone())
        } else {
            StepEffect::Sql
        };
        let (reads, argument) = if let Some(op) = &self.operator {
            let table_reads: Vec<String> = op
                .reads
                .iter()
                .filter(|a| a.kind.eq_ignore_ascii_case("table"))
                .map(|a| a.name.clone())
                .collect();
            (table_reads, op.op_ref.clone())
        } else if let Some(patch) = &self.patch {
            // Before Save, the patch file's `read-file` step is not yet in the
            // manifest, so preview runs `setup_sql` ahead of arc's model and the
            // unsaved step lists its base table in `reads`.
            let on = self.reads.first().cloned().unwrap_or_default();
            (
                if on.is_empty() { Vec::new() } else { vec![on] },
                format!("{}\n{}", patch.setup_sql, self.statement),
            )
        } else if let Some(join) = &self.join_config {
            // Before Save, pre-join clean steps are not yet recorded in the
            // manifest, so preview prepends `setup_sql` ahead of the cleaned
            // join statement (`kept_cleaned_grid_join_previews_before_save`).
            let arg = match join.setup_sql.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(setup) => format!("{setup}\n{}", self.statement),
                None => self.statement.clone(),
            };
            (self.reads.clone(), arg)
        } else {
            (self.reads.clone(), self.statement.clone())
        };
        let on = reads.first().cloned().unwrap_or_default();
        GeneratedStep {
            name: self.name.clone(),
            effect,
            on,
            reads,
            argument,
            extensions: self.extensions.clone(),
        }
    }
}

/// The tables `request` reads, each once in any case: the one it is on, then
/// the others in the order it names them, plus any table referenced by
/// `manage-ddl` (`source` for `create_view`, `target` for `alter_table`,
/// `truncate_table`, `create_index`, `drop_index`, and non-`if_exists`
/// `drop_table`/`drop_view`).
#[must_use]
pub fn tables_read(request: &crate::operation::StepRequest) -> Vec<String> {
    let mut tables: Vec<String> = Vec::new();
    let read = request
        .on
        .iter()
        .chain(request.reads.iter().map(|(_, table)| table));
    for table in read {
        if !tables.iter().any(|t| t.eq_ignore_ascii_case(table)) {
            tables.push(table.clone());
        }
    }
    if request.long_name == "manage-ddl" {
        let arg = |key: &str| {
            request
                .args
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim())
                .filter(|v| !v.is_empty())
        };
        if let Some(table) = crate::generated::manage_ddl_referenced_table(arg, |key| {
            arg(key).is_some_and(|v| v.eq_ignore_ascii_case("true"))
        }) {
            if !tables.iter().any(|t| t.eq_ignore_ascii_case(table)) {
                tables.push(table.to_string());
            }
        }
    }
    tables
}

/// **The model the lineage graph is handed for a SQL step**: a `CREATE` of the
/// step's table from each table it reads, `SELECT 1` when its reads are empty. The
/// graph's parser reads this rather than the statement, so the step's node
/// does not depend on that parser reading DuckDB's own syntax, such as a
/// statement that opens with `FROM`
/// (`a_from_first_statement_still_makes_a_node` in `tests/typed_sql_nodes.rs`).
pub(crate) fn lineage_model(step: &TypedStep) -> String {
    if step.patch.is_some() {
        let on = step.reads.first().cloned().into_iter().collect::<Vec<_>>();
        return lineage_model_of(&step.name, &on);
    }
    lineage_model_of(&step.name, &step.reads)
}

/// [`lineage_model`] for the step `name` reading `reads`.
pub(crate) fn lineage_model_of(name: &str, reads: &[String]) -> String {
    let quoted = |n: &str| format!("\"{}\"", n.replace('"', "\"\""));
    let from = if reads.is_empty() {
        "1".to_string()
    } else {
        let tables: Vec<String> = reads.iter().map(|r| quoted(r)).collect();
        format!("* FROM {}", tables.join(", "))
    };
    format!("CREATE OR REPLACE TABLE {} AS SELECT {from}", quoted(name))
}

/// How long the text must rest after an edit before it is read: short, since a
/// read runs on data already loaded and the next edit stops it. A key each
/// 180 ms or so is read at nearly every edit, and a faster burst mostly at its
/// end. A shorter pause starts many more reads in a burst, for a wait a few
/// tens of milliseconds shorter.
pub const TYPED_PAUSE: Duration = Duration::from_millis(100);

/// How long the text must rest after an edit before its refusal is said. Most
/// prefixes of a statement do not parse, so a refusal said as soon as it is
/// read would come and go under the hands of someone still typing.
pub const REFUSAL_PAUSE: Duration = Duration::from_millis(300);

/// What a typed statement is read against: the data file, the table it loads
/// as, and the steps the statement may read, in order.
#[derive(Clone, Debug)]
pub struct TypedSource {
    /// The data file the load reads.
    pub data: PathBuf,
    /// The reader the data file loads with.
    pub reader: FileReader,
    /// The table the load makes.
    pub root_table: String,
    /// The steps the statement may read, in order. A read runs those of
    /// them the statement reads, and the steps those read, and no other
    /// ([`crate::generated::preview_chain_reading`]).
    pub steps: Vec<GeneratedStep>,
    /// The order the grid has applied and not recorded, which a filter of the
    /// root table is paged under, as the grid shows its `where` with it.
    pub order: Option<String>,
    /// The program arc runs as, when there is one to ask.
    pub runner: Option<Runner>,
    /// How the applied grid shows each column, so a page read here agrees with its header.
    pub shown: crate::data_grid::Shown,
    /// The casts the window's session reads the file through, each a column and the SQL that
    /// casts it. A read here makes the root table through the same casts, so a condition reads
    /// `share` as the fraction the applied grid's `where` reads, not the file's `45%`.
    pub casts: Vec<(String, String)>,
    /// Tables no step makes, each a Parquet file loaded beside the data file
    /// under the table's name by a read that names it: the other tables of
    /// the model the grid's table belongs to, read from their grid copies.
    pub file_roots: Vec<(String, PathBuf)>,
    /// DuckDB extensions declared on the load step, if any.
    pub load_extensions: Vec<String>,
    /// Manifest extension pins, trust flag, edition, and install coordinator
    /// governing pre-lock extension loading and Studio auto-install.
    pub extensions: PreviewExtensionConfig,
}

impl TypedSource {
    /// Collect deduplicated [`PreviewExtensionRequest`] entries for `chain`
    /// plus any `extra_declared` extensions (such as `DraftModel.extensions`)
    /// and `extra_sql` `LOAD` fallbacks, resolving manifest pins and adding
    /// `"json"` when non-empty over a JSON source.
    #[must_use]
    pub fn extensions_for_chain(
        &self,
        chain: &[(String, PreviewOp)],
        extra_declared: &[String],
        extra_sql: Option<&str>,
    ) -> Vec<PreviewExtensionRequest> {
        let mut declared = declared_extensions_for_chain(&self.load_extensions, &self.steps, chain);
        declared.extend(extra_declared.iter().cloned());
        collect_preview_extensions(
            declared,
            chain,
            extra_sql,
            Some(self.reader),
            &self.extensions.pins,
        )
    }

    /// How many steps [`Self::read_over`] puts ahead of a chain to load the file: the casts'
    /// step, where there is one.
    pub(crate) fn load_steps(&self) -> usize {
        usize::from(!self.casts.is_empty())
    }

    /// [`Self::shown`] for the columns of `batches`, each taken from the loaded column
    /// `sources` names for it.
    pub(crate) fn shown_by(
        &self,
        sources: &brightfield_engine::ColumnSources,
        batches: &[brightfield_engine::RecordBatch],
    ) -> crate::data_grid::Shown {
        crate::data_grid::shown_by_source(&self.shown, sources, batches)
    }

    /// Context passed to [`crate::extensions_ensure::ExtensionEnsureCoordinator`]
    /// when a preview encounters missing DuckDB extensions.
    #[must_use]
    pub fn ensure_context(&self) -> EnsureContext<'_> {
        EnsureContext {
            runner: self.runner.as_ref(),
            protocol_dir: self.protocol_dir(),
            protocol_trusted: self.extensions.protocol_trusted,
            edition: self.extensions.edition,
        }
    }
    /// The Protocol folder relative step paths resolve against: the parent of
    /// `.grid/` when `data` is an own-files grid copy, else `data.parent()`.
    #[must_use]
    pub fn protocol_dir(&self) -> Option<&std::path::Path> {
        let parent = self.data.parent()?;
        if parent
            .file_name()
            .is_some_and(|name| name == crate::model_inspector::GRID_DIR)
        {
            parent.parent().or(Some(parent))
        } else {
            Some(parent)
        }
    }
    /// The table the file loads as and the steps after it, for a read of `chain` over the root
    /// table as the session reads it: with no casts, the root table and `chain`; with casts, the
    /// file loads under a name of its own, the session's raw rows' name unless the root table or
    /// a step of `chain` already has it, and the root table is made from it, cast, as the first
    /// step.
    pub(crate) fn read_over(
        &self,
        chain: Vec<(String, PreviewOp)>,
    ) -> (String, Vec<(String, PreviewOp)>) {
        if self.casts.is_empty() {
            return (self.root_table.clone(), chain);
        }
        let taken = |name: &str| {
            name.eq_ignore_ascii_case(&self.root_table)
                || chain
                    .iter()
                    .any(|(step, _)| step.eq_ignore_ascii_case(name))
        };
        let mut rows = crate::data_file::ROWS.to_string();
        let mut n = 2;
        while taken(&rows) {
            rows = format!("{}_{n}", crate::data_file::ROWS);
            n += 1;
        }
        let mut cast = vec![(
            self.root_table.clone(),
            PreviewOp::Statement(crate::flat_cast::cast_select_from(&self.casts, &rows)),
        )];
        cast.extend(chain);
        (rows, cast)
    }

    /// The steps a read of `tables` is read after, in order: of [`Self::steps`], those that make
    /// one of `tables`, and the steps those read. A file-reading step's relative path is read
    /// against [`Self::protocol_dir`], which is the Protocol's folder (stepping out of `.grid/`
    /// for an own-files Protocol). Each of [`Self::file_roots`] that `tables` or one of those
    /// steps reads is loaded ahead of them.
    pub(crate) fn chain_reading(&self, tables: &[String]) -> Vec<(String, PreviewOp)> {
        let chain = match self.protocol_dir() {
            Some(dir) => crate::generated::preview_chain_reading_in(
                dir,
                &self.root_table,
                &self.steps,
                tables,
            ),
            None => crate::generated::preview_chain_reading(&self.root_table, &self.steps, tables),
        };
        crate::generated::with_file_roots(
            &self.root_table,
            &self.steps,
            chain,
            tables,
            &self.file_roots,
        )
    }

    /// The steps that produce a specific displayed table or step `table`
    /// without pulling later mutating DDL steps, for profiling the table or
    /// step already shown on screen.
    pub(crate) fn chain_for_display(&self, table: &str) -> Vec<(String, PreviewOp)> {
        let chain = crate::generated::preview_chain_for_display(
            self.protocol_dir(),
            &self.root_table,
            &self.steps,
            table,
        );
        crate::generated::with_file_roots(
            &self.root_table,
            &self.steps,
            chain,
            &[table.to_string()],
            &self.file_roots,
        )
    }

    /// The steps ending at the exact step named `step_name`, for profiling a
    /// displayed step already resolved by [`crate::generated::find_step_for_label`].
    pub(crate) fn chain_for_exact_step(&self, step_name: &str) -> Vec<(String, PreviewOp)> {
        let chain = crate::generated::preview_chain_for_exact_step(
            self.protocol_dir(),
            &self.root_table,
            &self.steps,
            step_name,
        );
        crate::generated::with_file_roots(
            &self.root_table,
            &self.steps,
            chain,
            &[step_name.to_string()],
            &self.file_roots,
        )
    }

    /// The columns the casts keep each cast column's text under, which the applied grid hides.
    pub(crate) fn raw_columns(&self) -> std::collections::BTreeSet<String> {
        self.casts
            .iter()
            .map(|(column, _)| crate::flat_cast::raw_name(column))
            .collect()
    }
}

/// What a read of a typed statement found.
#[derive(Clone, Debug)]
pub struct TypedAnswer {
    /// The text that was read.
    pub text: String,
    /// The statement's first page of rows.
    pub page: GridPage,
    /// The tables it reads and the column it turns on.
    pub reading: StatementReading,
    /// What arc makes of it: [`Recognised::Other`] when arc could not say.
    pub recognised: Recognised,
    /// The rows of the root table the condition keeps, counted on their own,
    /// when arc reads the statement as a filter of the root table.
    pub filter_rows: Option<u64>,
    /// The first page of those rows, read as the applied grid reads them:
    /// under [`TypedSource::order`] when an order is pending, else in the
    /// unordered window's order. `None` when the statement is not a filter of
    /// the root table, or when this read was refused.
    pub filter_page: Option<GridPage>,
    /// Why [`Self::filter_page`] was refused, when it was: too large, too slow,
    /// or an order DuckDB cannot read. The grid then keeps the applied view's
    /// rows, and the row under the statement says so.
    pub filter_refused: Option<String>,
    /// The profile of every row the statement returns, which the grid's
    /// statistics row draws: read after the page, so it lands after it.
    pub profile: TypedProfile,
}

/// **The profile of a typed statement's rows**, which the grid's statistics
/// row is drawn from while the statement is previewed.
#[derive(Clone, Debug, PartialEq)]
pub enum TypedProfile {
    /// The rows are being profiled.
    Reading,
    /// Each column of the statement's rows, in the statement's order: what
    /// the grid's band reads of it, and the profile that was read from. Then,
    /// for each column taken from one of the loaded table's, under its own
    /// lowercase name, the name of that one.
    Read(
        Arc<[ColumnFacts]>,
        Arc<[brightfield_engine::ColumnProfile]>,
        Arc<brightfield_engine::ColumnSources>,
    ),
    /// Why the rows could not be profiled, in DuckDB's or the preview's words.
    Failed(String),
    /// The profile was stopped by an edit before it landed: nothing failed,
    /// and coming back to the text profiles the rows again.
    Stopped,
}

impl TypedProfile {
    /// Whether `self` and `other` are the same profile: the same columns read
    /// (one read, so one allocation), both still reading, or the same reason.
    /// Compared without the figures, so a `NaN` moment does not make a
    /// profile differ from itself.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Read(a, ..), Self::Read(b, ..)) => Arc::ptr_eq(a, b),
            (Self::Reading, Self::Reading) | (Self::Stopped, Self::Stopped) => true,
            (Self::Failed(a), Self::Failed(b)) => a == b,
            _ => false,
        }
    }
}

/// What a worker sends back: the answer, or the text and why it was refused.
type TypedResult = Result<TypedAnswer, (String, String)>;

/// What a worker sends, in order: the read's result, then, when the read
/// answered, the profile of the statement's rows.
enum Landed {
    /// Boxed: an answer carries two pages, and a profile message none.
    Read(Box<TypedResult>),
    Profile(TypedProfile),
}

/// The table a statement's rows are made as, and the read that makes it: what
/// the worker profiles once the page has been sent.
struct ProfileOf {
    root: String,
    chain: Vec<(String, PreviewOp)>,
    table: String,
}

/// **The connection a reader's reads share**, which holds the data file
/// loaded and the steps a statement reads made, from the first read until the
/// form closes: the root table and the steps it was opened over, and the
/// connection, or why it could not be opened.
pub(crate) struct Warm {
    root: String,
    upstream: Vec<(String, PreviewOp)>,
    extensions: Vec<PreviewExtensionRequest>,
    preview: Result<WarmPreview, PreviewRefusal>,
}

/// Where a reader keeps its [`Warm`] connection, shared with its workers. A
/// worker takes it inside the preview gate, so one read uses it at a time.
pub(crate) type WarmSlot = Arc<Mutex<Option<Warm>>>;

pub(crate) struct WarmAsk<'a> {
    pub(crate) hooks: &'a PreviewHooks,
    pub(crate) slot: &'a WarmSlot,
    pub(crate) source: &'a TypedSource,
    pub(crate) root: &'a str,
    pub(crate) upstream: &'a [(String, PreviewOp)],
    pub(crate) required_extensions: &'a [PreviewExtensionRequest],
    pub(crate) over: &'a PreviewStop,
    pub(crate) stop: &'a PreviewStop,
    pub(crate) only_if_empty: bool,
    /// The largest data file the connection is opened over, in bytes.
    pub(crate) file_limit: u64,
}

/// **Run `read` on the warm connection over `ask.root` and `ask.upstream`**,
/// opening it first inside `ask.hooks`'s preview gate when `ask.slot` holds
/// none over them. When `WarmPreview::open_stoppable` reports missing
/// extensions, both `ask.slot` and the preview gate are released while
/// `arc extensions ensure` runs, then re-acquired for a single retry. An open
/// refused for any reason other than `stop` or a refusal from `ensure` is kept,
/// so each read of the same tables answers with it at once.
pub(crate) fn on_warm<T>(
    ask: &WarmAsk<'_>,
    mut read: impl FnMut(&mut WarmPreview) -> Result<T, PreviewRefusal>,
) -> Result<T, PreviewRefusal> {
    let is_stopped = || ask.over.is_stopped() || ask.stop.is_stopped();
    // A read the text has moved past leaves the connection, and the tables a
    // newer read made on it, as they are.
    if is_stopped() {
        return Err(PreviewRefusal::Superseded);
    }
    let ctx = ask.source.ensure_context();
    check_edition_allows_requests(ctx.edition, ask.required_extensions)?;
    let preview_exts = PreviewExtensions {
        requests: ask.required_extensions,
        vetted: vetted_policy(),
        mode: preview_mode(ctx.edition),
    };

    enum Attempt<T> {
        Done(Result<T, PreviewRefusal>),
        NeedsEnsure(Vec<String>),
    }

    let try_once =
        |allow_ensure: bool,
         read: &mut dyn FnMut(&mut WarmPreview) -> Result<T, PreviewRefusal>| {
            ask.hooks.read_inside_until(is_stopped, || {
                let mut held = ask.slot.lock().unwrap_or_else(PoisonError::into_inner);
                if ask.only_if_empty && held.is_some() {
                    return Attempt::Done(Err(PreviewRefusal::Superseded));
                }
                let fits = held.as_ref().is_some_and(|warm| {
                    warm.root == ask.root
                        && warm.upstream == ask.upstream
                        && match &warm.preview {
                            Ok(preview) => preview.has_extensions(ask.required_extensions),
                            Err(_) => warm.extensions == ask.required_extensions,
                        }
                });
                if !fits {
                    // The old connection's memory goes before the new one loads.
                    *held = None;
                    let preview = WarmPreview::open_stoppable(
                        &ask.source.data,
                        ask.source.reader,
                        ask.root,
                        ask.upstream,
                        ask.file_limit,
                        ask.stop,
                        preview_exts,
                    );
                    match preview {
                        Err(PreviewRefusal::ExtensionsMissing(missing)) if allow_ensure => {
                            return Attempt::NeedsEnsure(missing);
                        }
                        Err(
                            why @ (PreviewRefusal::Superseded
                            | PreviewRefusal::ExtensionsMissing(_)
                            | PreviewRefusal::ExtensionRefused(_)),
                        ) => {
                            // Leave superseded and transient extension refusals
                            // out of the warm slot so later reads retry after
                            // the analyst runs `arc upgrade` or reconnects.
                            return Attempt::Done(Err(why));
                        }
                        other => {
                            *held = Some(Warm {
                                root: ask.root.to_owned(),
                                upstream: ask.upstream.to_vec(),
                                extensions: ask.required_extensions.to_vec(),
                                preview: other,
                            });
                        }
                    }
                }
                let answer = match held.as_mut().map(|warm| &mut warm.preview) {
                    Some(Ok(preview)) => read(preview),
                    Some(Err(why)) => Err(why.clone()),
                    None => unreachable!("the slot was filled above"),
                };
                Attempt::Done(answer)
            })
        };

    match try_once(true, &mut read) {
        None => Err(PreviewRefusal::Superseded),
        Some(Attempt::Done(res)) => res,
        Some(Attempt::NeedsEnsure(missing)) => {
            if is_stopped() {
                return Err(PreviewRefusal::Superseded);
            }
            match ask.source.extensions.coordinator.ensure_extensions(
                &ctx,
                &missing,
                ask.stop,
                &mut |_| {},
            ) {
                Ok(()) => {
                    if is_stopped() {
                        return Err(PreviewRefusal::Superseded);
                    }
                    match try_once(false, &mut read) {
                        None => Err(PreviewRefusal::Superseded),
                        Some(Attempt::Done(res)) => res,
                        Some(Attempt::NeedsEnsure(_)) => {
                            unreachable!("second attempt disables ensure")
                        }
                    }
                }
                Err(EnsureError::Cancelled) => Err(PreviewRefusal::Superseded),
                Err(EnsureError::Refused { message, .. }) => {
                    Err(PreviewRefusal::ExtensionRefused(message))
                }
            }
        }
    }
}

/// Steps of a previewed chain, each a table's name and what makes it.
type Chain = [(String, PreviewOp)];

/// `chain` split into the steps the warm connection opens over and the last
/// `extra` steps, which each read makes on it.
fn split_chain(chain: &Chain, extra: usize) -> (&Chain, &Chain) {
    chain.split_at(chain.len().saturating_sub(extra))
}

/// A wake shared by the reader and each worker it starts.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// **The reads of the text typed on the query line.** One read is under way
/// at a time; a read started while another is under way stops the older one
/// and waits behind the preview gate until it has let go.
pub struct TypedReads {
    source: TypedSource,
    pause: Duration,
    wake: Wake,
    hooks: PreviewHooks,
    text: String,
    edited: Option<Instant>,
    in_flight: Option<(String, PreviewStop, Receiver<Landed>)>,
    /// The profile of the shown answer's rows, while the worker that read
    /// them profiles them. Stopped by an edit as a read is, though not
    /// counted as a read the text moved past.
    profiling: Option<(PreviewStop, Receiver<Landed>)>,
    /// While on, a worker waits before it profiles, until it is let go or
    /// stopped: what a test holds a profile under way with.
    profiles_held: Arc<AtomicBool>,
    shown: Option<TypedAnswer>,
    refused: Option<(String, String)>,
    /// Whether the text as it stands was read because the author asked
    /// ([`Self::ask`]), so its refusal is said without waiting.
    asked: bool,
    /// Whether the shown rows are an earlier statement's, a refusal having been
    /// said since they were read ([`Self::faded`]).
    stale: bool,
    started: usize,
    superseded: usize,
    /// The connection the reads share, dropped with the reader.
    warm: WarmSlot,
    /// Stopped when the reader is dropped: it ends a load [`Self::warm_up`]
    /// started.
    over: PreviewStop,
    /// Each worker started and not yet seen to finish, so dropping the reader
    /// can wait for them after stopping active reads.
    workers: Vec<std::thread::JoinHandle<()>>,
    /// What the names offered as the text is typed are worked out from.
    names: names::Names,
    /// The part of the statement at the cursor, and its reads.
    parts: part::Parts,
}

impl TypedReads {
    /// A reader of statements against `source` that reads once the text has
    /// rested for `pause`, calling `wake` from the worker when an answer is
    /// ready.
    pub fn new(
        source: TypedSource,
        pause: Duration,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            source,
            pause,
            wake: Arc::new(wake),
            hooks: PreviewHooks::default(),
            text: String::new(),
            edited: None,
            in_flight: None,
            profiling: None,
            profiles_held: Arc::default(),
            shown: None,
            refused: None,
            asked: false,
            stale: false,
            started: 0,
            superseded: 0,
            warm: WarmSlot::default(),
            over: PreviewStop::default(),
            workers: Vec::new(),
            names: names::Names::default(),
            parts: part::Parts::default(),
        }
    }

    /// **Load the data file now**, on a worker behind the preview gate, so the
    /// first statement over the root table reads it loaded: what the window
    /// does as the form opens. A statement that reads a step's table loads
    /// again with that step's chain.
    pub fn warm_up(&mut self) {
        self.open_parser();
        let (source, hooks, slot, over) = (
            self.source.clone(),
            self.hooks.clone(),
            Arc::clone(&self.warm),
            self.over.clone(),
        );
        self.workers.retain(|worker| !worker.is_finished());
        let worker = crate::window::spawn_worker("typed-sql-warm", move || {
            if over.is_stopped() {
                return;
            }
            let (root, upstream) =
                source.read_over(source.chain_reading(std::slice::from_ref(&source.root_table)));
            let exts = source.extensions_for_chain(&upstream, &[], None);
            // A read that went in first has opened the connection it needs,
            // which this one would only replace (`only_if_empty: true`).
            let _ = on_warm(
                &WarmAsk {
                    hooks: &hooks,
                    slot: &slot,
                    source: &source,
                    root: &root,
                    upstream: &upstream,
                    required_extensions: &exts,
                    over: &over,
                    stop: &over,
                    only_if_empty: true,
                    file_limit: PREVIEW_FILE_LIMIT_BYTES,
                },
                |_| Ok(()),
            );
        });
        self.workers.push(worker);
    }

    /// This reader with its workers behind `hooks`: the gate they read inside
    /// and the switch that holds them before they read.
    #[must_use]
    pub(crate) fn with_hooks(mut self, hooks: PreviewHooks) -> Self {
        self.hooks = hooks;
        self
    }

    /// Note that the text is now `text`, edited at `now`. Nothing is read,
    /// and a read under way of other text is stopped, even when the text
    /// returns to one already answered
    /// (`an_edit_back_to_answered_text_stops_the_read_in_between` in
    /// `tests/typed_sql_palette.rs`).
    pub fn edit(&mut self, text: &str, now: Instant) {
        if text != self.text {
            text.clone_into(&mut self.text);
            self.asked = false;
            self.stop_profiling();
            self.stop_part_of_other_text();
            self.profile_again();
            // Back at the statement the rows are of, they are its answer.
            self.stale &= self.current().is_none();
            self.unfade_part_on_return();
            if self
                .in_flight
                .as_ref()
                .is_some_and(|(t, _, _)| *t != self.text)
            {
                if let Some((_, stop, _)) = self.in_flight.take() {
                    stop.stop();
                    self.superseded += 1;
                }
            }
        }
        self.edited = Some(now);
    }

    /// Start a read of the text once `pause` has passed since the last edit,
    /// when it has no answer and is not being read.
    pub fn tick(&mut self, now: Instant) {
        if self
            .edited
            .is_some_and(|edited| now.saturating_duration_since(edited) >= self.pause)
        {
            self.read_now();
        }
        self.tick_part(now);
    }

    /// How long until the pause since the last edit is over, when the text is
    /// waiting out that pause for a read `tick` will start: what a frame asks
    /// to be woken after.
    #[must_use]
    pub fn pause_left(&self, now: Instant) -> Option<Duration> {
        let edited = self.edited?;
        if !self.wants_read() && !self.wants_part_read() {
            return None;
        }
        Some(
            self.pause
                .saturating_sub(now.saturating_duration_since(edited)),
        )
    }

    /// Whether the text as it stands has neither an answer nor a refusal, and
    /// is not being read.
    fn wants_read(&self) -> bool {
        let answered = self.shown.as_ref().is_some_and(|a| a.text == self.text)
            || self.refused.as_ref().is_some_and(|(t, _)| *t == self.text);
        let being_read = self
            .in_flight
            .as_ref()
            .is_some_and(|(t, _, _)| *t == self.text);
        !(answered || being_read)
    }

    /// Start a read of the text without waiting out the pause, when it has no
    /// answer and is not being read.
    pub fn read_now(&mut self) {
        if !self.wants_read() {
            return;
        }
        self.stop_profiling();
        self.stop_unwanted_names();
        if let Some((_, stop, _)) = self.in_flight.take() {
            stop.stop();
            self.superseded += 1;
        }
        let stop = PreviewStop::default();
        let (send, answer) = channel();
        let (source, text, hooks, wake) = (
            self.source.clone(),
            self.text.clone(),
            self.hooks.clone(),
            self.wake.clone(),
        );
        let stopped = stop.clone();
        let over = self.over.clone();
        let held = Arc::clone(&self.profiles_held);
        let warm = Arc::clone(&self.warm);
        self.workers.retain(|worker| !worker.is_finished());
        let worker = crate::window::spawn_worker("typed-sql-read", move || {
            let Some((result, profile_of)) =
                read_typed(&hooks, &source, &warm, &text, &over, &stopped)
            else {
                return;
            };
            let _ = send.send(Landed::Read(Box::new(result)));
            wake();
            // The gate is let go between the page and the profile, so another
            // preview read waiting for it may go in between; the gate is not
            // fair, so it is not promised to.
            let Some(of) = profile_of else {
                return;
            };
            if let Some(profile) = profile_rows(&hooks, &source, &warm, &of, &held, &over, &stopped)
            {
                let _ = send.send(Landed::Profile(profile));
                wake();
            }
        });
        self.workers.push(worker);
        self.in_flight = Some((self.text.clone(), stop, answer));
        self.started += 1;
    }

    /// Take a finished read off the worker, if one has finished, and whatever
    /// names are offered from. True when what is shown, said or offered may
    /// have changed.
    pub fn poll(&mut self) -> bool {
        let named = self.poll_names() | self.poll_parts();
        let profiled = self.poll_profile() || named;
        let Some((text, _, answer)) = &self.in_flight else {
            return profiled;
        };
        let result = match answer.try_recv() {
            Ok(Landed::Read(result)) => *result,
            // The worker sends the read's result before any profile.
            Ok(Landed::Profile(_)) => unreachable!("a profile before its read"),
            Err(TryRecvError::Empty) => return profiled,
            Err(TryRecvError::Disconnected) => Err((
                text.clone(),
                "the preview's read stopped without an answer".to_string(),
            )),
        };
        let (_, stop, answer) = self.in_flight.take().expect("a read is under way");
        match result {
            Ok(read) => {
                if read.profile == TypedProfile::Reading {
                    self.profiling = Some((stop, answer));
                }
                let answer = read;
                // `edit` stops the read of any text it leaves, so an answer is
                // to the line's text, and a refusal of earlier text goes: that
                // text is read again when the line comes back to it
                // (`text_refused_before_is_read_again_after_other_text_answers`
                // in `tests/typed_sql_reads.rs`).
                debug_assert_eq!(answer.text, self.text);
                self.refused = None;
                self.stale = false;
                self.shown = Some(answer);
                // A profile quick enough to be sent already is taken now.
                self.poll_profile();
            }
            Err(refused) => self.refused = Some(refused),
        }
        true
    }

    /// Take the profile of the shown answer's rows off the worker, if it has
    /// been sent. True when it was.
    fn poll_profile(&mut self) -> bool {
        let Some((_, answer)) = &self.profiling else {
            return false;
        };
        let profile = match answer.try_recv() {
            Ok(Landed::Profile(profile)) => profile,
            Ok(Landed::Read(_)) => unreachable!("one read per worker"),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                TypedProfile::Failed("the profile's read stopped without an answer".to_string())
            }
        };
        self.profiling = None;
        if let Some(shown) = self.shown.as_mut() {
            shown.profile = profile;
        }
        true
    }

    /// Stop the profile under way. The shown answer says its profile was
    /// stopped, and [`Self::profile_again`] profiles its rows again when the
    /// text comes back to it.
    fn stop_profiling(&mut self) {
        if let Some((stop, _)) = self.profiling.take() {
            stop.stop();
            if let Some(shown) = self.shown.as_mut() {
                if shown.profile == TypedProfile::Reading {
                    shown.profile = TypedProfile::Stopped;
                }
            }
        }
    }

    /// When the text is back to the shown answer's and that answer's profile
    /// was stopped by an edit, profile its rows again on a worker: the page
    /// stands, so only the profile is read.
    fn profile_again(&mut self) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        if shown.text != self.text || shown.profile != TypedProfile::Stopped {
            return;
        }
        shown.profile = TypedProfile::Reading;
        let stop = PreviewStop::default();
        let (send, answer) = channel();
        let (source, text, hooks, wake) = (
            self.source.clone(),
            self.text.clone(),
            self.hooks.clone(),
            self.wake.clone(),
        );
        let stopped = stop.clone();
        let over = self.over.clone();
        let held = Arc::clone(&self.profiles_held);
        let warm = Arc::clone(&self.warm);
        self.workers.retain(|worker| !worker.is_finished());
        let worker = crate::window::spawn_worker("typed-sql-profile", move || {
            if let Some(profile) = profile_rows(
                &hooks,
                &source,
                &warm,
                &profile_of(&source, &text, statement_reading(&text).as_ref()),
                &held,
                &over,
                &stopped,
            ) {
                let _ = send.send(Landed::Profile(profile));
                wake();
            }
        });
        self.workers.push(worker);
        if let Some((old, _)) = self.profiling.replace((stop, answer)) {
            old.stop();
        }
    }

    /// Hold every profile of this reader before it reads while `held`, so a
    /// test can edit while a profile is under way.
    #[doc(hidden)]
    pub fn hold_profiles(&self, held: bool) {
        self.profiles_held.store(held, Ordering::SeqCst);
    }

    /// Stop the profile of the shown answer's rows when nothing will draw it,
    /// so it holds no preview gate. The rows are profiled again when a view
    /// that draws the band asks ([`Self::profile_if_stopped`]), or when an
    /// edit leaves the text and comes back.
    pub(crate) fn stop_unwanted_profile(&mut self) {
        self.stop_profiling();
    }

    /// Profile the shown answer's rows again when their profile was stopped
    /// and the answer is the text's: a view that draws the band wants it.
    pub(crate) fn profile_if_stopped(&mut self) {
        self.profile_again();
    }

    /// Whether the shown answer's rows are being profiled.
    #[must_use]
    pub const fn profiling(&self) -> bool {
        self.profiling.is_some()
    }

    /// The last answer whose rows read, whatever the text is now.
    #[must_use]
    pub fn shown(&self) -> Option<&TypedAnswer> {
        self.shown.as_ref()
    }

    /// [`Self::shown`] when it answers the text as it is now.
    #[must_use]
    pub fn current(&self) -> Option<&TypedAnswer> {
        self.shown.as_ref().filter(|a| a.text == self.text)
    }

    /// DuckDB's reason, when the text as it is now was refused.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        self.refused
            .as_ref()
            .filter(|(text, _)| *text == self.text)
            .map(|(_, reason)| reason.as_str())
    }

    /// Whether the grid draws [`Self::shown`] faded: a refusal has been said
    /// since those rows were read, so they are an earlier statement's. They
    /// stay faded while an edit of refused text is being read, so the grid
    /// does not flicker at each pause of a statement being written, and are
    /// drawn whole again once a text answers or the line returns to theirs.
    #[must_use]
    pub const fn faded(&self) -> bool {
        self.stale
    }

    /// Fade the shown rows once the text's refusal is said
    /// ([`Self::refusal_left`]), so they fade with the reason and not ahead of
    /// it, and the last rows of the part at the cursor by the same rule. True
    /// when either was whole until now.
    pub fn fade_once_said(&mut self, now: Instant) -> bool {
        let fades = !self.stale
            && self.shown.is_some()
            && self.refusal_left(now).is_some_and(|left| left.is_zero());
        self.stale |= fades;
        // The part at the cursor's last rows fade by the same rule.
        self.fade_part_once_said(now) || fades
    }

    /// Read the text now because the author asked for it: started without
    /// waiting out the pause, and its refusal said as soon as it lands.
    pub fn ask(&mut self) {
        self.asked = true;
        self.read_now();
    }

    /// How long until [`Self::refusal`] is said: `None` when the text was not
    /// refused, and zero once the text has rested for [`REFUSAL_PAUSE`] or the
    /// author asked for the read.
    #[must_use]
    pub fn refusal_left(&self, now: Instant) -> Option<Duration> {
        self.refusal()?;
        Some(match self.edited {
            Some(edited) if !self.asked => {
                REFUSAL_PAUSE.saturating_sub(now.saturating_duration_since(edited))
            }
            _ => Duration::ZERO,
        })
    }

    /// Whether a read is under way.
    #[must_use]
    pub const fn reading(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Stop the read under way and drop its answer; the text is not read
    /// again until it is edited or [`Self::read_now`] asks.
    pub fn stop(&mut self) {
        if let Some((_, stop, _)) = self.in_flight.take() {
            stop.stop();
        }
        self.stop_profiling();
        self.stop_part();
        self.edited = None;
    }

    /// Signal active reads and [`Self::warm_up`] to stop without waiting for
    /// them.
    pub(crate) fn stop_all(&mut self) {
        self.over.stop();
        self.stop_names();
        self.stop();
    }

    /// How many reads this reader has started.
    #[must_use]
    pub const fn started(&self) -> usize {
        self.started
    }

    /// How many reads were stopped because the text moved past them.
    #[must_use]
    pub const fn superseded(&self) -> usize {
        self.superseded
    }
}

/// A reader dropped mid-read stops every read under way and waits, with a
/// bound, for its workers to leave DuckDB before the process tears down
/// (`dropping_the_reader_stops_its_read` in `tests/typed_sql_reads.rs`).
impl Drop for TypedReads {
    fn drop(&mut self) {
        self.stop_all();
        if !self.hooks.is_held() {
            crate::data_grid::join_preview_workers(self.workers.drain(..));
        }
    }
}

/// A count of a kept step's rows under way on a worker ([`spawn_row_count`]).
///
/// Dropping it stops the count and waits, with a bound, for its worker to
/// leave DuckDB before the process tears down.
pub struct RowCount {
    answer: Receiver<Result<u64, PreviewRefusal>>,
    stop: PreviewStop,
    hooks: PreviewHooks,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl RowCount {
    /// Take the count if it has arrived without waiting.
    ///
    /// # Errors
    ///
    /// As [`Receiver::try_recv`].
    pub fn try_recv(&self) -> Result<Result<u64, PreviewRefusal>, TryRecvError> {
        self.answer.try_recv()
    }

    /// Wait up to `timeout` for the count to arrive.
    ///
    /// # Errors
    ///
    /// As [`Receiver::recv_timeout`].
    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<Result<u64, PreviewRefusal>, std::sync::mpsc::RecvTimeoutError> {
        self.answer.recv_timeout(timeout)
    }

    /// Signal the worker to stop without waiting for it.
    pub(crate) fn stop(&self) {
        self.stop.stop();
    }
}

impl Drop for RowCount {
    fn drop(&mut self) {
        self.stop.stop();
        if !self.hooks.is_held() {
            crate::data_grid::join_preview_workers(self.worker.take());
        }
    }
}

/// Count the rows of the last step of `chain`, made from `source`'s data
/// file, on a worker, behind the preview gate, calling `wake` once the count
/// is sent.
#[must_use]
pub fn spawn_row_count(
    source: TypedSource,
    chain: Vec<(String, PreviewOp)>,
    wake: impl Fn() + Send + 'static,
) -> RowCount {
    spawn_row_count_behind(source, chain, PreviewHooks::default(), wake)
}

/// [`spawn_row_count`], reading behind `hooks` so it shares the document's
/// preview gate and hold state.
#[must_use]
pub(crate) fn spawn_row_count_behind(
    source: TypedSource,
    chain: Vec<(String, PreviewOp)>,
    hooks: PreviewHooks,
    wake: impl Fn() + Send + 'static,
) -> RowCount {
    let (send, answer) = channel();
    let stop = PreviewStop::default();
    let stopped = stop.clone();
    let worker_hooks = hooks.clone();
    let worker = crate::window::spawn_worker("typed-sql-count", move || {
        if stopped.is_stopped() {
            return;
        }
        let (root, chain) = source.read_over(chain);
        let required = source.extensions_for_chain(&chain, &[], None);
        let ctx = source.ensure_context();
        let Some(count) = run_inside_gate_with_ensure(
            &worker_hooks,
            &source.extensions.coordinator,
            &ctx,
            &required,
            &stopped,
            &mut |_| {},
            |preview_exts| {
                preview_row_count_stoppable(
                    &source.data,
                    source.reader,
                    &root,
                    &chain,
                    PreviewBounds::new(&stopped),
                    preview_exts,
                )
            },
        ) else {
            return;
        };
        let _ = send.send(count);
        wake();
    });
    RowCount {
        answer,
        stop,
        hooks,
        worker: Some(worker),
    }
}

/// The read that makes `text`'s rows as a table of `source`: the steps it
/// reads and theirs, then the statement as a step of its own. `reading` is
/// the statement's parse; a statement DuckDB cannot parse is read after no
/// step.
fn profile_of<E>(
    source: &TypedSource,
    text: &str,
    reading: Result<&StatementReading, E>,
) -> ProfileOf {
    let mut chain = match reading {
        Ok(reading) => source.chain_reading(&reading.tables),
        Err(_) => Vec::new(),
    };
    let table = free_step_name(&source.root_table, &chain);
    chain.push((table.clone(), PreviewOp::Statement(text.to_string())));
    let (root, chain) = source.read_over(chain);
    ProfileOf { root, chain, table }
}

/// **Profile every row a statement returns**, the table `of` makes, on the
/// reader's warm connection under the preview's limits, leaving out the columns
/// the applied grid hides, once `held` is off. `None` when it was stopped.
fn profile_rows(
    hooks: &PreviewHooks,
    source: &TypedSource,
    warm: &WarmSlot,
    of: &ProfileOf,
    held: &AtomicBool,
    over: &PreviewStop,
    stop: &PreviewStop,
) -> Option<TypedProfile> {
    while held.load(Ordering::SeqCst) {
        if over.is_stopped() || stop.is_stopped() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let hidden = source.raw_columns();
    let (upstream, statement) = split_chain(&of.chain, 1);
    let required = source.extensions_for_chain(&of.chain, &[], None);
    match on_warm(
        &WarmAsk {
            hooks,
            slot: warm,
            source,
            root: &of.root,
            upstream,
            required_extensions: &required,
            over,
            stop,
            only_if_empty: false,
            file_limit: PREVIEW_FILE_LIMIT_BYTES,
        },
        |preview| {
            let (_, columns) = preview.chain_profile(statement, &of.table, stop)?;
            let after = &of.chain[source.load_steps()..];
            Ok((columns, preview.column_sources(&source.root_table, after)))
        },
    ) {
        Ok((columns, taken)) => {
            let shown: Arc<[brightfield_engine::ColumnProfile]> = columns
                .into_iter()
                .filter(|column| !hidden.contains(&column.name))
                .collect();
            let pair = crate::dashboard::coordinate_pair(&shown);
            let facts: Arc<[crate::one_step::ColumnFacts]> = shown
                .iter()
                .enumerate()
                .map(|(i, col)| {
                    let mut fact = crate::one_step::facts_of_column(col);
                    if pair.is_some_and(|(lon, lat, _)| lon == i || lat == i) {
                        fact.coordinate = true;
                    }
                    fact
                })
                .collect();
            Some(TypedProfile::Read(facts, shown, Arc::new(taken)))
        }
        Err(PreviewRefusal::Superseded) => None,
        Err(refusal) => Some(TypedProfile::Failed(refusal.to_string())),
    }
}

/// One read of `text` against `source`: its reading, its page, arc's
/// reading, and the filter's count, checking `stop` between them, with what
/// the worker profiles once the answer is sent when the page read. `None`
/// when it was stopped.
///
/// The statement is parsed first, here on the worker, so its page is read
/// after only the steps it reads and theirs. A statement DuckDB cannot parse
/// is refused in DuckDB's words there, before the warm connection is asked for
/// (`text_that_does_not_parse_leaves_the_loaded_steps_as_they_are` in
/// `tests/typed_sql_reads.rs`).
fn read_typed(
    hooks: &PreviewHooks,
    source: &TypedSource,
    warm: &WarmSlot,
    text: &str,
    over: &PreviewStop,
    stop: &PreviewStop,
) -> Option<(TypedResult, Option<ProfileOf>)> {
    let parsed = statement_reading(text);
    if over.is_stopped() || stop.is_stopped() {
        return None;
    }
    // Text that does not parse reads no table, so the connection made for the
    // steps the statement reads is left for the text that parses next.
    if parsed.is_err() {
        if let Err(why) = brightfield_engine::read_only_statement(text) {
            let why = PreviewRefusal::Engine(why).to_string();
            return Some((Err((text.to_string(), why)), None));
        }
    }
    let of = profile_of(source, text, parsed.as_ref());
    let (upstream, statement) = split_chain(&of.chain, 1);
    let required = source.extensions_for_chain(&of.chain, &[], Some(text));
    let page = match on_warm(
        &WarmAsk {
            hooks,
            slot: warm,
            source,
            root: &of.root,
            upstream,
            required_extensions: &required,
            over,
            stop,
            only_if_empty: false,
            file_limit: PREVIEW_FILE_LIMIT_BYTES,
        },
        |preview| {
            let batches = preview.chain_page(statement, PREVIEW_ROWS, stop)?;
            let after = &of.chain[source.load_steps()..];
            Ok((batches, preview.column_sources(&source.root_table, after)))
        },
    ) {
        Ok((batches, sources)) => {
            let shown = source.shown_by(&sources, &batches);
            crate::data_grid::page_of_hiding(&batches, &shown, &source.raw_columns())
        }
        Err(PreviewRefusal::Superseded) => return None,
        Err(refusal) => return Some((Err((text.to_string(), refusal.to_string())), None)),
    };
    if over.is_stopped() || stop.is_stopped() {
        return None;
    }
    let reading = parsed.unwrap_or_default();
    let recognised = recognise_until(text, RECOGNISE_DEADLINE, || {
        over.is_stopped() || stop.is_stopped()
    })
    .unwrap_or(Recognised::Other);
    if over.is_stopped() || stop.is_stopped() {
        return None;
    }
    let (filter_rows, filter_page, filter_refused) = match &recognised {
        Recognised::FilterRows { on, condition } if on.eq_ignore_ascii_case(&source.root_table) => {
            // Named apart from the statement's own step, so the warm
            // connection keeps the statement's table beside the filter's for
            // the profile to read.
            let mut filter = vec![(
                free_step_name(&source.root_table, &of.chain),
                PreviewOp::Where(condition.clone()),
            )];
            let (root, counted) = source.read_over(filter.clone());
            let (upstream, steps) = split_chain(&counted, 1);
            let filter_exts = source.extensions_for_chain(&counted, &[], None);
            let rows = match on_warm(
                &WarmAsk {
                    hooks,
                    slot: warm,
                    source,
                    root: &root,
                    upstream,
                    required_extensions: &filter_exts,
                    over,
                    stop,
                    only_if_empty: false,
                    file_limit: PREVIEW_FILE_LIMIT_BYTES,
                },
                |preview| preview.chain_row_count(steps, stop),
            ) {
                Ok(rows) => Some(rows),
                Err(PreviewRefusal::Superseded) => return None,
                Err(_) => None,
            };
            // The page is in the order the applied grid shows the same rows
            // in: the pending order when there is one, the order a run stored
            // its table in, and `ORDER BY ALL` for a data file.
            // A condition with a star keeps `ORDER BY ALL` there and here.
            if source.order.is_none()
                && crate::node_rows::is_run_copy(&source.data)
                && !brightfield_engine::condition_has_star(condition)
            {
                filter[0].1 =
                    PreviewOp::Statement(stored_order_filter(&source.root_table, condition));
            }
            if let Some(order) = &source.order {
                let taken: Vec<_> = of.chain.iter().chain(&filter).cloned().collect();
                filter.push((
                    free_step_name(&source.root_table, &taken),
                    PreviewOp::OrderBy(order.clone()),
                ));
            }
            let ordered = filter.len();
            let (root, filter) = source.read_over(filter);
            let (upstream, steps) = split_chain(&filter, ordered);
            let filter_page_exts = source.extensions_for_chain(&filter, &[], None);
            let (page, refused) = match on_warm(
                &WarmAsk {
                    hooks,
                    slot: warm,
                    source,
                    root: &root,
                    upstream,
                    required_extensions: &filter_page_exts,
                    over,
                    stop,
                    only_if_empty: false,
                    file_limit: PREVIEW_FILE_LIMIT_BYTES,
                },
                |preview| preview.chain_page(steps, PREVIEW_ROWS, stop),
            ) {
                Ok(batches) => (
                    Some(crate::data_grid::page_of_hiding(
                        &batches,
                        &source.shown,
                        &source.raw_columns(),
                    )),
                    None,
                ),
                Err(PreviewRefusal::Superseded) => return None,
                Err(refusal) => (None, Some(refusal.to_string())),
            };
            (rows, page, refused)
        }
        _ => (None, None, None),
    };
    Some((
        Ok(TypedAnswer {
            text: text.to_string(),
            page,
            reading,
            recognised,
            filter_rows,
            filter_page,
            filter_refused,
            profile: TypedProfile::Reading,
        }),
        Some(of),
    ))
}

/// The rows of `table` that `condition` keeps, in the order `table` holds
/// them. The rows are numbered before the condition runs, because DuckDB can
/// answer a condition with a join, which hands rows back in another order.
fn stored_order_filter(table: &str, condition: &str) -> String {
    let table = format!("\"{}\"", table.replace('"', "\"\""));
    format!(
        "SELECT * EXCLUDE (\"__bf_stored_row\") \
         FROM (SELECT *, row_number() OVER () AS \"__bf_stored_row\" FROM {table}) AS {table} \
         WHERE (\n{condition}\n) ORDER BY \"__bf_stored_row\""
    )
}

/// A table name for the typed statement's own step that neither the root
/// table nor a step of `chain` already uses.
fn free_step_name(root_table: &str, chain: &[(String, PreviewOp)]) -> String {
    free_table_name("typed_statement", root_table, chain)
}

/// `base`, or `base` with a number after it, whichever neither the root table
/// nor a step of `chain` already uses.
fn free_table_name(base: &str, root_table: &str, chain: &[(String, PreviewOp)]) -> String {
    let taken = |name: &str| {
        name.eq_ignore_ascii_case(root_table)
            || chain
                .iter()
                .any(|(step, _)| step.eq_ignore_ascii_case(name))
    };
    let mut name = base.to_string();
    let mut n = 2;
    while taken(&name) {
        name = format!("{base}_{n}");
        n += 1;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn housing_source() -> TypedSource {
        let data = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing.parquet");
        TypedSource {
            data,
            reader: brightfield_engine::FileReader::Parquet,
            root_table: "california_housing".to_owned(),
            steps: Vec::new(),
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: PreviewExtensionConfig::default(),
        }
    }

    /// The lineage graph is handed quoted names, so a table or step name with a
    /// space, a keyword or a quote in it is one name to the graph's parser.
    #[test]
    fn the_lineage_model_quotes_every_name() {
        assert_eq!(
            lineage_model_of("by \"age\"", &["order".to_owned(), "my table".to_owned()]),
            r#"CREATE OR REPLACE TABLE "by ""age""" AS SELECT * FROM "order", "my table""#
        );
        assert_eq!(
            lineage_model_of("select", &[]),
            r#"CREATE OR REPLACE TABLE "select" AS SELECT 1"#
        );
    }

    /// Dropping [`TypedReads`] while a slow query is inside DuckDB stops the
    /// query and waits for the worker to leave the gate before `drop` returns.
    #[test]
    fn dropping_typed_reads_waits_for_its_worker_to_leave_the_gate() {
        let hooks = PreviewHooks::isolated();
        let mut reads =
            TypedReads::new(housing_source(), TYPED_PAUSE, || {}).with_hooks(hooks.clone());
        reads.edit(
            "select count(*) from range(1000000) a, range(1000000) b",
            Instant::now(),
        );
        reads.read_now();
        let deadline = Instant::now() + Duration::from_secs(10);
        while hooks.gate_live_count() == 0 {
            assert!(
                Instant::now() < deadline,
                "typed read worker never entered the gate"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(reads);
        assert_eq!(
            hooks.gate_live_count(),
            0,
            "worker still inside DuckDB after TypedReads dropped"
        );
        assert_eq!(
            hooks.live_count(),
            0,
            "worker still live after TypedReads dropped"
        );
    }

    /// Dropping [`RowCount`] while a slow count is inside DuckDB stops the
    /// query and waits for the worker to leave the gate before `drop` returns.
    #[test]
    fn dropping_row_count_waits_for_its_worker_to_leave_the_gate() {
        let hooks = PreviewHooks::isolated();
        let chain = vec![(
            "slow".to_owned(),
            PreviewOp::Statement(
                "select count(*) from range(1000000) a, range(1000000) b".to_owned(),
            ),
        )];
        let count = spawn_row_count_behind(housing_source(), chain, hooks.clone(), || {});
        let deadline = Instant::now() + Duration::from_secs(10);
        while hooks.gate_live_count() == 0 {
            assert!(
                Instant::now() < deadline,
                "row-count worker never entered the gate"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(count);
        assert_eq!(
            hooks.gate_live_count(),
            0,
            "worker still inside DuckDB after RowCount dropped"
        );
        assert_eq!(
            hooks.live_count(),
            0,
            "worker still live after RowCount dropped"
        );
    }

    /// Dropping a [`TypedReads`] whose worker is queued behind another reader
    /// holding the shared preview gate cancels the wait at once rather than
    /// blocking until the other reader's query ends.
    #[test]
    fn dropping_a_queued_typed_read_does_not_wait_for_a_sibling_holding_the_gate() {
        let hooks = PreviewHooks::isolated();
        let sibling = hooks.beside_the_grid();
        let chain = vec![(
            "slow".to_owned(),
            PreviewOp::Statement(
                "select count(*) from range(1000000) a, range(1000000) b".to_owned(),
            ),
        )];
        let count = spawn_row_count_behind(housing_source(), chain, sibling, || {});
        let deadline = Instant::now() + Duration::from_secs(10);
        while hooks.gate_live_count() == 0 {
            assert!(
                Instant::now() < deadline,
                "sibling row count never entered the gate"
            );
            std::thread::sleep(Duration::from_millis(1));
        }

        let mut reads =
            TypedReads::new(housing_source(), TYPED_PAUSE, || {}).with_hooks(hooks.clone());
        reads.edit("select count(*) from california_housing", Instant::now());
        reads.read_now();
        while hooks.live_count() == 0 {
            assert!(
                Instant::now() < deadline,
                "queued typed read never started waiting on the gate"
            );
            std::thread::sleep(Duration::from_millis(1));
        }

        let at = Instant::now();
        drop(reads);
        assert!(
            at.elapsed() < Duration::from_secs(2),
            "dropping queued TypedReads waited on the sibling holding the gate: {:?}",
            at.elapsed()
        );
        assert_eq!(
            hooks.live_count(),
            0,
            "queued typed worker still live after drop"
        );
        assert_eq!(
            hooks.gate_live_count(),
            1,
            "sibling row count still holds the gate until it is dropped"
        );

        drop(count);
        assert_eq!(
            hooks.gate_live_count(),
            0,
            "sibling row count still inside DuckDB after drop"
        );
    }

    #[test]
    fn chain_reading_resolves_relative_paths_against_protocol_dir_for_own_files() {
        let source = TypedSource {
            data: PathBuf::from("/protocols/sales/.grid/orders.parquet"),
            reader: FileReader::Parquet,
            root_table: "orders".to_owned(),
            steps: vec![GeneratedStep {
                name: "extra".to_owned(),
                effect: StepEffect::Generated("read-delimited".to_owned()),
                on: String::new(),
                reads: Vec::new(),
                argument: "-- generated: read-delimited\nCREATE OR REPLACE TABLE \"extra\" AS\nSELECT *\nFROM read_csv('data/raw.csv');\n".to_owned(),
                extensions: Vec::new(),
            }],
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: PreviewExtensionConfig::default(),
        };
        let chain = source.chain_reading(&["extra".to_owned()]);
        assert_eq!(chain.len(), 1);
        match &chain[0].1 {
            PreviewOp::ReadDelimited { path, .. } => {
                assert_eq!(path, &PathBuf::from("/protocols/sales/data/raw.csv"));
            }
            other => panic!("expected ReadDelimited, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn typed_reads_releases_preview_gate_during_extension_ensure() {
        use std::os::unix::fs::PermissionsExt;

        struct HomeGuard(Option<std::ffi::OsString>);
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(prev) => std::env::set_var("HOME", prev),
                    None => std::env::remove_var("HOME"),
                }
            }
        }

        let dir = tempfile::tempdir().expect("temp dir");
        let fake_home = dir.path().join("home");
        std::fs::create_dir_all(&fake_home).expect("create fake home");
        let _home_guard = HomeGuard(std::env::var_os("HOME"));
        std::env::set_var("HOME", &fake_home);

        let csv = dir.path().join("items.csv");
        std::fs::write(&csv, "v\n1\n2\n").expect("write csv");
        let started = dir.path().join("started.flag");
        let release = dir.path().join("release.flag");
        let count_file = dir.path().join("count.txt");
        let stub_path = dir.path().join("stub-arc");
        let script = format!(
            "#!/usr/bin/env python3\n\
             import json, os, sys, time\n\
             args = sys.argv[1:]\n\
             if args[:2] == ['extensions', 'ensure']:\n\
             \x20   n = 1\n\
             \x20   if os.path.exists({count:?}):\n\
             \x20       n = int(open({count:?}).read().strip()) + 1\n\
             \x20   open({count:?}, 'w').write(str(n))\n\
             \x20   print(json.dumps({{'event':'installing','extension':'fts','source':'core'}}), flush=True)\n\
             \x20   open({started:?}, 'w').close()\n\
             \x20   deadline = time.time() + 60\n\
             \x20   while not os.path.exists({release:?}) and time.time() < deadline:\n\
             \x20       time.sleep(0.01)\n\
             \x20   print(json.dumps({{'event':'ready','extension':'fts','source':'core','status':'installed','pinned':False}}), flush=True)\n\
             \x20   print(json.dumps({{'event':'done','ok':True}}), flush=True)\n\
             \x20   sys.exit(0)\n\
             sys.exit(2)\n",
            count = count_file.to_string_lossy(),
            started = started.to_string_lossy(),
            release = release.to_string_lossy(),
        );
        std::fs::write(&stub_path, script).expect("write stub");
        let mut perms = std::fs::metadata(&stub_path)
            .expect("stub metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub_path, perms).expect("chmod stub");

        let source = TypedSource {
            data: csv,
            reader: FileReader::Csv,
            root_table: "items".to_owned(),
            steps: Vec::new(),
            order: None,
            runner: Some(Runner::at(&stub_path)),
            shown: crate::data_grid::Shown::new(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: vec!["fts".to_owned()],
            extensions: PreviewExtensionConfig {
                protocol_trusted: true,
                edition: crate::edition::Edition::Full,
                coordinator: crate::extensions_ensure::ExtensionEnsureCoordinator::new(),
                ..Default::default()
            },
        };
        let hooks = PreviewHooks::isolated();
        let sibling = hooks.beside_the_grid();
        let mut reads = TypedReads::new(source, TYPED_PAUSE, || {}).with_hooks(hooks.clone());
        reads.edit("SELECT count(*) FROM items", Instant::now());
        reads.read_now();

        let start_deadline = Instant::now() + brightfield_engine::PREVIEW_DEADLINE;
        while !started.exists() {
            assert!(Instant::now() < start_deadline, "stub never started");
            std::thread::sleep(Duration::from_millis(10));
        }

        // While `on_warm` is running `arc extensions ensure`, the preview gate
        // must be free for sibling readers.
        assert_eq!(
            hooks.gate_live_count(),
            0,
            "typed_sql::on_warm must release preview gate during ensure"
        );
        assert_eq!(sibling.read_inside_until(|| false, || 77_u32), Some(77));

        std::fs::write(&release, "go").expect("release stub");
        let settle_deadline = Instant::now() + brightfield_engine::PREVIEW_DEADLINE;
        while reads.reading() {
            reads.poll();
            assert!(Instant::now() < settle_deadline, "typed read never settled");
            std::thread::sleep(Duration::from_millis(10));
        }
        // The retry ran once with `allow_ensure = false` (stub invoked once)
        // and surfaced the still-missing extension refusal cleanly.
        assert_eq!(
            std::fs::read_to_string(&count_file)
                .expect("read count")
                .trim(),
            "1"
        );
        assert!(
            reads.refusal().is_some_and(|r| r.contains("fts")),
            "expected missing extension refusal after single retry, got: {:?}",
            reads.refusal()
        );

        // A subsequent typed statement over the same table must retry ensure
        // rather than reusing a cached extension refusal from the warm slot.
        reads.edit("SELECT sum(v) FROM items", Instant::now());
        reads.read_now();
        let retry_deadline = Instant::now() + brightfield_engine::PREVIEW_DEADLINE;
        while reads.reading() {
            reads.poll();
            assert!(
                Instant::now() < retry_deadline,
                "second typed read never settled"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(&count_file)
                .expect("read count")
                .trim(),
            "2",
            "second typed read must invoke ensure again instead of caching extension refusal"
        );
    }
}
