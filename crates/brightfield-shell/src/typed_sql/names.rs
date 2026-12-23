//! **The names offered for the word being typed** on the statement form: the
//! Protocol's tables where a table is named, and the columns of the tables the
//! statement reads anywhere else.
//!
//! Which names fit comes from [`brightfield_engine::analyse_cursor`], the
//! reading the step editor completes from. DuckDB's own `sql_auto_complete` is
//! not used: it offers the columns of every table it holds, those the
//! statement does not read among them. Functions and keywords are left out, so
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
    analyse_cursor, complete_sql_in_context, lex_sql, CompletionKind, CompletionScope,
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
    /// `None` when there are none, or none yet: a call that needs columns not
    /// read so far starts reading them, and the form is woken when they land.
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
        let analysis = analyse_cursor(parser, text, caret);
        let offered = self.offered_from(text, &analysis, asked);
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
        analysis: &CursorAnalysis,
        asked: bool,
    ) -> Option<NamesOffered> {
        let tables = readable_tables(&self.source);
        // A CTE sees those written before it, and the statement's body sees
        // them all; each hides a table of its name.
        let seen = match &analysis.active_cte {
            Some(active) => {
                let at = analysis.ctes.iter().position(|c| c.name == *active);
                &analysis.ctes[..at.unwrap_or(0)]
            }
            None => &analysis.ctes[..],
        };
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
            let mut of: BTreeSet<String> = analysis
                .query_read_tables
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
        let span = analysis.prefix_span.clone();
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
        (!items.is_empty()).then_some(NamesOffered { span, items })
    }

    /// Start opening the parser, when that has not been started.
    pub(super) fn open_parser(&mut self) {
        if !matches!(self.names.parser, Parser::Shut) {
            return;
        }
        let (send, answer) = channel();
        let wake = self.wake.clone();
        self.workers.push(std::thread::spawn(move || {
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
        self.workers.push(std::thread::spawn(move || {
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
        }));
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
        .filter(|step| !matches!(step.effect, StepEffect::Operator { .. }))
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
    use super::takes_a_name;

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
}
