//! **The names offered for the word being typed** on the statement form: the
//! Protocol's tables where a table is named, and the columns of the tables the
//! statement reads anywhere else.
//!
//! Which names fit comes from [`brightfield_engine::analyse_cursor`], the
//! reading the step editor completes from. DuckDB's own `sql_auto_complete` is
//! not used: it also offers columns of tables the statement does not read. Functions and keywords are left out, so
//! Enter and Esc keep their own meaning on the form unless a name fits.
//!
//! A table's columns come from the connection the form's reads share, which
//! holds the table loaded. The columns of a step's table are not known until
//! that step has run there, so a worker opens the connection over it, as the
//! read of the statement would, and the columns are kept until the form
//! closes. Where that fails nothing is offered, and the statement's own read
//! says why under the text.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use brightfield_engine::{
    analyse_cursor, complete_sql_in_context, lex_sql, CompletionKind, CompletionScope, CteSpan,
    CursorAnalysis, PreviewRefusal, PreviewStop, SqlCompletionItem, SqlToken, SqlTokenKind,
    WarmSchema, PREVIEW_FILE_LIMIT_BYTES,
};

use super::{on_warm, TypedReads, TypedSource, WarmAsk};
use crate::generated::{step_produced_table, StepEffect};

/// The names that fit the word at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamesOffered {
    /// The bytes of the statement an accepted name takes the place of.
    pub span: Range<usize>,
    /// The names, best first; never empty.
    pub items: Vec<SqlCompletionItem>,
    /// When completing a qualified column (`alias.col` or `table.col`), the
    /// resolved target table name so completion rows resolve marks per table.
    pub qualifier_table: Option<String>,
}

/// A table's columns, each a name and its DuckDB type.
type Columns = Vec<(String, String)>;

/// The parser the statement is read at the caret with: opened on a worker,
/// since opening a DuckDB takes longer than a frame has.
#[derive(Default)]
enum Parser {
    #[default]
    Shut,
    Opening(Receiver<Option<duckdb::Connection>>),
    Open(duckdb::Connection),
    /// It would not open, so no names are offered.
    Failed,
}

/// Columns being read on a worker, for the tables of `of`.
struct Loading {
    of: BTreeSet<String>,
    stop: PreviewStop,
    answer: Receiver<Result<Vec<(String, Columns)>, PreviewRefusal>>,
}

/// The statement, caret and whether names were asked for, and the answer.
type Answered = ((String, usize, bool), Option<NamesOffered>);

impl Names {
    /// The parser, once it has opened.
    pub(super) const fn parser(&self) -> Option<&duckdb::Connection> {
        match &self.parser {
            Parser::Open(parser) => Some(parser),
            _ => None,
        }
    }
}

/// What a reader keeps to offer names with.
#[derive(Default)]
pub(super) struct Names {
    parser: Parser,
    /// The columns of each table read so far, by its name in lower case.
    columns: BTreeMap<String, Columns>,
    /// The sets of tables whose columns could not be read, not tried again.
    failed: BTreeSet<BTreeSet<String>>,
    loading: Option<Loading>,
    /// The last question and its answer, while nothing it was worked out from
    /// has changed: the form asks on every frame it draws the names.
    last: Option<Answered>,
}

impl TypedReads {
    /// **The names that fit the word ending at byte `caret` of `text`**, or
    /// `None` when no name fits yet. A call that needs columns not read so far
    /// starts reading them, and the form is woken when they land.
    ///
    /// Unless `asked` for, names are offered only once a letter of one is
    /// typed, or the dot after its table, and not for a whole name or a
    /// keyword.
    pub fn names_at(&mut self, text: &str, caret: usize, asked: bool) -> Option<NamesOffered> {
        self.poll_names();
        if let Some(((t, c, a), offered)) = &self.names.last {
            if t == text && *c == caret && *a == asked {
                return offered.clone();
            }
        }
        if !takes_a_name(text, caret, asked) {
            return None;
        }
        self.open_parser();
        let Parser::Open(parser) = &self.names.parser else {
            return None;
        };
        let at = InnermostQuery::around(parser, &as_if_finished(text, caret), caret);
        let offered = self.offered_from(text, &at, asked);
        self.names.last = Some(((text.to_owned(), caret, asked), offered.clone()));
        offered
    }

    /// Whether a worker is opening the parser or reading columns names are
    /// offered from.
    #[must_use]
    pub const fn names_pending(&self) -> bool {
        matches!(self.names.parser, Parser::Opening(_)) || self.names.loading.is_some()
    }

    fn offered_from(
        &mut self,
        text: &str,
        at: &InnermostQuery,
        asked: bool,
    ) -> Option<NamesOffered> {
        let tables = readable_tables(&self.source);
        let (analysis, seen) = (&at.analysis, &at.ctes);
        let named = |name: &str| {
            let hidden = seen.iter().any(|cte| cte.name.eq_ignore_ascii_case(name));
            (!hidden && tables.iter().any(|t| t.eq_ignore_ascii_case(name)))
                .then(|| name.to_lowercase())
        };
        let wanted: BTreeSet<String> = match &analysis.completion_scope {
            CompletionScope::TableRef => BTreeSet::new(),
            CompletionScope::QualifiedColumn { qualifier } => named(
                analysis
                    .aliases
                    .get(&qualifier.to_ascii_lowercase())
                    .unwrap_or(qualifier),
            )
            .into_iter()
            .collect(),
            CompletionScope::Expression {
                tables_in_scope, ..
            } => tables_in_scope.iter().filter_map(|t| named(t)).collect(),
        };
        if wanted.iter().any(|t| !self.names.columns.contains_key(t)) {
            // Read with every table the statement reads, so its own read finds
            // the connection open over the same steps.
            let mut of: BTreeSet<String> = at
                .statement_reads
                .iter()
                .map(|t| t.to_lowercase())
                .filter(|t| tables.iter().any(|known| known.eq_ignore_ascii_case(t)))
                .collect();
            of.extend(wanted.iter().cloned());
            self.load_columns(of);
        }
        let is_table_ref = analysis.completion_scope == CompletionScope::TableRef;
        let schema = WarmSchema {
            tables: tables
                .iter()
                .filter(|t| is_table_ref || wanted.contains(&t.to_lowercase()))
                .map(|t| {
                    let columns = self.names.columns.get(&t.to_lowercase());
                    (t.clone(), columns.cloned().unwrap_or_default())
                })
                .collect(),
            functions: Vec::new(),
        };
        let span = at.start + analysis.prefix_span.start..at.start + analysis.prefix_span.end;
        let prefix = text.get(span.clone())?;
        let mut items = complete_sql_in_context(
            &analysis.completion_scope,
            prefix,
            &schema,
            seen,
            &analysis.aliases,
        );
        items.retain(|item| {
            matches!(
                item.kind,
                CompletionKind::Table | CompletionKind::Cte | CompletionKind::Column
            )
        });
        if !asked && items.iter().any(|i| i.label.eq_ignore_ascii_case(prefix)) {
            return None;
        }
        for item in &mut items {
            // How many columns a table has is said once they have been read.
            if item.kind == CompletionKind::Table
                && !self.names.columns.contains_key(&item.label.to_lowercase())
            {
                item.detail = None;
            }
        }
        let qualifier_table = match &analysis.completion_scope {
            CompletionScope::QualifiedColumn { qualifier } => Some(
                analysis
                    .aliases
                    .get(&qualifier.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| qualifier.clone()),
            ),
            _ => None,
        };
        (!items.is_empty()).then_some(NamesOffered {
            span,
            items,
            qualifier_table,
        })
    }

    /// Build a relation-aware [`crate::column_mark::ColumnMarkIndex`] for the
    /// statement card from the tables `text` reads (starting a background load
    /// for any readable Protocol step tables not cached yet), applying
    /// `loaded_facts`'s FineType labels and coordinate-pair metadata to
    /// `self.source.root_table`.
    pub fn column_marks_for(
        &mut self,
        text: &str,
        loaded_facts: &crate::column_header::ColumnBandFacts,
    ) -> crate::column_mark::ColumnMarkIndex {
        self.poll_names();
        let tables = readable_tables(&self.source);
        let referenced: Vec<String> = crate::column_mark::sql_referenced_tables(text)
            .into_iter()
            .filter(|name| tables.iter().any(|known| known.eq_ignore_ascii_case(name)))
            .collect();
        let missing: BTreeSet<String> = referenced
            .iter()
            .filter(|name| !self.names.columns.contains_key(*name))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let of: BTreeSet<String> = referenced.iter().cloned().collect();
            self.load_columns(of);
        }

        let root_lower = self.source.root_table.to_ascii_lowercase();
        let mut index = crate::column_mark::ColumnMarkIndex::new();
        let mut root_marks: BTreeMap<String, crate::column_mark::ColumnMark> = BTreeMap::new();
        for fact in loaded_facts.columns() {
            let mark = crate::column_mark::ColumnMark::from_facts_bare(fact);
            root_marks.insert(fact.column.to_ascii_lowercase(), mark.clone());
            index.insert_for_table(&root_lower, mark);
        }
        if let Some(root_cols) = self.names.columns.get(&root_lower) {
            for (name, ty) in root_cols {
                let key = name.to_ascii_lowercase();
                if let std::collections::btree_map::Entry::Vacant(slot) = root_marks.entry(key) {
                    let mark = crate::column_mark::ColumnMark::from_storage(name, ty);
                    slot.insert(mark.clone());
                    index.insert_for_table(&root_lower, mark);
                }
            }
        }
        for (table_name, cols) in &self.names.columns {
            if *table_name == root_lower {
                continue;
            }
            for (name, ty) in cols {
                index.insert_for_table(
                    table_name,
                    crate::column_mark::ColumnMark::from_storage(name, ty),
                );
            }
        }

        if referenced.is_empty() {
            for mark in root_marks.into_values() {
                index.insert(mark);
            }
        } else {
            let mut unqualified: BTreeMap<String, Option<crate::column_mark::ColumnMark>> =
                BTreeMap::new();
            for table in &referenced {
                if *table == root_lower {
                    for (key, mark) in &root_marks {
                        match unqualified.get(key) {
                            None => {
                                unqualified.insert(key.clone(), Some(mark.clone()));
                            }
                            Some(Some(prev))
                                if prev.kind == mark.kind
                                    && prev.glyph.name() == mark.glyph.name() => {}
                            Some(_) => {
                                unqualified.insert(key.clone(), None);
                            }
                        }
                    }
                } else if let Some(cols) = self.names.columns.get(table) {
                    for (name, ty) in cols {
                        let mark = crate::column_mark::ColumnMark::from_storage(name, ty);
                        let key = name.to_ascii_lowercase();
                        match unqualified.get(&key) {
                            None => {
                                unqualified.insert(key, Some(mark));
                            }
                            Some(Some(prev))
                                if prev.kind == mark.kind
                                    && prev.glyph.name() == mark.glyph.name() => {}
                            Some(_) => {
                                unqualified.insert(key, None);
                            }
                        }
                    }
                }
            }
            for mark in unqualified.into_values().flatten() {
                index.insert(mark);
            }
        }
        index
    }

    /// Start opening the parser, when that has not been started.
    pub(super) fn open_parser(&mut self) {
        if !matches!(self.names.parser, Parser::Shut) {
            return;
        }
        let (send, answer) = channel();
        let wake = self.wake.clone();
        self.workers
            .push(crate::window::spawn_worker("typed-sql-parser", move || {
                let _ = send.send(duckdb::Connection::open_in_memory().ok());
                wake();
            }));
        self.names.parser = Parser::Opening(answer);
    }

    /// Read the columns of the tables `of` on a worker, unless they are being
    /// read or could not be. Columns being read for other tables are dropped.
    fn load_columns(&mut self, of: BTreeSet<String>) {
        if self.names.failed.contains(&of)
            || self
                .names
                .loading
                .as_ref()
                .is_some_and(|loading| of.is_subset(&loading.of))
        {
            return;
        }
        if let Some(old) = self.names.loading.take() {
            old.stop.stop();
        }
        let stop = PreviewStop::default();
        let (send, answer) = channel();
        let (source, hooks, wake) = (self.source.clone(), self.hooks.clone(), self.wake.clone());
        let (slot, over) = (Arc::clone(&self.warm), self.over.clone());
        let (tables, stopped) = (of.iter().cloned().collect::<Vec<_>>(), stop.clone());
        self.workers.retain(|worker| !worker.is_finished());
        self.workers.push(crate::window::spawn_worker(
            "typed-sql-columns",
            move || {
                let (root, upstream) = source.read_over(source.chain_reading(&tables));
                let required = source.extensions_for_chain(&upstream, &[], None);
                let hidden = source.raw_columns();
                let read = on_warm(
                    &WarmAsk {
                        hooks: &hooks,
                        slot: &slot,
                        source: &source,
                        root: &root,
                        upstream: &upstream,
                        required_extensions: &required,
                        over: &over,
                        stop: &stopped,
                        only_if_empty: false,
                        file_limit: PREVIEW_FILE_LIMIT_BYTES,
                    },
                    |preview| Ok(preview.table_columns()),
                );
                let _ = send.send(read.map(|mut held| {
                    held.retain(|(name, _)| tables.contains(&name.to_lowercase()));
                    for (_, columns) in &mut held {
                        columns.retain(|(column, _)| !hidden.contains(column));
                    }
                    held
                }));
                wake();
            },
        ));
        self.names.loading = Some(Loading { of, stop, answer });
    }

    /// Stop reading the columns of a table `self.text` no longer names, so the
    /// read of the text does not wait behind steps it does not need.
    pub(super) fn stop_unwanted_names(&mut self) {
        let text = self.text.to_lowercase();
        if let Some(loading) = self
            .names
            .loading
            .take_if(|loading| loading.of.iter().any(|t| !text.contains(t.as_str())))
        {
            loading.stop.stop();
            self.names.last = None;
        }
    }

    /// Stop reading columns, as the reader is dropped.
    pub(super) fn stop_names(&mut self) {
        if let Some(loading) = self.names.loading.take() {
            loading.stop.stop();
        }
    }

    /// Take the parser and any columns a worker has finished with. True when
    /// there were some.
    pub(super) fn poll_names(&mut self) -> bool {
        let mut landed = false;
        if let Parser::Opening(answer) = &self.names.parser {
            let opened = match answer.try_recv() {
                Ok(parser) => Some(parser),
                Err(TryRecvError::Disconnected) => Some(None),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(parser) = opened {
                self.names.parser = parser.map_or(Parser::Failed, Parser::Open);
                landed = true;
            }
        }
        let Some(loading) = &self.names.loading else {
            return landed;
        };
        let read = match loading.answer.try_recv() {
            Ok(read) => read.ok(),
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => return landed,
        };
        let of = self.names.loading.take().map(|l| l.of).unwrap_or_default();
        for (name, columns) in read.into_iter().flatten() {
            self.names.columns.insert(name.to_lowercase(), columns);
        }
        // Refused, or made without a table it was to make: not tried again.
        if of.iter().any(|t| !self.names.columns.contains_key(t)) {
            self.names.failed.insert(of);
        }
        self.names.last = None;
        true
    }
}

/// The tables a statement read against `source` may name, each once: the
/// loaded table, those its steps make, and the model's others. An operator
/// step's table is made only by a Run, so no preview can read it.
fn readable_tables(source: &TypedSource) -> Vec<String> {
    let made = source
        .steps
        .iter()
        .filter(|step| {
            !matches!(
                step.effect,
                StepEffect::Operator { .. } | StepEffect::Command
            )
        })
        .filter_map(step_produced_table);
    let others = source.file_roots.iter().map(|(name, _)| name.clone());
    let mut tables: Vec<String> = Vec::new();
    for name in std::iter::once(source.root_table.clone())
        .chain(made)
        .chain(others)
    {
        if !tables.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            tables.push(name);
        }
    }
    tables
}

/// The query the caret is in: the statement, or the subquery or CTE innermost
/// around the caret. DuckDB's parse tree does not say where a subquery's
/// `SELECT` stands, so the queries are told apart by their brackets and each is
/// analysed as a statement of its own.
struct InnermostQuery {
    /// Where the query starts in the statement: what the spans of
    /// [`Self::analysis`] are counted from.
    start: usize,
    analysis: CursorAnalysis,
    /// The CTEs in reach at the caret, those of the queries around this one
    /// among them. A CTE sees those written before it.
    ctes: Vec<CteSpan>,
    /// The tables the whole statement reads.
    statement_reads: BTreeSet<String>,
}

impl InnermostQuery {
    fn around(parser: &duckdb::Connection, text: &str, caret: usize) -> Self {
        let mut analysis = analyse_cursor(parser, text, caret);
        let statement_reads = analysis.query_read_tables.clone();
        let mut ctes = ctes_before_caret(&analysis);
        let mut start = 0;
        for query in bracketed_queries_around(text, caret) {
            start = query.start;
            analysis = analyse_cursor(parser, &text[query], caret - start);
            ctes.extend(ctes_before_caret(&analysis));
        }
        if let CompletionScope::Expression { ctes_in_scope, .. } = &mut analysis.completion_scope {
            *ctes_in_scope = ctes.iter().map(|cte| cte.name.clone()).collect();
        }
        Self {
            start,
            analysis,
            ctes,
            statement_reads,
        }
    }
}

/// The CTEs of one query that are in reach at its caret.
pub(super) fn ctes_before_caret(analysis: &CursorAnalysis) -> Vec<CteSpan> {
    let within = analysis
        .active_cte
        .as_ref()
        .and_then(|active| analysis.ctes.iter().position(|c| c.name == *active));
    analysis.ctes[..within.unwrap_or(analysis.ctes.len())].to_vec()
}

/// The text inside each pair of brackets that holds a query and byte `caret`,
/// outermost first.
pub(super) fn bracketed_queries_around(text: &str, caret: usize) -> Vec<Range<usize>> {
    let tokens = lex_sql(text);
    let is = |t: &SqlToken, word: &str| text[t.span.clone()].eq_ignore_ascii_case(word);
    let mut open: Vec<usize> = Vec::new();
    let mut around = Vec::new();
    for (n, token) in tokens.iter().enumerate() {
        if is(token, "(") {
            open.push(n);
        } else if is(token, ")") {
            let Some(from) = open.pop() else {
                continue;
            };
            let inside = tokens[from].span.end..token.span.start;
            // The first word past any comment opens the query; `values` only
            // before a bracket, since a column may be named `values`.
            let mut code = tokens[from + 1..].iter().filter(|t| {
                !matches!(
                    t.kind,
                    SqlTokenKind::LineComment | SqlTokenKind::BlockComment
                )
            });
            let (first, second) = (code.next(), code.next());
            let holds_a_query = first.is_some_and(|first| {
                ["select", "from", "with"]
                    .iter()
                    .any(|word| is(first, word))
                    || (is(first, "values") && second.is_some_and(|t| is(t, "(")))
            });
            if holds_a_query && inside.start <= caret && caret <= inside.end {
                around.push(inside);
            }
        }
    }
    around.reverse();
    around
}

/// `text` as it would be once the part being typed is finished, so it parses
/// and the names in reach at the caret can be told: a word stands at the caret
/// where none is typed, each bracket left open is closed at the end, and a
/// `with` that has no statement after its CTEs yet is given one. The text up to
/// byte `caret` is unchanged.
fn as_if_finished(text: &str, caret: usize) -> String {
    let word = |t: &SqlToken| matches!(t.kind, SqlTokenKind::Identifier | SqlTokenKind::Keyword);
    let tokens = lex_sql(text);
    let mut finished = text.to_owned();
    if !tokens
        .iter()
        .any(|t| word(t) && t.span.start < caret && caret <= t.span.end)
    {
        finished.insert_str(caret, "x ");
    }
    let (mut open, mut has_body) = (0_usize, false);
    for token in &tokens {
        match &text[token.span.clone()] {
            "(" => open += 1,
            ")" => open = open.saturating_sub(1),
            w if open == 0 && word(token) => {
                has_body |= w.eq_ignore_ascii_case("select") || w.eq_ignore_ascii_case("from");
            }
            _ => {}
        }
    }
    if open > 0 {
        // On a line of its own, past a comment the text may end in.
        finished.push('\n');
        finished.push_str(&")".repeat(open));
        if !has_body {
            finished.push_str(" select 1");
        }
    }
    finished
}

/// Whether a table's or column's name can go at byte `caret` of `text`, read
/// from its tokens alone.
fn takes_a_name(text: &str, caret: usize, asked: bool) -> bool {
    let tokens = lex_sql(text);
    let word = |t: &SqlToken| matches!(t.kind, SqlTokenKind::Identifier | SqlTokenKind::Keyword);
    let at_caret = tokens
        .iter()
        .find(|t| t.span.start < caret && caret <= t.span.end);
    // Inside a word, a string, a number or a comment, or at the end of one
    // that is not a word, no name is being typed.
    if at_caret.is_some_and(|t| {
        caret < t.span.end
            || !(word(t) || matches!(t.kind, SqlTokenKind::Punct | SqlTokenKind::Operator))
    }) {
        return false;
    }
    let typed = at_caret.filter(|t| word(t));
    let start = typed.map_or(caret, |t| t.span.start);
    let mut before = tokens
        .iter()
        .rev()
        .filter(|t| {
            t.span.end <= start
                && !matches!(
                    t.kind,
                    SqlTokenKind::LineComment | SqlTokenKind::BlockComment
                )
        })
        .map(|t| (t.kind, &text[t.span.clone()]));
    match before.next() {
        // The column of the table before the dot, where any word may be one.
        // The dot of a number has no table before it.
        Some((_, ".")) => {
            return before.next().is_some_and(|(kind, _)| {
                matches!(
                    kind,
                    SqlTokenKind::Identifier
                        | SqlTokenKind::QuotedIdentifier
                        | SqlTokenKind::Keyword
                )
            })
        }
        // What follows a name, a value, a bracket or AS is a name of the
        // writer's own, or a keyword.
        Some((
            SqlTokenKind::Identifier
            | SqlTokenKind::QuotedIdentifier
            | SqlTokenKind::Number
            | SqlTokenKind::String
            | SqlTokenKind::DollarString,
            _,
        ))
        | Some((_, ")")) => return false,
        Some((_, w)) if w.eq_ignore_ascii_case("as") => return false,
        _ => {}
    }
    asked || typed.is_some_and(|t| t.kind == SqlTokenKind::Identifier)
}

#[cfg(test)]
mod tests {
    use super::{as_if_finished, takes_a_name};

    /// Whether a name goes at the `|` of `marked`.
    fn at(marked: &str, asked: bool) -> bool {
        let caret = marked.find('|').expect("a caret");
        takes_a_name(&marked.replace('|', ""), caret, asked)
    }

    #[test]
    fn a_name_goes_where_a_table_or_column_may_be_written() {
        for text in [
            "select hou|",
            "select * from cal|",
            "select t.| from trips t",
            "select t.date| from trips t",
            "select a, b| from t",
            "select * from t where not a|",
        ] {
            assert!(at(text, false), "{text}");
        }
        assert!(at("select | from t", true), "asked for with nothing typed");
    }

    #[test]
    fn no_name_goes_in_an_alias_a_literal_a_comment_or_a_keyword() {
        for text in [
            "select count(*) as n|",
            "select count(*) n|",
            "select * from trips t|",
            "select 'cal|' from t",
            "select 'a.|' from t",
            "select * from t where a > 28|",
            "select * from t where a > 2.|",
            "select 1 -- cal|",
            "select \"cal|",
            "select ho|use from t",
        ] {
            assert!(!at(text, false), "{text}");
            assert!(!at(text, true), "{text}, asked for");
        }
        assert!(!at("select * from t order by a desc|", false));
        assert!(!at("select | from t", false));
    }

    #[test]
    fn a_statement_being_typed_is_finished_around_the_caret() {
        for (typed, finished) in [
            ("select a from t where b", "select a from t where b"),
            ("select a from t where ", "select a from t where x "),
            (
                "select a from t where b > (select max(c",
                "select a from t where b > (select max(c\n))",
            ),
            (
                "with u as (select a from t where b",
                "with u as (select a from t where b\n) select 1",
            ),
        ] {
            assert_eq!(as_if_finished(typed, typed.len()), finished);
        }
    }
}
