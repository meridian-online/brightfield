//! **The check form**: recording a `check:` step from Brightfield's window.
//!
//! A `check:` step in arcform is one read-only SQL query returning the rows
//! that break a rule (zero rows passes), paired with a required one-line
//! `risk:` describing what goes wrong if it fails and a `severity:` (`error`
//! by default, or `warn`).
//!
//! Starting `add-check` (`⇧C` in the grid, Data › Add a check…, the Shape
//! ribbon tab, or the command palette) opens this form in the inspector's
//! Operation section. As the SQL query is edited, [`CheckReads`] evaluates it
//! on an isolated [`WarmPreview`] connection and streams the failing rows to
//! the grid with a live pass/warn/fail count inside the form. Keeping adds an
//! unsaved check step to the Protocol; Save (`⌘S`) writes `checks/<name>.sql`
//! and appends the `check:` step to `arcform.yaml` through arc.

use std::collections::BTreeSet;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

use brightfield_engine::{
    read_only_statement, statement_reading, PreviewOp, PreviewRefusal, PreviewStop, WarmPreview,
    PREVIEW_FILE_LIMIT_BYTES,
};
use brightfield_workbench::{chrome, Tone};
use meridian_design::{semantic, spacing};

use crate::data_grid::{GridPage, PreviewHooks, PREVIEW_ROWS};
use crate::design::Mode;
use crate::generated::CheckSeverity;
use crate::protocol::ui_font;
use crate::typed_sql::TypedSource;

/// The registry verb that opens the check form.
pub const ADD_CHECK_VERB: &str = "add-check";

/// The heading drawn over the check form in the inspector's Operation section.
pub const CHECK_TITLE: &str = "Add a check";

/// Synthetic table name used inside `WarmPreview` to keep the preview table
/// apart from any table the check query reads.
const PREVIEW_TABLE_NAME: &str = "__brightfield_check_preview";

/// Quick-start SQL templates offered when the form opened on a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckTemplate {
    /// Rows where the column is `NULL`.
    NotNull,
    /// Duplicate values of the column.
    Unique,
    /// Rows where the column is negative.
    NonNegative,
}

impl CheckTemplate {
    /// All quick-start templates, in display order.
    pub const ALL: [Self; 3] = [Self::NotNull, Self::Unique, Self::NonNegative];

    /// Short chip label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NotNull => "Not null",
            Self::Unique => "Unique",
            Self::NonNegative => "Non-negative",
        }
    }

    /// SQL query returning the failing rows for `table_sql` and `column_sql`.
    #[must_use]
    pub fn sql(self, table_sql: &str, column_sql: &str) -> String {
        match self {
            Self::NotNull => format!("SELECT *\nFROM {table_sql}\nWHERE {column_sql} IS NULL"),
            Self::Unique => format!(
                "SELECT {column_sql}, count(*) AS n\nFROM {table_sql}\nGROUP BY {column_sql}\nHAVING count(*) > 1"
            ),
            Self::NonNegative => format!("SELECT *\nFROM {table_sql}\nWHERE {column_sql} < 0"),
        }
    }
}

/// The editable state of a `check:` step being made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckDraft {
    /// The table in front when the form opened.
    pub table: String,
    /// The table name spelled for SQL.
    pub table_sql: String,
    /// The column the cursor was on when the form opened, when any.
    pub column: Option<String>,
    /// That column spelled for SQL.
    pub column_sql: Option<String>,
    /// The step's name in `arcform.yaml`.
    pub name: String,
    /// The SQL query returning failing rows.
    pub sql: String,
    /// Required one-line description of what goes wrong if the check fails.
    pub risk: String,
    /// `error` (stops the run) or `warn` (warns and continues).
    pub severity: CheckSeverity,
    /// Whether the form has handed initial keyboard focus to its risk field yet.
    pub initial_focus_done: bool,
}

impl CheckDraft {
    /// Start a new check draft over `table`, optionally pre-filled from
    /// `column`, with a step name free of `taken`.
    #[must_use]
    pub fn begin(
        table: String,
        table_sql: String,
        column: Option<String>,
        column_sql: Option<String>,
        taken: &BTreeSet<String>,
    ) -> Self {
        let name = crate::generated::check_step_name_for(Some(&table), column.as_deref(), taken);
        let sql = match &column_sql {
            Some(col) => CheckTemplate::NotNull.sql(&table_sql, col),
            None => format!("SELECT *\nFROM {table_sql}\nWHERE false"),
        };
        Self {
            table,
            table_sql,
            column,
            column_sql,
            name,
            sql,
            risk: String::new(),
            severity: CheckSeverity::Error,
            initial_focus_done: false,
        }
    }

    /// Check the form's fields (before checking live DuckDB preview state).
    /// Returns `Err(sentence)` for the first problem found.
    pub fn validate_fields(&self, taken: &BTreeSet<String>) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Add a check needs a step name.".to_string());
        }
        if name.contains(':') || name.chars().any(char::is_whitespace) {
            return Err("Check step name cannot contain spaces or ':'.".to_string());
        }
        let lower = name.to_lowercase();
        if taken.iter().any(|t| t.to_lowercase() == lower) {
            return Err(format!("The Protocol already has a step named {name}."));
        }
        let sql = self.sql.trim();
        if sql.is_empty() {
            return Err("Add a check needs a SQL query.".to_string());
        }
        read_only_statement(sql)?;
        let risk = self.risk.trim();
        if risk.is_empty() {
            return Err("Add a check needs a risk line.".to_string());
        }
        if risk.contains('\n') || risk.contains('\r') {
            return Err("Risk must be one single line.".to_string());
        }
        Ok(())
    }
}

/// Live preview result for a check query.
#[derive(Clone, Debug)]
pub struct CheckPreviewAnswer {
    /// The SQL query that was evaluated.
    pub sql: String,
    /// Tables read by the query, in order.
    pub reads: Vec<String>,
    /// First page of failing rows (empty when 0 rows fail).
    pub page: GridPage,
    /// Total failing rows returned by the query.
    pub failing_rows: u64,
    /// Missing-value counts on the previewed failing rows.
    pub missing: Vec<(String, u64)>,
    /// Why rows were not read (table too large or deadline), when any.
    pub unread: Option<String>,
}

/// What the check form asked the host window to do on this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckFormEvent {
    /// Nothing.
    None,
    /// One or more fields changed.
    Changed,
    /// Keep the check as an unsaved step.
    Keep,
    /// Drop the form without keeping.
    Cancel,
}

/// The check form held on [`crate::app::ChartDoc`] while open.
#[derive(Clone, Debug)]
pub struct MakingCheck {
    /// Editable check draft.
    pub draft: CheckDraft,
    /// Most recent answer matching the current SQL, if any.
    pub answer: Option<CheckPreviewAnswer>,
    /// Refusal for the current SQL, if any.
    pub refusal: Option<String>,
    /// Event raised on the last frame the form drew.
    pub event: CheckFormEvent,
}

/// One request sent to the [`CheckReads`] worker.
struct Ask {
    number: u64,
    table: String,
    sql: String,
    stop: PreviewStop,
}

type Told = (u64, Result<Box<CheckPreviewAnswer>, String>);

enum Warm {
    Open {
        preview: Box<WarmPreview>,
        tables: BTreeSet<String>,
    },
    Unread {
        why: String,
        tables: BTreeSet<String>,
    },
    Refused {
        why: String,
        tables: BTreeSet<String>,
        transient: bool,
    },
}

enum OpenOutcome {
    Ready(Warm),
    Superseded,
}

/// Background evaluator for the check form's SQL query over a persistent
/// [`WarmPreview`] connection.
pub struct CheckReads {
    asks: Option<Sender<Ask>>,
    told: Receiver<Told>,
    newest: u64,
    asked: Option<(String, PreviewStop)>,
    current: Option<CheckPreviewAnswer>,
    shown: Option<CheckPreviewAnswer>,
    refusal: Option<String>,
    over: PreviewStop,
    hooks: PreviewHooks,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for CheckReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckReads")
            .field("newest", &self.newest)
            .field("answered", &self.current.is_some())
            .field("refusal", &self.refusal)
            .finish_non_exhaustive()
    }
}

impl CheckReads {
    /// Start evaluating check queries against `source` behind `hooks`.
    pub(crate) fn start_behind(
        source: TypedSource,
        initial_tables: Vec<String>,
        hooks: PreviewHooks,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (asks, asked) = channel::<Ask>();
        let (tell, told) = channel::<Told>();
        let over = PreviewStop::default();
        let dropped = over.clone();
        let worker_hooks = hooks.clone();
        let worker = crate::window::spawn_worker("check-reads", move || {
            let mut warm = match open_warm(&source, &initial_tables, &dropped, &worker_hooks) {
                OpenOutcome::Ready(warm) => warm,
                OpenOutcome::Superseded => return,
            };
            if dropped.is_stopped() {
                return;
            }
            while let Ok(mut ask) = asked.recv() {
                loop {
                    match asked.try_recv() {
                        Ok(newer) => ask = newer,
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                if dropped.is_stopped() {
                    return;
                }
                let answer = evaluate_check(&source, &mut warm, &ask, &worker_hooks);
                if let Some(answer) = answer {
                    if tell.send((ask.number, answer)).is_err() {
                        return;
                    }
                    wake();
                }
            }
        });
        Self {
            asks: Some(asks),
            told,
            newest: 0,
            asked: None,
            current: None,
            shown: None,
            refusal: None,
            over,
            hooks,
            worker: Some(worker),
        }
    }

    /// Submit `sql` to be evaluated. Identical SQL to the last request is a no-op.
    pub fn edit(&mut self, table: &str, sql: &str) {
        if let Some((last_sql, stop)) = &self.asked {
            if last_sql == sql {
                return;
            }
            stop.stop();
        }
        self.newest += 1;
        self.current = None;
        self.refusal = None;
        let stop = PreviewStop::default();
        if let Some(asks) = &self.asks {
            let _ = asks.send(Ask {
                number: self.newest,
                table: table.to_string(),
                sql: sql.to_string(),
                stop: stop.clone(),
            });
        }
        self.asked = Some((sql.to_string(), stop));
    }

    /// Drain answers from the worker. Returns whether the visible state changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok((number, result)) = self.told.try_recv() {
            if number != self.newest {
                continue;
            }
            match result {
                Ok(answer) => {
                    self.refusal = None;
                    self.shown = Some((*answer).clone());
                    self.current = Some(*answer);
                }
                Err(why) => {
                    self.current = None;
                    self.refusal = Some(why);
                }
            }
            changed = true;
        }
        changed
    }

    /// Answer matching the latest submitted SQL, if ready.
    #[must_use]
    pub const fn current(&self) -> Option<&CheckPreviewAnswer> {
        self.current.as_ref()
    }

    /// Last good answer, kept while a newer edit is refused so the grid fades it.
    #[must_use]
    pub const fn shown(&self) -> Option<&CheckPreviewAnswer> {
        self.shown.as_ref()
    }

    /// Refusal for the latest SQL, if any.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// Whether the latest submitted SQL has been answered (either an answer or a refusal).
    #[must_use]
    pub const fn settled(&self) -> bool {
        self.newest == 0 || self.current.is_some() || self.refusal.is_some()
    }

    /// Whether the grid should draw the last good rows faded.
    #[must_use]
    pub const fn faded(&self) -> bool {
        self.refusal.is_some()
    }

    /// Stop the worker without blocking.
    pub(crate) fn stop(&mut self) {
        self.over.stop();
        if let Some((_, stop)) = &self.asked {
            stop.stop();
        }
        self.asks.take();
    }
}

impl Drop for CheckReads {
    fn drop(&mut self) {
        self.stop();
        if !self.hooks.is_held() {
            crate::data_grid::join_preview_workers(self.worker.take());
        }
    }
}

fn open_warm(
    source: &TypedSource,
    tables: &[String],
    stop: &PreviewStop,
    hooks: &PreviewHooks,
) -> OpenOutcome {
    let loaded: BTreeSet<String> = tables.iter().map(|t| t.to_lowercase()).collect();
    let (root, upstream) = source.read_over(source.chain_reading(tables));
    let required = source.extensions_for_chain(&upstream, &[], None);
    let ctx = source.ensure_context();
    let Some(result) = crate::extensions_ensure::run_inside_gate_with_ensure(
        hooks,
        &source.extensions.coordinator,
        &ctx,
        &required,
        stop,
        &mut |_| {},
        |preview_exts| {
            WarmPreview::open_stoppable(
                &source.data,
                source.reader,
                &root,
                &upstream,
                PREVIEW_FILE_LIMIT_BYTES,
                stop,
                preview_exts,
            )
        },
    ) else {
        return OpenOutcome::Superseded;
    };
    match result {
        Ok(preview) => OpenOutcome::Ready(Warm::Open {
            preview: Box::new(preview),
            tables: loaded,
        }),
        Err(PreviewRefusal::Superseded) => OpenOutcome::Superseded,
        Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
            OpenOutcome::Ready(Warm::Unread {
                why: why.to_string(),
                tables: loaded,
            })
        }
        Err(why @ (PreviewRefusal::ExtensionsMissing(_) | PreviewRefusal::ExtensionRefused(_))) => {
            OpenOutcome::Ready(Warm::Refused {
                why: why.to_string(),
                tables: loaded,
                transient: true,
            })
        }
        Err(why) => OpenOutcome::Ready(Warm::Refused {
            why: why.to_string(),
            tables: loaded,
            transient: false,
        }),
    }
}

fn evaluate_check(
    source: &TypedSource,
    warm: &mut Warm,
    ask: &Ask,
    hooks: &PreviewHooks,
) -> Option<Result<Box<CheckPreviewAnswer>, String>> {
    evaluate_check_with(source, warm, ask, hooks, open_warm)
}

fn evaluate_check_with(
    source: &TypedSource,
    warm: &mut Warm,
    ask: &Ask,
    hooks: &PreviewHooks,
    reopen: impl FnOnce(&TypedSource, &[String], &PreviewStop, &PreviewHooks) -> OpenOutcome,
) -> Option<Result<Box<CheckPreviewAnswer>, String>> {
    let sql = ask.sql.trim();
    if sql.is_empty() {
        return Some(Err("Add a check needs a SQL query.".to_string()));
    }
    if let Err(why) = read_only_statement(sql) {
        return Some(Err(why));
    }
    let reads = match statement_reading(sql) {
        Ok(reading) => reading.tables,
        Err(why) => return Some(Err(why)),
    };
    if ask.stop.is_stopped() {
        return None;
    }

    let mut combined = reads.clone();
    if !combined.iter().any(|t| t.eq_ignore_ascii_case(&ask.table)) {
        combined.push(ask.table.clone());
    }
    let combined_set: BTreeSet<String> = combined.iter().map(|t| t.to_lowercase()).collect();

    // Re-open the warm connection if the query reads a table not loaded when
    // the connection opened (for example a cross-table comparison check), or if
    // a prior failed open was for a different table set. A failed or stopped
    // reopen leaves an already-open connection in place so later single-table
    // queries still run.
    let needs_reopen = match warm {
        Warm::Open { tables, .. } => reads.iter().any(|t| !tables.contains(&t.to_lowercase())),
        Warm::Unread { tables, .. } => combined_set != *tables,
        Warm::Refused {
            tables, transient, ..
        } => *transient || combined_set != *tables,
    };
    let empty = || GridPage {
        window: 0..0,
        columns: Vec::new(),
        rows: Vec::new(),
    };
    if needs_reopen {
        let reopened = match reopen(source, &combined, &ask.stop, hooks) {
            OpenOutcome::Ready(warm) => warm,
            OpenOutcome::Superseded => return None,
        };
        if ask.stop.is_stopped() {
            return None;
        }
        match reopened {
            Warm::Open { .. } => *warm = reopened,
            Warm::Unread { why, tables } => {
                if !matches!(warm, Warm::Open { .. }) {
                    *warm = Warm::Unread {
                        why: why.clone(),
                        tables,
                    };
                }
                return Some(Ok(Box::new(CheckPreviewAnswer {
                    sql: ask.sql.clone(),
                    reads,
                    page: empty(),
                    failing_rows: 0,
                    missing: Vec::new(),
                    unread: Some(why),
                })));
            }
            Warm::Refused {
                why,
                tables,
                transient,
            } => {
                if !matches!(warm, Warm::Open { .. }) {
                    *warm = Warm::Refused {
                        why: why.clone(),
                        tables,
                        transient,
                    };
                }
                return Some(Err(why));
            }
        }
    }

    let preview = match warm {
        Warm::Open { preview, .. } => preview,
        Warm::Unread { why, .. } => {
            return Some(Ok(Box::new(CheckPreviewAnswer {
                sql: ask.sql.clone(),
                reads,
                page: empty(),
                failing_rows: 0,
                missing: Vec::new(),
                unread: Some(why.clone()),
            })));
        }
        Warm::Refused { why, .. } => return Some(Err(why.clone())),
    };

    let op = PreviewOp::Statement(sql.to_string());
    let read_result = hooks.read_inside_until(
        || ask.stop.is_stopped(),
        || {
            preview.read(
                PREVIEW_TABLE_NAME,
                Some(&ask.table),
                &op,
                PREVIEW_ROWS,
                &ask.stop,
            )
        },
    )?;
    match read_result {
        Ok(page) => {
            let hidden = source.raw_columns();
            let missing = page
                .missing
                .into_iter()
                .filter(|(col, _)| !hidden.contains(col))
                .collect();
            let mut chain = source.chain_reading(&combined);
            chain.push((PREVIEW_TABLE_NAME.to_string(), op.clone()));
            let sources = preview.column_sources(&source.root_table, &chain);
            let shown = source.shown_by(&sources, &page.batches);
            Some(Ok(Box::new(CheckPreviewAnswer {
                sql: ask.sql.clone(),
                reads,
                page: crate::data_grid::page_of_hiding(&page.batches, &shown, &hidden),
                failing_rows: page.rows,
                missing,
                unread: None,
            })))
        }
        Err(PreviewRefusal::Superseded) => None,
        Err(why @ (PreviewRefusal::TooLarge { .. } | PreviewRefusal::TookTooLong { .. })) => {
            Some(Ok(Box::new(CheckPreviewAnswer {
                sql: ask.sql.clone(),
                reads,
                page: empty(),
                failing_rows: 0,
                missing: Vec::new(),
                unread: Some(why.to_string()),
            })))
        }
        Err(why) => Some(Err(why.to_string())),
    }
}

/// Human-readable preview verdict for a check draft, paired with its tone.
#[must_use]
pub fn verdict_line(
    severity: CheckSeverity,
    answer: Option<&CheckPreviewAnswer>,
    refusal: Option<&str>,
) -> (String, Tone) {
    if let Some(why) = refusal {
        return (why.to_string(), Tone::Critical);
    }
    let Some(answer) = answer else {
        return ("Checking query\u{2026}".to_string(), Tone::Neutral);
    };
    if let Some(unread) = &answer.unread {
        return (unread.clone(), Tone::Neutral);
    }
    if answer.failing_rows == 0 {
        return ("Passes now \u{b7} 0 failing rows".to_string(), Tone::Good);
    }
    let rows = if answer.failing_rows == 1 {
        "failing row"
    } else {
        "failing rows"
    };
    let count = crate::column_header::thousands(answer.failing_rows);
    match severity {
        CheckSeverity::Error => (format!("Would fail \u{b7} {count} {rows}"), Tone::Critical),
        CheckSeverity::Warn => (format!("Would warn \u{b7} {count} {rows}"), Tone::Warning),
    }
}

/// Stable widget ids for tests and focus handling.
pub fn name_id() -> egui::Id {
    egui::Id::new("check-form-name")
}

/// Stable widget id for the SQL editor.
pub fn sql_id() -> egui::Id {
    egui::Id::new("check-form-sql")
}

/// Stable widget id for the risk input.
pub fn risk_id() -> egui::Id {
    egui::Id::new("check-form-risk")
}

/// Draw the check form inside the inspector's Operation section.
pub fn draw_check_form(making: &mut MakingCheck, ui: &mut egui::Ui, mode: Mode) -> CheckFormEvent {
    let sem = semantic(mode.is_dark());
    let font = ui_font();
    let code_font = egui::FontId::monospace(font.size);
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let muted = chrome::colour(sem.text.muted);
    let mut changed = false;
    let mut event = CheckFormEvent::None;

    ui.label(
        egui::RichText::new(CHECK_TITLE)
            .font(font.clone())
            .color(primary),
    );
    ui.label(
        egui::RichText::new("Returns rows that break the rule. Zero rows passes.")
            .font(font.clone())
            .color(muted),
    );

    if !making.draft.initial_focus_done {
        making.draft.initial_focus_done = true;
        ui.memory_mut(|m| m.request_focus(risk_id()));
    }

    // Step name
    ui.add_space(spacing::SPACE_2);
    ui.label(
        egui::RichText::new("Step name")
            .font(font.clone())
            .color(secondary),
    );
    let name_before = making.draft.name.clone();
    egui::TextEdit::singleline(&mut making.draft.name)
        .id(name_id())
        .font(font.clone())
        .text_color(primary)
        .desired_width(f32::INFINITY)
        .show(ui);
    if making.draft.name != name_before {
        changed = true;
    }

    // Quick-start templates when started on a column
    if let Some(col_sql) = making.draft.column_sql.clone() {
        ui.add_space(spacing::SPACE_2);
        ui.horizontal_wrapped(|ui| {
            for template in CheckTemplate::ALL {
                let target_sql = template.sql(&making.draft.table_sql, &col_sql);
                let active = making.draft.sql.trim() == target_sql.trim();
                let label = egui::RichText::new(template.label()).font(font.clone());
                if chrome::selectable_row(ui, active, label).clicked() && !active {
                    making.draft.sql = target_sql;
                    changed = true;
                }
            }
        });
    }

    // Failing rows query
    ui.add_space(spacing::SPACE_2);
    ui.label(
        egui::RichText::new("Failing rows SQL")
            .font(font.clone())
            .color(secondary),
    );
    let sql_before = making.draft.sql.clone();
    egui::TextEdit::multiline(&mut making.draft.sql)
        .id(sql_id())
        .font(code_font)
        .text_color(primary)
        .desired_width(f32::INFINITY)
        .desired_rows(4)
        .lock_focus(false)
        .show(ui);
    if making.draft.sql != sql_before {
        changed = true;
    }

    // Live verdict readout
    ui.add_space(spacing::SPACE_1);
    let (verdict, tone) = verdict_line(
        making.draft.severity,
        making.answer.as_ref(),
        making.refusal.as_deref(),
    );
    let verdict_colour = if tone == Tone::Neutral {
        muted
    } else {
        chrome::tone_colour(tone, mode)
    };
    ui.label(
        egui::RichText::new(verdict)
            .font(font.clone())
            .color(verdict_colour),
    );

    // Risk line
    ui.add_space(spacing::SPACE_2);
    ui.label(
        egui::RichText::new("Risk (required)")
            .font(font.clone())
            .color(secondary),
    );
    let risk_before = making.draft.risk.clone();
    egui::TextEdit::singleline(&mut making.draft.risk)
        .id(risk_id())
        .font(font.clone())
        .text_color(primary)
        .hint_text("What goes wrong if this check fails?")
        .desired_width(f32::INFINITY)
        .show(ui);
    if making.draft.risk != risk_before {
        changed = true;
    }

    // Severity
    ui.add_space(spacing::SPACE_2);
    ui.label(
        egui::RichText::new("Severity")
            .font(font.clone())
            .color(secondary),
    );
    ui.horizontal(|ui| {
        for choice in [CheckSeverity::Error, CheckSeverity::Warn] {
            let label = egui::RichText::new(choice.label()).font(font.clone());
            if chrome::selectable_row(ui, making.draft.severity == choice, label).clicked()
                && making.draft.severity != choice
            {
                making.draft.severity = choice;
                changed = true;
            }
        }
    });
    let gloss = match making.draft.severity {
        CheckSeverity::Error => "Stops the run if any failing row is returned.",
        CheckSeverity::Warn => "Warns in the run record and lets the run finish.",
    };
    ui.label(egui::RichText::new(gloss).font(font.clone()).color(muted));

    // Actions
    ui.add_space(spacing::SPACE_3);
    ui.horizontal(|ui| {
        if ui
            .button(egui::RichText::new("Keep check").font(font.clone()))
            .clicked()
        {
            event = CheckFormEvent::Keep;
        }
        if ui
            .button(egui::RichText::new("Cancel").font(font.clone()))
            .clicked()
        {
            event = CheckFormEvent::Cancel;
        }
    });
    ui.label(
        egui::RichText::new("\u{2318}\u{21b5} keep \u{b7} Esc cancel")
            .font(font)
            .color(muted),
    );

    if event != CheckFormEvent::None {
        event
    } else if changed {
        CheckFormEvent::Changed
    } else {
        CheckFormEvent::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_draft_defaults_from_column_and_validates_fields() {
        let taken = BTreeSet::from(["load".to_string(), "housing".to_string()]);
        let mut draft = CheckDraft::begin(
            "housing".to_string(),
            "housing".to_string(),
            Some("house_age".to_string()),
            Some("house_age".to_string()),
            &taken,
        );
        assert_eq!(draft.name, "check_housing_house_age");
        assert!(draft.sql.contains("house_age IS NULL"));
        assert_eq!(draft.severity, CheckSeverity::Error);

        // Risk is required before keeping.
        let err = draft.validate_fields(&taken).unwrap_err();
        assert!(err.contains("risk"), "{err}");

        // Multiline risk is refused.
        draft.risk = "line one\nline two".to_string();
        assert!(draft.validate_fields(&taken).is_err());

        // Single-line risk passes.
        draft.risk = "missing house age breaks cohort averages".to_string();
        assert!(draft.validate_fields(&taken).is_ok());

        // Colon or collision in step name is refused.
        draft.name = "bad:name".to_string();
        assert!(draft.validate_fields(&taken).is_err());
        draft.name = "load".to_string();
        assert!(draft.validate_fields(&taken).is_err());
    }

    #[test]
    fn check_templates_produce_read_only_queries() {
        for template in CheckTemplate::ALL {
            let sql = template.sql("\"my table\"", "\"my col\"");
            read_only_statement(&sql).unwrap_or_else(|e| panic!("{template:?} failed: {e}"));
        }
    }

    #[test]
    fn verdict_line_distinguishes_pass_warn_fail_and_refusal() {
        let ans = |n: u64| CheckPreviewAnswer {
            sql: "SELECT 1".to_string(),
            reads: Vec::new(),
            page: GridPage {
                window: 0..0,
                columns: Vec::new(),
                rows: Vec::new(),
            },
            failing_rows: n,
            missing: Vec::new(),
            unread: None,
        };
        let (msg, tone) = verdict_line(CheckSeverity::Error, Some(&ans(0)), None);
        assert_eq!(tone, Tone::Good);
        assert!(msg.contains("Passes now"), "{msg}");

        let (msg, tone) = verdict_line(CheckSeverity::Error, Some(&ans(3)), None);
        assert_eq!(tone, Tone::Critical);
        assert!(
            msg.contains("Would fail") && msg.contains("3 failing rows"),
            "{msg}"
        );

        let (msg, tone) = verdict_line(CheckSeverity::Warn, Some(&ans(1)), None);
        assert_eq!(tone, Tone::Warning);
        assert!(
            msg.contains("Would warn") && msg.contains("1 failing row"),
            "{msg}"
        );

        let (msg, tone) = verdict_line(CheckSeverity::Error, None, Some("syntax error"));
        assert_eq!(tone, Tone::Critical);
        assert_eq!(msg, "syntax error");
    }

    #[test]
    fn a_check_preview_formats_a_column_by_its_source() {
        use brightfield_engine::FileReader;

        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("orders.csv");
        std::fs::write(&csv, "id,amount\n1,0.1\n").expect("write csv");
        let percent = crate::representation::Representation {
            title_unit: Some("%".to_string()),
            cell_format: Some(".2f".to_string()),
            ..Default::default()
        };
        let source = TypedSource {
            data: csv,
            reader: FileReader::Csv,
            root_table: "orders".to_string(),
            steps: Vec::new(),
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::from([("amount".to_string(), percent)]),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };
        let hooks = PreviewHooks::isolated();
        let mut warm = Warm::Unread {
            why: String::new(),
            tables: BTreeSet::new(),
        };
        let ask = Ask {
            number: 1,
            table: "orders".to_string(),
            sql: "SELECT amount * 100 AS amount, amount AS part FROM orders".to_string(),
            stop: PreviewStop::default(),
        };
        let answer = evaluate_check(&source, &mut warm, &ask, &hooks)
            .expect("answered")
            .expect("the check reads");
        let headers: Vec<String> = answer
            .page
            .columns
            .iter()
            .map(|c| c.header_text())
            .collect();
        assert_eq!(headers, ["amount", "part · %"]);
    }

    #[test]
    fn interrupted_or_failed_cross_table_reopen_does_not_poison_warm_connection() {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("orders.csv");
        std::fs::write(&csv, "id,amount\n1,10\n2,-5\n").expect("write csv");

        let source = TypedSource {
            data: csv,
            reader: brightfield_engine::FileReader::Csv,
            root_table: "orders".to_string(),
            steps: vec![crate::generated::GeneratedStep {
                name: "broken_peer".to_string(),
                effect: crate::generated::StepEffect::Sql,
                on: "orders".to_string(),
                reads: vec!["orders".to_string()],
                argument: "SELECT missing_col FROM orders".to_string(),
                extensions: Vec::new(),
            }],
            order: None,
            runner: None,
            shown: crate::data_grid::Shown::default(),
            casts: Vec::new(),
            file_roots: Vec::new(),
            load_extensions: Vec::new(),
            extensions: crate::extensions_ensure::PreviewExtensionConfig::default(),
        };

        // 1. A stopped open returns OpenOutcome::Superseded rather than Warm::Refused.
        let hooks = PreviewHooks::isolated();
        let stopped = PreviewStop::default();
        stopped.stop();
        assert!(matches!(
            open_warm(&source, &["orders".to_string()], &stopped, &hooks),
            OpenOutcome::Superseded
        ));

        // 2. Open a working single-table warm connection on `orders`.
        let OpenOutcome::Ready(mut warm) = open_warm(
            &source,
            &["orders".to_string()],
            &PreviewStop::default(),
            &hooks,
        ) else {
            panic!("initial warm open should succeed");
        };
        assert!(matches!(warm, Warm::Open { .. }));

        let ask = |sql: &str| Ask {
            number: 1,
            table: "orders".to_string(),
            sql: sql.to_string(),
            stop: PreviewStop::default(),
        };

        // 3. Cross-table edit stopped mid-reopen returns None and leaves `warm` open.
        let cross_sql = "SELECT * FROM orders JOIN broken_peer ON true";
        let superseded = evaluate_check_with(
            &source,
            &mut warm,
            &ask(cross_sql),
            &hooks,
            |_, _, stop, _| {
                stop.stop();
                OpenOutcome::Superseded
            },
        );
        assert!(superseded.is_none());
        assert!(matches!(warm, Warm::Open { .. }));

        // A valid single-table query immediately after gets a real answer.
        let valid = ask("SELECT * FROM orders WHERE amount < 0");
        let ans = evaluate_check(&source, &mut warm, &valid, &hooks)
            .expect("answered")
            .expect("single-table check should succeed after stopped reopen");
        assert_eq!(ans.failing_rows, 1);

        // 4. Cross-table edit whose reopen is refused answers with Err but keeps `warm` open.
        let refused = evaluate_check(&source, &mut warm, &ask(cross_sql), &hooks)
            .expect("answered")
            .expect_err("broken peer should refuse reopen");
        assert!(!refused.is_empty());
        assert!(matches!(warm, Warm::Open { .. }));

        let ans = evaluate_check(&source, &mut warm, &valid, &hooks)
            .expect("answered")
            .expect("single-table check should still succeed after refused reopen");
        assert_eq!(ans.failing_rows, 1);

        // 5. Cross-table edit whose reopen is Unread answers unread but keeps `warm` open.
        let unread_ans = evaluate_check_with(
            &source,
            &mut warm,
            &ask(cross_sql),
            &hooks,
            |_, tables, _, _| {
                OpenOutcome::Ready(Warm::Unread {
                    why: "file too large".to_string(),
                    tables: tables.iter().map(|t| t.to_lowercase()).collect(),
                })
            },
        )
        .expect("answered")
        .expect("unread returns an answer");
        assert_eq!(unread_ans.unread.as_deref(), Some("file too large"));
        assert!(matches!(warm, Warm::Open { .. }));

        let ans = evaluate_check(&source, &mut warm, &valid, &hooks)
            .expect("answered")
            .expect("single-table check should still succeed after unread reopen");
        assert_eq!(ans.failing_rows, 1);

        // 6. A Warm::Refused state retries when a later query asks for a different table set.
        let mut stuck = Warm::Refused {
            why: "prior failure".to_string(),
            tables: ["broken_peer".to_string()].into_iter().collect(),
            transient: false,
        };
        let recovered = evaluate_check(&source, &mut stuck, &valid, &hooks)
            .expect("answered")
            .expect("different table set should retry and recover");
        assert_eq!(recovered.failing_rows, 1);
        assert!(matches!(stuck, Warm::Open { .. }));

        // 7. A transient extension refusal retries even for the same table set.
        let mut transient_refused = Warm::Refused {
            why: "DuckDB extension fts offline".to_string(),
            tables: ["orders".to_string()].into_iter().collect(),
            transient: true,
        };
        let retried = evaluate_check(&source, &mut transient_refused, &valid, &hooks)
            .expect("answered")
            .expect("transient extension refusal should retry on the same table set");
        assert_eq!(retried.failing_rows, 1);
        assert!(matches!(transient_refused, Warm::Open { .. }));
    }
}
