//! **The part of the statement at the cursor**, which the grid previews in
//! place of the whole statement while the statement form's cursor is in it.
//!
//! A part is the query innermost around the cursor: a CTE of the statement's
//! `WITH`, a CTE of a subquery's, or a bracketed subquery (a derived table in
//! a `FROM`, or a subquery in an expression). With the cursor in the
//! statement's own query, outside every bracket, there is no part and the
//! grid shows the whole statement, as it did before parts were previewed.
//!
//! **What reads a part's rows** ([`focus_at`]). A CTE of the statement's own
//! `WITH` is read as [`brightfield_engine::analyse_cursor`] previews it for
//! the step editor: the CTEs up to and including it, then `SELECT *` from it,
//! so a recursive CTE reads as the statement would make it. A CTE of a
//! subquery's `WITH` is read the same way within its own query. Any other
//! part is read as its own text. Either is wrapped in the CTEs in reach at
//! the cursor, one `WITH` for each query around it, so a subquery that names
//! a CTE reads it, a name an inner CTE shadows resolves as in the statement,
//! and a `WITH` is recursive where the statement wrote it so
//! (`a_recursive_with_stays_recursive`). A subquery that reads a column of the query around it cannot be read on its own; DuckDB's
//! reason is then said above the grid, and the grid shows the whole statement.
//!
//! **What a part is called.** A CTE by its own name, which is the name the
//! Protocol's spine gives the CTE's node once the statement is kept. A
//! subquery by the alias written after its closing bracket, when it has one,
//! and otherwise as `the subquery`. The line above the grid names the part
//! whose rows it shows ([`StatementPart::line`]).
//!
//! **What follows the whole statement.** Keeping, the row under the statement
//! that says what keeping would make, and arc's reading of it are the whole
//! statement's wherever the cursor is: a part is only previewed.
//!
//! **When a part is read.** Each part's read is keyed by the statement's text
//! and the part's own query. Moving the cursor into a part reads it at once;
//! an edit reads it once the text has rested, as the statement's read waits.
//! The read runs on the connection the statement's reads share, over the steps
//! the whole statement reads, so moving between parts does not load the file
//! again, and under a table name of its own, so the statement's table stays
//! beside it. Its rows are profiled after its page, as the statement's are,
//! and the column band describes them.

use std::ops::Range;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

use brightfield_engine::{
    analyse_cursor, lex_sql, split_statements, statement_reading, CursorAnalysis, PreviewOp,
    PreviewRefusal, PreviewStop, SqlTokenKind, PREVIEW_FILE_LIMIT_BYTES,
};

use super::names::{bracketed_queries_around, ctes_before_caret};
use super::{
    free_table_name, on_warm, profile_rows, split_chain, ProfileOf, TypedProfile, TypedReads,
    TypedSource, WarmAsk, WarmSlot, REFUSAL_PAUSE,
};
use crate::data_grid::{GridPage, PreviewHooks, PREVIEW_ROWS};

/// A part of the statement: the query innermost around the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementPart {
    /// The CTE's name, or the alias written after a subquery; `None` for a
    /// subquery without an alias.
    pub name: Option<String>,
    /// Whether the part is a CTE rather than a subquery.
    pub cte: bool,
    /// The query that reads the part's rows on its own.
    pub sql: String,
    /// The bytes of the statement the part's query covers, inside its
    /// brackets.
    pub span: Range<usize>,
}

impl StatementPart {
    /// How the part is named on screen: its name, or `the subquery`.
    #[must_use]
    pub fn called(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| "the subquery".to_string())
    }

    /// The line above the grid while the part's rows are shown.
    #[must_use]
    pub fn line(&self) -> String {
        match &self.name {
            Some(name) => format!("Previewing {name}, the part of the statement at the cursor"),
            None => "Previewing the subquery at the cursor".to_string(),
        }
    }

    /// The line above the grid when the part's rows could not be read on
    /// their own, for DuckDB's reason `why`, and the whole statement's are
    /// shown instead.
    #[must_use]
    pub fn refused_line(&self, why: &str) -> String {
        format!(
            "Cannot preview {} on its own, so the whole statement is shown: {why}",
            self.called()
        )
    }
}

/// What the statement form marks at the cursor, and the part it previews.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaretFocus {
    /// The part the cursor is in, when it is in one.
    pub part: Option<StatementPart>,
    /// The bytes of the query the cursor is in, washed in the field.
    pub clause: Option<Range<usize>>,
    /// The bytes of the expression or name under the cursor, boxed in the
    /// field.
    pub token: Option<Range<usize>>,
}

/// What the grid shows of the part at the cursor.
#[derive(Clone, Copy, Debug)]
pub enum PartView<'a> {
    /// A part's rows, the last read: the part named is the one they are of.
    Rows(&'a PartAnswer),
    /// The part at the cursor could not be read on its own, for this reason.
    Refused(&'a StatementPart, &'a str),
}

/// What a read of a part found.
#[derive(Clone, Debug)]
pub struct PartAnswer {
    /// The statement the part was read in.
    pub text: String,
    /// The part.
    pub part: StatementPart,
    /// The part's first page of rows.
    pub page: GridPage,
    /// The profile of every row the part returns, read after the page.
    pub profile: TypedProfile,
}

/// The statement's text and the part's query: what a part's read answers.
type PartKey = (String, String);

/// What a part's worker sends, in order: the page or why it was refused, then
/// the profile when the page read.
enum PartLanded {
    Page(Result<GridPage, String>),
    Profile(TypedProfile),
}

/// A part's read under way, and, once its page has landed, its profile.
struct PartRead {
    key: PartKey,
    part: StatementPart,
    stop: PreviewStop,
    answer: Receiver<PartLanded>,
}

/// What a reader keeps to preview the part at the cursor.
#[derive(Default)]
pub(super) struct Parts {
    /// The last text and cursor asked about and what is at it, while the
    /// statement form asks on every frame.
    last: Option<((String, usize), CaretFocus)>,
    /// The part the cursor is in, in the text it was found in.
    at: Option<(String, StatementPart)>,
    in_flight: Option<PartRead>,
    /// Whether [`Self::in_flight`]'s page has landed, so it reads the profile.
    profiling: bool,
    shown: Option<PartAnswer>,
    refused: Option<(PartKey, String)>,
    /// Whether the shown rows are drawn faded: the refusal of the part they
    /// are of has been said since they were read. Kept through edits of that
    /// refused part, as a refused statement's rows are, so the rows do not
    /// flicker between pauses.
    stale: bool,
}

impl TypedReads {
    /// **What the statement form marks at byte `caret` of `text`**, and the
    /// part it previews, or `None` until the parser has opened.
    pub fn focus_at(&mut self, text: &str, caret: usize) -> Option<CaretFocus> {
        if let Some(((t, c), focus)) = &self.parts.last {
            if t == text && *c == caret {
                return Some(focus.clone());
            }
        }
        self.poll_names();
        self.open_parser();
        let parser = self.names.parser()?;
        let focus = focus_at(parser, text, caret);
        self.parts.last = Some(((text.to_owned(), caret), focus.clone()));
        Some(focus)
    }

    /// Note that the statement form's cursor is at byte `caret` of `text`, so
    /// the part it is in is the one previewed.
    pub fn caret_at(&mut self, text: &str, caret: usize) {
        let Some(focus) = self.focus_at(text, caret) else {
            return;
        };
        // Two parts with the same query share their rows; the shown rows
        // take the name of the one the cursor is in.
        if let (Some(part), Some(shown)) = (&focus.part, self.parts.shown.as_mut()) {
            if shown.text == text && shown.part.sql == part.sql {
                shown.part = part.clone();
            }
        }
        self.parts.at = focus.part.map(|part| (text.to_owned(), part));
    }

    /// The part the cursor is in, in the text as it stands.
    #[must_use]
    pub fn part(&self) -> Option<&StatementPart> {
        self.parts
            .at
            .as_ref()
            .filter(|(text, _)| *text == self.text)
            .map(|(_, part)| part)
    }

    /// **What the grid shows of the part at the cursor**: `None` while the
    /// cursor is in no part, or before any part has read, when the grid shows
    /// the whole statement. A part's rows stay shown, under that part's name,
    /// until the rows of the part the cursor is now in land, and while the
    /// part at the cursor and the whole statement are both refused, when they
    /// are that part's own. Two parts with the same query share their rows,
    /// which take the name of the one the cursor is in at once
    /// ([`Self::caret_at`]).
    #[must_use]
    pub fn part_view(&self) -> Option<PartView<'_>> {
        let at = self.part()?;
        // Said only over the whole statement's answer to the text as it
        // stands: while the statement does not read either, as when it is
        // half typed, the last part's rows stay.
        if let Some((key, why)) = &self.parts.refused {
            if key.0 == self.text && key.1 == at.sql {
                if self.current().is_some() {
                    return Some(PartView::Refused(at, why));
                }
                // Another part's rows are not brought back under the name
                // of the part at the cursor: the whole statement's last rows
                // stay instead.
                return self
                    .parts
                    .shown
                    .as_ref()
                    .filter(|shown| same_part(&shown.part, at))
                    .map(PartView::Rows);
            }
        }
        self.parts.shown.as_ref().map(PartView::Rows)
    }

    /// Whether the part's rows the grid shows are drawn faded: rows of the
    /// part at the cursor whose refusal has been said since they were read
    /// (`fade_part_once_said`), kept faded while later edits of it are
    /// read, as a refused statement's last rows are.
    #[must_use]
    pub fn part_faded(&self) -> bool {
        self.parts.stale && matches!(self.part_view(), Some(PartView::Rows(_)))
    }

    /// Fade the shown part's rows once the refusal of the part at the cursor,
    /// which they are the last rows of, is said: after [`REFUSAL_PAUSE`], or
    /// at once when the read was asked for. True when they were whole until
    /// now.
    pub(super) fn fade_part_once_said(&mut self, now: Instant) -> bool {
        let Some(at) = self.part() else {
            return false;
        };
        let refused = self
            .parts
            .refused
            .as_ref()
            .is_some_and(|(key, _)| key.0 == self.text && key.1 == at.sql);
        let theirs = self
            .parts
            .shown
            .as_ref()
            .is_some_and(|shown| same_part(&shown.part, at));
        let said = self.asked
            || self
                .edited
                .is_none_or(|edited| now.saturating_duration_since(edited) >= REFUSAL_PAUSE);
        let fades = !self.parts.stale && refused && theirs && said;
        self.parts.stale |= fades;
        fades
    }

    /// Draw the shown part's rows whole again when the text comes back to
    /// the one they were read in.
    pub(super) fn unfade_part_on_return(&mut self) {
        if self
            .parts
            .shown
            .as_ref()
            .is_some_and(|shown| shown.text == self.text)
        {
            self.parts.stale = false;
        }
    }

    /// Whether a part's read is under way.
    #[must_use]
    pub const fn reading_part(&self) -> bool {
        self.parts.in_flight.is_some() && !self.parts.profiling
    }

    /// Whether the part at the cursor, when there is one, has been read to
    /// its profile or refused.
    #[must_use]
    pub fn part_answered(&self) -> bool {
        self.part().is_none() || (!self.wants_part_read() && self.parts.in_flight.is_none())
    }

    /// Read the part at the cursor now, without waiting out the pause, when
    /// it wants a read.
    pub fn ask_part(&mut self) {
        if self.wants_part_read() {
            self.read_part_now();
        }
    }

    /// Whether the part at the cursor has neither rows nor a refusal, or has
    /// rows whose profile an edit stopped, and is not being read.
    pub(super) fn wants_part_read(&self) -> bool {
        let Some(at) = self.part() else {
            return false;
        };
        let is = |key: &PartKey| key.0 == self.text && key.1 == at.sql;
        let answered = self
            .parts
            .shown
            .as_ref()
            // A profile an edit stopped is read again with its page, as
            // the statement's is when the text comes back to it.
            .is_some_and(|a| {
                a.text == self.text && a.part.sql == at.sql && a.profile != TypedProfile::Stopped
            })
            || self.parts.refused.as_ref().is_some_and(|(key, _)| is(key));
        let being_read = self.parts.in_flight.as_ref().is_some_and(|r| is(&r.key));
        !(answered || being_read)
    }

    /// Start a read of the part at the cursor, once the text has rested for
    /// the pause since its last edit, when the part wants one.
    pub(super) fn tick_part(&mut self, now: Instant) {
        let rested = self
            .edited
            .is_none_or(|edited| now.saturating_duration_since(edited) >= self.pause);
        if rested && self.wants_part_read() {
            self.read_part_now();
        } else if let (Some(at), Some(read)) = (self.part(), &self.parts.in_flight) {
            // Back at a part already read, a read of another part is stopped,
            // so its page does not land over the part at the cursor. A read
            // still profiling the shown part goes on.
            let other = read.key.0 != self.text || read.key.1 != at.sql;
            if other && !self.parts.profiling && !self.wants_part_read() {
                self.stop_part();
            }
        }
    }

    fn read_part_now(&mut self) {
        let Some(part) = self.part().cloned() else {
            return;
        };
        self.stop_part();
        let stop = PreviewStop::default();
        let (send, answer) = channel();
        let (source, text, sql, hooks, wake) = (
            self.source.clone(),
            self.text.clone(),
            part.sql.clone(),
            self.hooks.clone(),
            self.wake.clone(),
        );
        let (over, stopped) = (self.over.clone(), stop.clone());
        let (held, warm) = (Arc::clone(&self.profiles_held), Arc::clone(&self.warm));
        self.workers.retain(|worker| !worker.is_finished());
        self.workers
            .push(crate::window::spawn_worker("typed-sql-part", move || {
                // A part that does not parse reads no table, so it is refused in
                // DuckDB's words before the shared connection is asked for, and
                // the steps loaded for the text that parsed last stay loaded.
                if statement_reading(&sql).is_err() {
                    if let Err(why) = brightfield_engine::read_only_statement(&sql) {
                        let why = PreviewRefusal::Engine(why).to_string();
                        let _ = send.send(PartLanded::Page(Err(why)));
                        wake();
                        return;
                    }
                }
                let of = part_of(&source, &text, &sql);
                let Some(page) = read_part_page(&hooks, &source, &warm, &of, &over, &stopped)
                else {
                    return;
                };
                let read = page.is_ok();
                let _ = send.send(PartLanded::Page(page));
                wake();
                if !read {
                    return;
                }
                if let Some(profile) =
                    profile_rows(&hooks, &source, &warm, &of, &held, &over, &stopped)
                {
                    let _ = send.send(PartLanded::Profile(profile));
                    wake();
                }
            }));
        self.parts.in_flight = Some(PartRead {
            key: (self.text.clone(), part.sql.clone()),
            part,
            stop,
            answer,
        });
        self.parts.profiling = false;
    }

    /// Take a part's page or profile off its worker, if one has landed. True
    /// when one did.
    pub(super) fn poll_parts(&mut self) -> bool {
        let Some(read) = &self.parts.in_flight else {
            return false;
        };
        let landed = match read.answer.try_recv() {
            Ok(landed) => landed,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) if self.parts.profiling => PartLanded::Profile(
                TypedProfile::Failed("the profile's read stopped without an answer".to_string()),
            ),
            Err(TryRecvError::Disconnected) => PartLanded::Page(Err(
                "the preview's read stopped without an answer".to_string(),
            )),
        };
        match landed {
            PartLanded::Page(Ok(page)) => {
                // A refusal goes once another part reads, so coming back to
                // the refused part reads it again.
                self.parts.refused = None;
                self.parts.stale = false;
                self.parts.shown = Some(PartAnswer {
                    text: read.key.0.clone(),
                    part: read.part.clone(),
                    page,
                    profile: TypedProfile::Reading,
                });
                self.parts.profiling = true;
                // A profile quick enough to be sent already is taken now.
                self.poll_parts();
            }
            PartLanded::Page(Err(why)) => {
                // Another part's rows are not kept to come back while this
                // part is edited: the whole statement's stay in their place.
                if self
                    .parts
                    .shown
                    .as_ref()
                    .is_some_and(|shown| !same_part(&shown.part, &read.part))
                {
                    self.parts.shown = None;
                    self.parts.stale = false;
                }
                self.parts.refused = Some((read.key.clone(), why));
                self.parts.in_flight = None;
            }
            PartLanded::Profile(profile) => {
                if let Some(shown) = self.parts.shown.as_mut() {
                    shown.profile = profile;
                }
                self.parts.in_flight = None;
                self.parts.profiling = false;
            }
        }
        true
    }

    /// Stop a part's read under way. A profile stopped before it landed says
    /// so in place of the band.
    pub(super) fn stop_part(&mut self) {
        if let Some(read) = self.parts.in_flight.take() {
            read.stop.stop();
            if self.parts.profiling {
                if let Some(shown) = self.parts.shown.as_mut() {
                    if shown.profile == TypedProfile::Reading {
                        shown.profile = TypedProfile::Stopped;
                    }
                }
            }
        }
        self.parts.profiling = false;
    }

    /// Stop a part's read of text other than `self.text`, as an edit does.
    pub(super) fn stop_part_of_other_text(&mut self) {
        if self
            .parts
            .in_flight
            .as_ref()
            .is_some_and(|read| read.key.0 != self.text)
        {
            self.stop_part();
        }
    }
}

/// Whether `a` and `b` are the same part across an edit: the same CTE or
/// alias, or, for a subquery with no alias, one opening at the same byte.
fn same_part(a: &StatementPart, b: &StatementPart) -> bool {
    a.cte == b.cte && a.name == b.name && (a.name.is_some() || a.span.start == b.span.start)
}

/// The read that makes `part`'s rows, a part of the statement `text`, as a
/// table of `source`: the steps the whole statement reads and theirs, so the
/// shared connection stays open over them as the cursor moves, then the part
/// under a table name of its own.
fn part_of(source: &TypedSource, text: &str, part: &str) -> ProfileOf {
    let tables = statement_reading(text)
        .or_else(|_| statement_reading(part))
        .map(|reading| reading.tables)
        .unwrap_or_default();
    let mut chain = source.chain_reading(&tables);
    let table = free_table_name("typed_part", &source.root_table, &chain);
    chain.push((table.clone(), PreviewOp::Statement(part.to_string())));
    let (root, chain) = source.read_over(chain);
    ProfileOf { root, chain, table }
}

/// The first page of the part `of` makes, on the reader's shared connection,
/// or why it was refused. `None` when it was stopped.
fn read_part_page(
    hooks: &PreviewHooks,
    source: &TypedSource,
    warm: &WarmSlot,
    of: &ProfileOf,
    over: &PreviewStop,
    stop: &PreviewStop,
) -> Option<Result<GridPage, String>> {
    let (upstream, statement) = split_chain(&of.chain, 1);
    let sql = match statement.first() {
        Some((_, PreviewOp::Statement(sql))) => Some(sql.as_str()),
        _ => None,
    };
    let required = source.extensions_for_chain(&of.chain, &[], sql);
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
            let batches = preview.chain_page(statement, PREVIEW_ROWS, stop)?;
            let after = &of.chain[source.load_steps()..];
            Ok((batches, preview.column_sources(&source.root_table, after)))
        },
    ) {
        Ok((batches, sources)) => Some(Ok(crate::data_grid::page_of_hiding(
            &batches,
            &source.shown_by(&sources, &batches),
            &source.raw_columns(),
        ))),
        Err(PreviewRefusal::Superseded) => None,
        Err(refusal) => Some(Err(refusal.to_string())),
    }
}

/// **What the statement form marks at byte `caret` of `text`**, read with
/// `parser`: the part the cursor is in and the query that reads it, the
/// query washed and the expression or name boxed. Text holding more than one
/// statement has no part, since it is refused before it is read.
pub(super) fn focus_at(parser: &duckdb::Connection, text: &str, caret: usize) -> CaretFocus {
    let caret = (0..=caret.min(text.len()))
        .rev()
        .find(|&b| text.is_char_boundary(b))
        .unwrap_or(0);
    let analysis = analyse_cursor(parser, text, caret);
    let token = analysis.active_expr_span.clone();
    if split_statements(text).len() > 1 {
        return CaretFocus {
            part: None,
            clause: None,
            token: None,
        };
    }
    let part = part_at(parser, text, caret, &analysis);
    let clause = part
        .as_ref()
        .map(|part| part.span.clone())
        .or_else(|| analysis.active_select_span.clone());
    CaretFocus {
        part,
        clause,
        token,
    }
}

/// The part of `text` innermost around byte `caret`, given `analysis`, the
/// whole statement's reading at it.
fn part_at(
    parser: &duckdb::Connection,
    text: &str,
    caret: usize,
    analysis: &CursorAnalysis,
) -> Option<StatementPart> {
    let brackets = bracketed_queries_around(text, caret);
    let innermost = trimmed(text, brackets.last()?.clone());
    // A CTE of the statement's own `WITH`, read as the step editor reads it.
    if brackets.len() == 1 {
        if let Some(cte) = analysis.ctes.iter().find(|cte| cte.body_span == innermost) {
            return Some(StatementPart {
                name: Some(cte.name.clone()),
                cte: true,
                sql: analysis.preview_sql.trim().to_string(),
                span: innermost,
            });
        }
    }
    // The CTEs in reach at the cursor at each query from the statement's
    // outwards in, each from the text of its own query, with whether that
    // query's `WITH` is recursive; and the CTE whose body the innermost query
    // is, when it is one.
    let mut levels: Vec<(Vec<Range<usize>>, bool)> = vec![(
        ctes_before_caret(analysis)
            .into_iter()
            .map(|cte| cte.span)
            .collect(),
        opens_with_recursive(text),
    )];
    let mut named_cte: Option<(String, Range<usize>)> = None;
    for query in &brackets[..brackets.len() - 1] {
        let level = analyse_cursor(parser, &text[query.clone()], caret - query.start);
        let at = |span: &Range<usize>| query.start + span.start..query.start + span.end;
        levels.push((
            ctes_before_caret(&level)
                .iter()
                .map(|cte| at(&cte.span))
                .collect(),
            opens_with_recursive(&text[query.clone()]),
        ));
        if let Some(cte) = level
            .ctes
            .iter()
            .find(|cte| at(&cte.body_span) == innermost)
        {
            named_cte = Some((cte.name.clone(), at(&cte.span)));
        }
    }
    // A CTE of a subquery's `WITH` is read as the statement's own are: with
    // itself among its query's CTEs, then `SELECT *` from it, so a recursive
    // one names itself.
    let mut sql = match &named_cte {
        Some((name, span)) => {
            if let Some((ctes, _)) = levels.last_mut() {
                ctes.push(span.clone());
            }
            format!("SELECT * FROM {}", quoted(name))
        }
        None => text[innermost.clone()].to_string(),
    };
    // Each query's CTEs make a `WITH` of their own around what is inside
    // it, so a name one shadows resolves as it does in the statement and a
    // `WITH` is recursive where it was written so. One `WITH` cannot follow
    // another, so an inner one is read from inside brackets, on a line of
    // its own, past a comment it may end in.
    for (ctes, recursive) in levels.iter().rev() {
        if ctes.is_empty() {
            continue;
        }
        let inner = if opens_with_with(&sql) {
            format!("SELECT * FROM (\n{sql}\n)")
        } else {
            sql
        };
        let listed: Vec<&str> = ctes.iter().map(|span| &text[span.clone()]).collect();
        let with = if *recursive { "WITH RECURSIVE" } else { "WITH" };
        sql = format!("{with} {}\n{inner}", listed.join(",\n"));
    }
    let cte = named_cte.is_some();
    let name = match named_cte {
        Some((name, _)) => Some(name),
        None => alias_after(text, brackets.last()?.end),
    };
    Some(StatementPart {
        name,
        cte,
        sql,
        span: innermost,
    })
}

/// The first two words of `query`'s code, past its comments.
fn first_words(query: &str) -> Vec<String> {
    lex_sql(query)
        .into_iter()
        .filter(|t| {
            !matches!(
                t.kind,
                SqlTokenKind::LineComment | SqlTokenKind::BlockComment
            )
        })
        .take(2)
        .map(|t| query[t.span].to_ascii_lowercase())
        .collect()
}

/// Whether `query` opens with a `WITH`.
fn opens_with_with(query: &str) -> bool {
    first_words(query).first().is_some_and(|w| w == "with")
}

/// Whether `query` opens with `WITH RECURSIVE`.
fn opens_with_recursive(query: &str) -> bool {
    first_words(query) == ["with", "recursive"]
}

/// `name` as a quoted identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `range` of `text` without the whitespace at either end.
fn trimmed(text: &str, range: Range<usize>) -> Range<usize> {
    let inside = &text[range.clone()];
    let start = range.start + (inside.len() - inside.trim_start().len());
    let end = range.end - (inside.len() - inside.trim_end().len());
    start..end.max(start)
}

/// The alias written after the bracket that closes at byte `close` of
/// `text`: the name after it, with or without `AS`.
fn alias_after(text: &str, close: usize) -> Option<String> {
    let mut after = lex_sql(text).into_iter().filter(|t| {
        t.span.start > close
            && !matches!(
                t.kind,
                SqlTokenKind::LineComment | SqlTokenKind::BlockComment
            )
    });
    let mut next = after.next()?;
    let said_as = text[next.span.clone()].eq_ignore_ascii_case("as");
    if said_as {
        next = after.next()?;
    }
    let word = &text[next.span];
    match next.kind {
        SqlTokenKind::Identifier => Some(word.to_string()),
        // After `AS`, a word DuckDB also reads as a keyword, such as `first`,
        // names the subquery; without it, a keyword is the next clause's.
        SqlTokenKind::Keyword if said_as => Some(word.to_string()),
        SqlTokenKind::QuotedIdentifier => {
            // An alias still being typed has no closing quote yet.
            let inner = word
                .strip_prefix('"')
                .and_then(|w| w.strip_suffix('"'))
                .map(|w| w.replace("\"\"", "\""))
                .or_else(|| {
                    word.strip_prefix('`')
                        .and_then(|w| w.strip_suffix('`'))
                        .map(str::to_string)
                });
            inner.filter(|w| !w.is_empty())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is at the `|` of `marked`.
    fn at(marked: &str) -> CaretFocus {
        let caret = marked.find('|').expect("a cursor");
        let parser = duckdb::Connection::open_in_memory().expect("a parser");
        focus_at(&parser, &marked.replace('|', ""), caret)
    }

    #[test]
    fn the_statements_own_query_is_no_part() {
        let focus = at("with a as (select 1 as x) select x from a|");
        assert_eq!(focus.part, None);
        assert!(focus.clause.is_some(), "the statement's query is washed");
        assert_eq!(
            at("select house_age from t where house_age > 2|").part,
            None
        );
    }

    #[test]
    fn a_cte_is_read_through_the_ctes_before_it_and_named() {
        let text = "with a as (select 1 as x), b as (select x + 1 as y from a|) select y from b";
        let part = at(text).part.expect("a part");
        assert_eq!(part.name.as_deref(), Some("b"));
        assert!(part.cte);
        assert_eq!(
            part.sql,
            "WITH a as (select 1 as x), b as (select x + 1 as y from a) SELECT * FROM b"
        );
        let plain = text.replace('|', "");
        assert_eq!(&plain[part.span.clone()], "select x + 1 as y from a");
        assert_eq!(
            part.line(),
            "Previewing b, the part of the statement at the cursor"
        );
    }

    #[test]
    fn a_subquery_is_read_after_the_ctes_in_reach_and_named_by_its_alias() {
        let part = at("with a as (select 1 as x) select * from (select x fr|om a) as sub")
            .part
            .expect("a part");
        assert_eq!(part.name.as_deref(), Some("sub"));
        assert!(!part.cte);
        assert_eq!(part.sql, "WITH a as (select 1 as x)\nselect x from a");

        let unnamed = at("select * from t where x in (select x from u wh|ere y > 1)")
            .part
            .expect("a part");
        assert_eq!(unnamed.name, None);
        assert_eq!(unnamed.sql, "select x from u where y > 1");
        assert_eq!(unnamed.line(), "Previewing the subquery at the cursor");
        assert_eq!(
            unnamed.refused_line("Binder Error: no column y"),
            "Cannot preview the subquery on its own, so the whole statement is shown: \
             Binder Error: no column y"
        );
    }

    #[test]
    fn a_subquery_inside_a_cte_reads_only_the_ctes_before_that_one() {
        let part = at(
            "with a as (select 1 as x), b as (select * from (select x from a|) s), \
             c as (select 2) select * from b",
        )
        .part
        .expect("a part");
        assert_eq!(part.name.as_deref(), Some("s"));
        assert_eq!(part.sql, "WITH a as (select 1 as x)\nselect x from a");
    }

    #[test]
    fn a_cte_of_a_subquery_is_named_and_reads_the_ctes_around_it() {
        let part = at("with a as (select 1 as x) \
             select * from (with inner_q as (select x from a|) select * from inner_q) t")
        .part
        .expect("a part");
        assert_eq!(part.name.as_deref(), Some("inner_q"));
        assert!(part.cte);
        assert_eq!(
            part.sql,
            "WITH a as (select 1 as x)\nSELECT * FROM (\nWITH inner_q as (select x from a)\n\
             SELECT * FROM \"inner_q\"\n)"
        );
    }

    #[test]
    fn a_part_of_the_statement_reads_on_its_own() {
        let conn = duckdb::Connection::open_in_memory().expect("a database");
        conn.execute_batch("create table t as select range as x, range % 3 as g from range(10)")
            .expect("a table");
        for marked in [
            "with a as (select x from t where x > 6|), b as (select count(*) from a) select * from b",
            "with a as (select x from t) select * from (select x from a where x < 3|) s",
            "select * from t where g in (select g from t where x = 4|)",
            "with a as (select x from t) select * from (with b as (select x from a) select * from b|) s",
            "with recursive r as (select 1 as x union all select x + 1 from r where x < 5) \
             select * from (select x from r|) s",
            "select * from (with recursive q as \
             (select 1 as x union all select x + 1 from q where x < 3|) select * from q) s",
            "with a as (select x from t) \
             select * from (with a as (select x + 1 as x from a|) select * from a) s",
            "with a as (select x from t limit 3) select * from (with recursive q as \
             (select x from a union all select x + 1 from q where x < 3|) select * from q) s",
        ] {
            let part = at(marked).part.expect("a part");
            let rows: i64 = conn
                .query_row(&format!("select count(*) from ({})", part.sql), [], |r| {
                    r.get(0)
                })
                .unwrap_or_else(|e| panic!("{marked}: {} does not read: {e}", part.sql));
            assert!(rows > 0, "{marked}");
        }
    }

    #[test]
    fn a_subquery_with_its_own_with_reads_inside_brackets_after_the_outer_ctes() {
        let part = at("with a as (select 1 as x) \
             select * from (with b as (select x from a) select * from b|) t")
        .part
        .expect("a part");
        assert_eq!(part.name.as_deref(), Some("t"));
        assert_eq!(
            part.sql,
            "WITH a as (select 1 as x)\nSELECT * FROM (\nwith b as (select x from a) select * from b\n)"
        );
    }

    #[test]
    fn a_recursive_with_stays_recursive() {
        let part = at(
            "with recursive r as (select 1 as x union all select x + 1 from r where x < 5) \
             select * from (select x from r|) s",
        )
        .part
        .expect("a part");
        assert!(
            part.sql.starts_with("WITH RECURSIVE r as ("),
            "{}",
            part.sql
        );

        let nested = at("select * from (with recursive q as \
             (select 1 as x union all select x + 1 from q where x < 3|) select * from q) t")
        .part
        .expect("a part");
        assert_eq!(nested.name.as_deref(), Some("q"));
        assert!(
            nested.sql.starts_with("WITH RECURSIVE q as ("),
            "{}",
            nested.sql
        );
        assert!(
            nested.sql.ends_with("SELECT * FROM \"q\""),
            "{}",
            nested.sql
        );
    }

    #[test]
    fn a_part_opening_with_a_comment_or_values_is_found() {
        let line = at("with a as (\n-- clean rows\nselect x from t|) select count(*) from a")
            .part
            .expect("a part after a line comment");
        assert_eq!(line.name.as_deref(), Some("a"));
        let block = at("select * from (/* the old ones */ select x from t|) old")
            .part
            .expect("a part after a block comment");
        assert_eq!(block.name.as_deref(), Some("old"));
        let values = at("select * from (values (1), (2|)) v(x)")
            .part
            .expect("values");
        assert_eq!(values.name.as_deref(), Some("v"));
        assert_eq!(
            at("select count(x|) from t").part,
            None,
            "a call is no part"
        );
        assert_eq!(
            at("select * from t where x in (1, 2|)").part,
            None,
            "nor a list"
        );
    }

    #[test]
    fn an_alias_is_read_as_written_and_an_unfinished_one_is_none() {
        let name = |marked: &str| at(marked).part.expect("a part").name;
        assert_eq!(
            name(r#"select * from (select 1|) as "by age""#).as_deref(),
            Some("by age")
        );
        assert_eq!(
            name("select * from (select 1|) as first").as_deref(),
            Some("first")
        );
        assert_eq!(name("select * from (select 1|) order by 1"), None);
        assert_eq!(name(r#"select * from (select 1|) ""#), None);
        assert_eq!(name("select * from (select 1|) \"\u{e9}"), None);
    }

    #[test]
    fn more_than_one_statement_has_no_part() {
        let focus = at("select 1; select * from (select 2|)");
        assert_eq!(focus, CaretFocus::default());
    }
}
