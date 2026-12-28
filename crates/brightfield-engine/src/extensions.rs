//! Which DuckDB extensions a session may install and load, and the statements
//! in a piece of SQL that install or load one.
//!
//! The engine runs on one of two DuckDBs. duckdb-rs's bundled build, which the
//! full edition links, has none of the extensions Brightfield reads with, and
//! the engine installs them from DuckDB's repository as a source needs them.
//! The managed edition's build (`docs/managed-duckdb.md`) has them compiled in,
//! and a Mac App Store app may not download code, so there the engine neither
//! installs an extension nor loads one from a file: [`Extensions::BuiltIn`],
//! which `managed_refuses_install_and_load_of_anything_else` in
//! `tests/built_in_extensions.rs` holds.
//!
//! A standalone `INSTALL [AND LOAD] <name>` or `INSTALL [AND LOAD] <name> FROM core`
//! of an extension in [`BUILT_IN`] is skipped rather than refused
//! ([`skip_built_in_installs`]; for `INSTALL AND LOAD`, only the `INSTALL ... AND `
//! prefix is blanked so `LOAD` remains intact), matching the rule arc applies before
//! running a Protocol's SQL step. Other installs (`FORCE INSTALL`, `FORCE INSTALL AND LOAD`,
//! another repository, a `VERSION` clause, a path, or an extension outside [`BUILT_IN`]),
//! `UPDATE EXTENSIONS`, and a `LOAD` of an extension outside [`BUILT_IN`] or from a file
//! remain refused (`built_in_sessions_skip_core_installs_of_built_ins_and_refuse_others`).
//!
//! Which one a session gets follows the DuckDB the engine links, as
//! [`Extensions::linked`] says, because "built in" is a fact about that library
//! rather than a choice a caller makes. A caller can still ask for
//! [`Extensions::BuiltIn`] on the bundled DuckDB through
//! [`crate::LoadOptions::extensions`], which is how the refusals and skips are
//! tested in every build.

use std::borrow::Cow;
use std::collections::BTreeSet;

/// The DuckDB extensions built into the managed edition's DuckDB, by the names
/// a statement may give them: those `scripts/duckdb-managed/extensions.cmake`
/// compiles in, and the four DuckDB's release links itself. The sqlite,
/// postgres and mysql extensions answer to both their short names (`sqlite`,
/// `postgres`, `mysql`) and their scanner names (`sqlite_scanner`,
/// `postgres_scanner`, `mysql_scanner`).
pub const BUILT_IN: &[&str] = &[
    "core_functions",
    "parquet",
    "json",
    "icu",
    "autocomplete",
    "excel",
    "sqlite",
    "sqlite_scanner",
    "postgres",
    "postgres_scanner",
    "mysql",
    "mysql_scanner",
    "httpfs",
    "ducklake",
    "spatial",
    "finetype",
];

/// Whether `name` matches an extension in [`BUILT_IN`] by plain name (not a
/// path or address), compared ASCII case-insensitively.
#[must_use]
pub fn is_built_in(name: &str) -> bool {
    let is_path = name.contains(['.', '/', '\\']);
    !is_path && BUILT_IN.iter().any(|b| b.eq_ignore_ascii_case(name))
}

/// Where a session's DuckDB extensions come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extensions {
    /// Installed from DuckDB's repository when a source needs one, then
    /// loaded: the full edition, on duckdb-rs's bundled DuckDB.
    Installable,
    /// Compiled into the DuckDB the engine links. Nothing is installed,
    /// automatic install and load are off, standalone `INSTALL [AND LOAD] <name>`
    /// and `INSTALL [AND LOAD] <name> FROM core` of a built-in extension are
    /// skipped (leaving `LOAD` intact for `INSTALL AND LOAD`), and any other
    /// install, `UPDATE EXTENSIONS`, or `LOAD` of anything but a built-in
    /// extension is refused.
    BuiltIn,
}

impl Default for Extensions {
    fn default() -> Self {
        Extensions::linked()
    }
}

impl Extensions {
    /// The extensions of the DuckDB this build links: [`Extensions::BuiltIn`]
    /// with the `managed-duckdb` feature, which links the managed edition's
    /// library, and [`Extensions::Installable`] otherwise.
    #[must_use]
    pub fn linked() -> Self {
        if cfg!(feature = "managed-duckdb") {
            Extensions::BuiltIn
        } else {
            Extensions::Installable
        }
    }

    /// Whether the engine may install an extension it needs.
    #[must_use]
    pub fn installs(self) -> bool {
        self == Extensions::Installable
    }
}

/// What a statement does to an extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    /// `INSTALL`, `INSTALL AND LOAD`, `FORCE INSTALL`, or `FORCE INSTALL AND LOAD`.
    Install,
    /// `LOAD`.
    Load,
    /// `UPDATE EXTENSIONS`, which downloads every installed extension again.
    Update,
}

/// A statement that installs, loads or updates DuckDB extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStatement {
    /// What it does.
    pub verb: Verb,
    /// The extension as the statement names it, without quotes: a name, or the
    /// path of a file. Empty for [`Verb::Update`].
    pub target: String,
    /// Whether this statement is a standalone `INSTALL [AND LOAD] <name>` or
    /// `INSTALL [AND LOAD] <name> FROM core` with no `FORCE`, no other repository,
    /// and no trailing clauses such as `VERSION`.
    core_install: bool,
    /// Whether this statement uses the combined `INSTALL AND LOAD` form, so
    /// [`skip_built_in_installs`] blanks the `INSTALL` through `AND` prefix
    /// before `LOAD` rather than the whole statement
    /// (`skip_built_in_installs_blanks_matched_spans_preserving_lines_and_comments`).
    and_load: bool,
}

impl ExtensionStatement {
    /// Whether the statement names a built-in extension by name, rather than a
    /// file, address, or an extension outside [`BUILT_IN`].
    #[must_use]
    pub fn names_a_built_in(&self) -> bool {
        is_built_in(&self.target)
    }

    /// Whether a session with [`Extensions::BuiltIn`] skips this statement
    /// rather than refusing or running it: a standalone `INSTALL [AND LOAD] <name>`
    /// or `INSTALL [AND LOAD] <name> FROM core` naming a built-in extension,
    /// matching arc's skip rule.
    #[must_use]
    pub fn skipped_when_built_in(&self) -> bool {
        self.verb == Verb::Install && self.core_install && self.names_a_built_in()
    }

    /// Whether a session with [`Extensions::BuiltIn`] refuses it: any install
    /// that is not skipped (an extension outside [`BUILT_IN`], `FORCE INSTALL`,
    /// `FORCE INSTALL AND LOAD`, another repository, a `VERSION` or other
    /// trailing clause, or a path), an `UPDATE EXTENSIONS`, and a `LOAD` of a
    /// file or of an extension that is not built in
    /// (`built_in_sessions_skip_core_installs_of_built_ins_and_refuse_others`).
    /// A `LOAD` of a built-in extension is allowed because it is already loaded.
    #[must_use]
    pub fn refused_when_built_in(&self) -> bool {
        match self.verb {
            Verb::Install => !self.skipped_when_built_in(),
            Verb::Update => true,
            Verb::Load => !self.names_a_built_in(),
        }
    }

    /// The sentence an analyst reads when a session with
    /// [`Extensions::BuiltIn`] refuses the statement.
    #[must_use]
    pub fn refusal(&self) -> String {
        let target = &self.target;
        let what = match self.verb {
            Verb::Install => format!("install the DuckDB extension {target}"),
            Verb::Load => format!("load the DuckDB extension {target}"),
            Verb::Update => "update DuckDB extensions".to_string(),
        };
        format!("This edition cannot {what}: it runs only the DuckDB extensions built into it.")
    }
}

/// What an analyst reads when a source on a session with
/// [`Extensions::BuiltIn`] reads as more than one statement: one after its own
/// could change the settings that keep the session to its built-in extensions.
pub const ONE_STATEMENT: &str = "This edition reads a source as one statement, and this one \
     holds more than one.";

/// The first statement in `sql` that a session with [`Extensions::BuiltIn`]
/// refuses, if any.
#[must_use]
pub fn refused_when_built_in(sql: &str) -> Option<ExtensionStatement> {
    statements(sql)
        .into_iter()
        .find(ExtensionStatement::refused_when_built_in)
}

/// `sql` with each standalone `INSTALL <name>` and `INSTALL <name> FROM core`
/// of an extension in [`BUILT_IN`] blanked out with ASCII spaces, and each
/// standalone `INSTALL AND LOAD <name>` or `INSTALL AND LOAD <name> FROM core`
/// of one rewritten by blanking the `INSTALL` through `AND` prefix so `LOAD`
/// remains intact (preserving `\n` and `\r` so line numbers stay aligned;
/// `skip_built_in_installs_blanks_matched_spans_preserving_lines_and_comments`),
/// matching the skip rule arc applies before running a Protocol's SQL step.
///
/// Returns `sql` borrowed when no statement is skipped. Refused statements
/// (`FORCE INSTALL`, `FORCE INSTALL AND LOAD`, other repositories, `VERSION`
/// clauses, non-built-in extensions, paths, `UPDATE EXTENSIONS`, foreign
/// `LOAD`s) are left untouched so [`refused_when_built_in`] and the DuckDB
/// library continue to refuse them.
#[must_use]
pub fn skip_built_in_installs(sql: &str) -> Cow<'_, str> {
    let ranges: Vec<(usize, usize)> = statement_spans(sql)
        .into_iter()
        .filter_map(|span| {
            let stmt = parse(&span.words)?;
            if !stmt.skipped_when_built_in() {
                return None;
            }
            let blank_end = if stmt.and_load {
                span.words.get(2)?.start
            } else {
                span.end
            };
            Some((span.start, blank_end))
        })
        .collect();
    if ranges.is_empty() {
        return Cow::Borrowed(sql);
    }
    let mut bytes = sql.as_bytes().to_vec();
    for (start, end) in ranges {
        for b in &mut bytes[start..end] {
            if !matches!(*b, b'\n' | b'\r') {
                *b = b' ';
            }
        }
    }
    // Only ASCII bytes outside `\n`/`\r` inside complete token ranges (which
    // start and end on UTF-8 char boundaries) were replaced with `b' '`.
    Cow::Owned(String::from_utf8(bytes).expect("blanking statement spans preserves UTF-8"))
}

/// Rewrite standalone `LOAD <ext> FROM query_farm` statements in `sql` for
/// extensions in `preloaded` (already verified and loaded from `query_farm`
/// before external access was shut) by blanking the `FROM query_farm` clause to
/// ASCII spaces (preserving `\n` and `\r` so line numbers stay aligned).
///
/// DuckDB v2.0.1 re-reads `query_farm.duckdb_extension.repo.json` on disk when
/// executing `LOAD <ext> FROM query_farm` even if `<ext>` is already loaded,
/// which fails after `SET enable_external_access = false`, whereas plain
/// `LOAD <ext>` succeeds as a no-op once `<ext>` was loaded pre-lock.
/// Statements naming extensions not in `preloaded` are left untouched so DuckDB
/// continues to refuse them after the lock.
#[must_use]
pub fn strip_preloaded_query_farm_from<'a>(
    sql: &'a str,
    preloaded: &BTreeSet<String>,
) -> Cow<'a, str> {
    if preloaded.is_empty() {
        return Cow::Borrowed(sql);
    }
    let ranges: Vec<(usize, usize)> = statement_spans(sql)
        .into_iter()
        .filter_map(|span| {
            if span.words.len() != 4 {
                return None;
            }
            let word = |i: usize| span.words[i].text.as_str();
            let is_kw =
                |i: usize, kw: &str| !is_quoted(word(i)) && word(i).eq_ignore_ascii_case(kw);
            if !is_kw(0, "load") || !is_kw(2, "from") {
                return None;
            }
            let name = word(1);
            let repo = word(3);
            if !is_name_token(name) || repo.starts_with('\'') || !is_name_token(repo) {
                return None;
            }
            if !unquote(repo).eq_ignore_ascii_case("query_farm") {
                return None;
            }
            if !preloaded.contains(&unquote(name).to_ascii_lowercase()) {
                return None;
            }
            let start = span.words[2].start;
            let end = span.words[3].start + span.words[3].text.len();
            Some((start, end))
        })
        .collect();
    if ranges.is_empty() {
        return Cow::Borrowed(sql);
    }
    let mut bytes = sql.as_bytes().to_vec();
    for (start, end) in ranges {
        for b in &mut bytes[start..end] {
            if !matches!(*b, b'\n' | b'\r') {
                *b = b' ';
            }
        }
    }
    Cow::Owned(String::from_utf8(bytes).expect("blanking FROM query_farm preserves UTF-8"))
}

/// Whether `line` is a single terminated `LOAD <ext>;` or
/// `LOAD <ext> FROM <repo>;` statement naming a plain extension already
/// present in `preloaded` (lowercased), with no second statement on the line.
///
/// Used by local acquisition model validation (`read-columnar`) to skip
/// arc-emitted `LOAD` preludes once the extension has already been verified and
/// loaded pre-lock (`single_preloaded_load_line_accepts_only_preloaded_single_load_statements`).
#[must_use]
pub fn is_single_preloaded_load_line(line: &str, preloaded: &BTreeSet<String>) -> bool {
    if preloaded.is_empty() {
        return false;
    }
    let trimmed = line.trim();
    if !trimmed.ends_with(';') {
        return false;
    }
    let spans = statement_spans(trimmed);
    if spans.len() != 1 || spans[0].end != trimmed.len() {
        return false;
    }
    let words = &spans[0].words;
    let is_kw = |i: usize, kw: &str| {
        words
            .get(i)
            .is_some_and(|w| !is_quoted(&w.text) && w.text.eq_ignore_ascii_case(kw))
    };
    let valid_shape = match words.len() {
        2 => is_kw(0, "load") && is_name_token(&words[1].text),
        4 => {
            is_kw(0, "load")
                && is_name_token(&words[1].text)
                && is_kw(2, "from")
                && is_name_token(&words[3].text)
                && !words[3].text.starts_with('\'')
        }
        _ => false,
    };
    if !valid_shape {
        return false;
    }
    let target = unquote(&words[1].text);
    !target.is_empty()
        && !target.contains(['.', '/', '\\'])
        && preloaded.contains(&target.to_ascii_lowercase())
}

/// The statements in `sql` that install, load or update extensions, in order.
///
/// Comments are not read, a `;` inside quotes or dollar-quoted strings does not
/// end a statement, and a quoted target keeps what is inside its quotes, so a
/// path holding a space or a `--` is read whole.
#[must_use]
pub fn statements(sql: &str) -> Vec<ExtensionStatement> {
    statement_spans(sql)
        .iter()
        .filter_map(|span| parse(&span.words))
        .collect()
}

/// What one statement of a step's SQL does, as far as telling a step that
/// writes a file needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatementKind {
    /// `COPY <rows> TO <destination>`, with the destination when it is a
    /// string and not an expression.
    CopyTo(Option<String>),
    /// `LOAD`.
    Load,
    /// `SET VARIABLE`.
    SetVariable,
    /// `SET <option> = <value>` (such as `SET geometry_always_xy = true`).
    SetOption,
    /// `SELECT ...` (a read-only query, such as a working-column guard before `COPY ... TO`).
    Select,
    /// Any other statement, `COPY <table> FROM` among them.
    Other,
}

/// What each statement in `sql` does, in order, read as [`statements`] reads
/// them: comments are not read, and a `;` or a `TO` inside quotes is text.
#[must_use]
pub fn statement_kinds(sql: &str) -> Vec<StatementKind> {
    statement_spans(sql)
        .iter()
        .map(|span| {
            let is = |i: usize, keyword: &str| {
                span.words
                    .get(i)
                    .is_some_and(|w| w.text.eq_ignore_ascii_case(keyword))
            };
            if is(0, "load") {
                StatementKind::Load
            } else if is(0, "set") && is(1, "variable") {
                StatementKind::SetVariable
            } else if is(0, "set") {
                StatementKind::SetOption
            } else if is(0, "select") {
                StatementKind::Select
            } else {
                copy_to(&span.words).map_or(StatementKind::Other, StatementKind::CopyTo)
            }
        })
        .collect()
}

/// Where a `COPY ... TO` statement writes. Another statement gives nothing, and
/// a destination that is not a string gives an inner nothing. The `TO` read is
/// the one outside the brackets, so one inside the query copied is not taken
/// for it (`a_copy_out_is_read_with_where_it_writes`).
fn copy_to(words: &[WordSpan]) -> Option<Option<String>> {
    let first = &words.first()?.text;
    let head = first.split('(').next().unwrap_or_default();
    if !head.eq_ignore_ascii_case("copy") {
        return None;
    }
    let mut depth = 0i32;
    for (i, word) in words.iter().enumerate() {
        if is_quoted(&word.text) || dollar_quote_tag(&word.text).is_some() {
            continue;
        }
        // The word's text after its last bracket, and the depth there.
        let mut tail = 0;
        for (at, c) in word.text.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => continue,
            }
            tail = at + 1;
        }
        if depth == 0 && word.text[tail..].eq_ignore_ascii_case("to") {
            let to = words.get(i + 1).map(|w| w.text.as_str());
            return Some(
                to.and_then(|w| w.strip_prefix('\'')?.strip_suffix('\''))
                    .map(|w| w.replace("''", "'")),
            );
        }
    }
    None
}

/// One token of a statement, with its byte start in the original SQL.
struct WordSpan {
    text: String,
    start: usize,
}

/// One statement cut out of `sql`, with its comment-free words (each carrying
/// its original-SQL byte start) and `[start, end)` byte span in the original
/// `sql` (from the statement's first non-comment token through its terminating
/// `;`, or the end of its last non-comment token if unterminated).
struct StatementSpan {
    words: Vec<WordSpan>,
    start: usize,
    end: usize,
}

/// One statement's words, read as an extension statement if it is one.
fn parse(words: &[WordSpan]) -> Option<ExtensionStatement> {
    let word = |i: usize| words.get(i).map(|w| w.text.as_str()).unwrap_or_default();
    let is_kw = |i: usize, keyword: &str| {
        let w = word(i);
        !is_quoted(w) && w.eq_ignore_ascii_case(keyword)
    };
    let (verb, target, core_install, and_load) = if is_kw(0, "force") && is_kw(1, "install") {
        let and_load = is_kw(2, "and") && is_kw(3, "load");
        let target = if and_load { word(4) } else { word(2) };
        (Verb::Install, target, false, and_load)
    } else if is_kw(0, "install") {
        let and_load = is_kw(1, "and") && is_kw(2, "load");
        let name_idx = if and_load { 3 } else { 1 };
        let name = word(name_idx);
        let core_install = if words.len() == name_idx + 1 {
            is_name_token(name) && !is_kw(name_idx, "from")
        } else if words.len() == name_idx + 3 {
            is_name_token(name)
                && !is_kw(name_idx, "from")
                && is_kw(name_idx + 1, "from")
                && is_core_repository(word(name_idx + 2))
        } else {
            false
        };
        (Verb::Install, name, core_install, and_load)
    } else if is_kw(0, "load") {
        (Verb::Load, word(1), false, false)
    } else if is_kw(0, "update") && is_kw(1, "extensions") {
        (Verb::Update, "", false, false)
    } else {
        return None;
    };
    Some(ExtensionStatement {
        verb,
        target: unquote(target).to_string(),
        core_install,
        and_load,
    })
}

/// Whether `word` begins with a SQL quote character.
fn is_quoted(word: &str) -> bool {
    word.starts_with(['\'', '"', '`'])
}

/// Whether `word` is a complete name token (unquoted non-empty word, or a
/// properly closed single-, double-, or backtick-quoted token).
fn is_name_token(word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    if let Some(first) = word.chars().next() {
        if matches!(first, '\'' | '"' | '`') {
            return word.len() >= 2 && word.ends_with(first);
        }
    }
    true
}

/// Whether `word` names the `core` repository in `INSTALL <name> FROM core`:
/// bare `core` or identifier-quoted `"core"` / `` `core` `` (case-sensitive,
/// matching arc's `repo == "core"` check), not `CORE`, a single-quoted
/// string literal like `'core'`, or another repository.
fn is_core_repository(word: &str) -> bool {
    if word.starts_with('\'') {
        return false;
    }
    if word.starts_with(['"', '`']) && !is_name_token(word) {
        return false;
    }
    unquote(word) == "core"
}

/// A word without matching single, double, or backtick quotes around it.
fn unquote(word: &str) -> &str {
    for q in ['\'', '"', '`'] {
        if let Some(inner) = word.strip_prefix(q).and_then(|w| w.strip_suffix(q)) {
            return inner;
        }
    }
    word
}

/// If `rest` starts with a PostgreSQL/DuckDB dollar-quote delimiter (`$$` or
/// `$tag$` where `tag` starts with an ASCII letter or `_` followed by ASCII
/// alphanumerics or `_`), returns that delimiter slice.
fn dollar_quote_tag(rest: &str) -> Option<&str> {
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let mut i = 1;
    if i < bytes.len() && bytes[i] == b'$' {
        return Some(&rest[..2]);
    }
    if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        return None;
    }
    i += 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'$' {
        Some(&rest[..=i])
    } else {
        None
    }
}

/// `sql` cut into statements at each `;` outside quotes, dollar-quoted strings,
/// and `--` / `/* */` comments, collecting each statement's words with their
/// original-SQL byte starts.
fn statement_spans(sql: &str) -> Vec<StatementSpan> {
    let mut out = Vec::new();
    let mut words: Vec<WordSpan> = Vec::new();
    let mut current_word = String::new();
    let mut current_word_start: Option<usize> = None;
    let mut first_code: Option<usize> = None;
    let mut last_code_end: usize = 0;
    let bytes = sql.as_bytes();
    let mut i = 0;

    let flush_word = |words: &mut Vec<WordSpan>,
                      current_word: &mut String,
                      current_word_start: &mut Option<usize>| {
        if let Some(start) = current_word_start.take() {
            words.push(WordSpan {
                text: std::mem::take(current_word),
                start,
            });
        }
    };

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\'' | b'"' | b'`' => {
                flush_word(&mut words, &mut current_word, &mut current_word_start);
                first_code.get_or_insert(i);
                let quote = b;
                let is_escape_str = quote == b'\''
                    && i >= 1
                    && bytes[i - 1].eq_ignore_ascii_case(&b'e')
                    && (i == 1 || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_'));
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if is_escape_str && bytes[i] == b'\\' {
                        i += 1;
                        if i < bytes.len() {
                            i += sql[i..].chars().next().unwrap().len_utf8();
                        }
                        continue;
                    }
                    if bytes[i] == quote {
                        i += 1;
                        if i < bytes.len() && bytes[i] == quote {
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                words.push(WordSpan {
                    text: sql[start..i].to_string(),
                    start,
                });
                last_code_end = i;
            }
            b'$' if dollar_quote_tag(&sql[i..]).is_some() => {
                flush_word(&mut words, &mut current_word, &mut current_word_start);
                first_code.get_or_insert(i);
                let tag = dollar_quote_tag(&sql[i..]).unwrap();
                let start = i;
                i += tag.len();
                if let Some(rel_end) = sql[i..].find(tag) {
                    i += rel_end + tag.len();
                } else {
                    i = bytes.len();
                }
                words.push(WordSpan {
                    text: sql[start..i].to_string(),
                    start,
                });
                last_code_end = i;
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                flush_word(&mut words, &mut current_word, &mut current_word_start);
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                flush_word(&mut words, &mut current_word, &mut current_word_start);
                i += 2;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b';' => {
                flush_word(&mut words, &mut current_word, &mut current_word_start);
                let semi_end = i + 1;
                let stmt_words = std::mem::take(&mut words);
                if let Some(start) = first_code.take() {
                    out.push(StatementSpan {
                        words: stmt_words,
                        start,
                        end: semi_end,
                    });
                }
                last_code_end = 0;
                i = semi_end;
            }
            _ => {
                let ch = sql[i..].chars().next().unwrap();
                let next = i + ch.len_utf8();
                if ch.is_whitespace() {
                    flush_word(&mut words, &mut current_word, &mut current_word_start);
                } else {
                    first_code.get_or_insert(i);
                    current_word_start.get_or_insert(i);
                    current_word.push(ch);
                    last_code_end = next;
                }
                i = next;
            }
        }
    }

    flush_word(&mut words, &mut current_word, &mut current_word_start);
    if let Some(start) = first_code {
        out.push(StatementSpan {
            words,
            start,
            end: last_code_end,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(sql: &str) -> ExtensionStatement {
        let found = statements(sql);
        assert_eq!(found.len(), 1, "{sql:?} gave {found:?}");
        found.into_iter().next().unwrap()
    }

    #[test]
    fn each_form_is_read() {
        assert_eq!(one("INSTALL h3 FROM community").target, "h3");
        let and_load = one("INSTALL AND LOAD h3 FROM community;");
        assert_eq!(and_load.verb, Verb::Install);
        assert_eq!(and_load.target, "h3");
        let commented_and_load = one("INSTALL /* c */ AND /* d */ LOAD shellfs FROM query_farm;");
        assert_eq!(commented_and_load.verb, Verb::Install);
        assert_eq!(commented_and_load.target, "shellfs");
        assert_eq!(one("force install spatial").verb, Verb::Install);
        let force_and_load = one("FORCE INSTALL AND LOAD spatial;");
        assert_eq!(force_and_load.verb, Verb::Install);
        assert_eq!(force_and_load.target, "spatial");
        assert_eq!(
            one("LOAD '/x y/h3.duckdb_extension'").target,
            "/x y/h3.duckdb_extension"
        );
        assert_eq!(one("update extensions").verb, Verb::Update);
        assert!(statements("SELECT 'INSTALL h3'; CREATE TABLE load (x INT)").is_empty());
    }

    #[test]
    fn a_copy_out_is_read_with_where_it_writes() {
        use StatementKind::{CopyTo, Load, Other, Select, SetOption, SetVariable};
        let to = |path: &str| CopyTo(Some(path.to_string()));
        for (sql, kinds) in [
            ("COPY orders TO 'out.csv' (HEADER);", vec![to("out.csv")]),
            ("copy \"to\" to 'Q1 ''26; a.csv'", vec![to("Q1 '26; a.csv")]),
            (
                "-- COPY a TO 'no'\nLOAD httpfs;\nSET VARIABLE x = 1;\n\
                 COPY (SELECT a AS to, 'TO' FROM (SELECT 1 AS a)) TO 's3://b/k';",
                vec![Load, SetVariable, to("s3://b/k")],
            ),
            (
                "LOAD spatial;\nSET geometry_always_xy = true;\n\
                 COPY (SELECT * FROM sites) TO 'exports/sites.geojson' (FORMAT gdal, DRIVER 'GeoJSON');",
                vec![Load, SetOption, to("exports/sites.geojson")],
            ),
            ("COPY(SELECT 1)TO'az://c/k'", vec![to("az://c/k")]),
            ("COPY t TO (getvariable('p'))", vec![CopyTo(None)]),
            // A parameter ends in the query's bracket; a dollar quote is text.
            (
                "COPY (SELECT * FROM t WHERE a = $a) TO 'az://c/k'",
                vec![to("az://c/k")],
            ),
            ("COPY (SELECT $1) TO 'k'", vec![to("k")]),
            ("COPY (SELECT $q$) TO 'no'$q$) TO 'k'", vec![to("k")]),
            (
                "LOAD webbed;\nSELECT CASE WHEN count(*) > 0 THEN error('clash') END FROM duckdb_columns();\n\
                 COPY (SELECT 1) TO 'exports/books.xml';",
                vec![Load, Select, to("exports/books.xml")],
            ),
            ("COPY t FROM 'in.csv'; SELECT 'x TO y'", vec![Other, Select]),
        ] {
            assert_eq!(statement_kinds(sql), kinds, "{sql}");
        }
    }

    #[test]
    fn comments_are_not_read_and_quotes_hold_semicolons() {
        assert!(statements("-- INSTALL h3\nSELECT 1 /* LOAD h3 */").is_empty());
        assert!(statements("SELECT $$' ; INSTALL h3 ; $$ AS x").is_empty());
        let found = statements("SELECT ';INSTALL h3'; LOAD excel; INSTALL h3");
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[1].target, "h3");
    }

    #[test]
    fn built_in_sessions_skip_core_installs_of_built_ins_and_refuse_others() {
        // Standalone INSTALL [AND LOAD] and INSTALL [AND LOAD] ... FROM core of built-in
        // extensions are skipped, not refused.
        for allowed in [
            "LOAD excel; LOAD 'spatial'",
            "INSTALL spatial; LOAD spatial;",
            "INSTALL SPATIAL FROM core; LOAD spatial;",
            "INSTALL /* ext */ spatial FROM core;",
            "INSTALL \"spatial\"; INSTALL `sqlite`; INSTALL 'spatial' FROM core;",
            "LOAD excel; INSTALL excel",
            "INSTALL AND LOAD spatial;",
            "INSTALL AND LOAD spatial FROM core;",
            "INSTALL AND LOAD SPATIAL FROM core;",
            "INSTALL /* c */ AND /* d */ LOAD spatial FROM core;",
            "INSTALL AND LOAD \"spatial\"; INSTALL AND LOAD `sqlite`; INSTALL AND LOAD 'spatial' FROM core;",
        ] {
            assert_eq!(refused_when_built_in(allowed), None, "{allowed:?}");
        }

        // Everything else stays refused.
        for (sql, verb, target) in [
            ("INSTALL h3", Verb::Install, "h3"),
            ("INSTALL h3 FROM core", Verb::Install, "h3"),
            ("INSTALL AND LOAD h3", Verb::Install, "h3"),
            ("INSTALL AND LOAD h3 FROM core", Verb::Install, "h3"),
            ("INSTALL AND LOAD h3 FROM community", Verb::Install, "h3"),
            (
                "INSTALL /* c */ AND LOAD shellfs FROM query_farm",
                Verb::Install,
                "shellfs",
            ),
            ("INSTALL \"and\" FROM core", Verb::Install, "and"),
            ("INSTALL AND LOAD;", Verb::Install, ""),
            ("INSTALL spatial FROM CORE", Verb::Install, "spatial"),
            ("INSTALL spatial FROM \"Core\"", Verb::Install, "spatial"),
            ("INSTALL spatial FROM community", Verb::Install, "spatial"),
            (
                "INSTALL AND LOAD spatial FROM CORE",
                Verb::Install,
                "spatial",
            ),
            (
                "INSTALL AND LOAD spatial FROM community",
                Verb::Install,
                "spatial",
            ),
            (
                "INSTALL AND LOAD spatial FROM 'core'",
                Verb::Install,
                "spatial",
            ),
            (
                "INSTALL spatial FROM core_nightly",
                Verb::Install,
                "spatial",
            ),
            ("INSTALL spatial FROM 'core'", Verb::Install, "spatial"),
            (
                "INSTALL spatial FROM 'https://example.org/ext'",
                Verb::Install,
                "spatial",
            ),
            ("INSTALL spatial VERSION 'v1.0.0'", Verb::Install, "spatial"),
            (
                "INSTALL spatial FROM core VERSION 'v1.0.0'",
                Verb::Install,
                "spatial",
            ),
            (
                "INSTALL AND LOAD spatial VERSION 'v1.0.0'",
                Verb::Install,
                "spatial",
            ),
            (
                "INSTALL AND LOAD spatial FROM core VERSION 'v1.0.0'",
                Verb::Install,
                "spatial",
            ),
            ("FORCE INSTALL spatial", Verb::Install, "spatial"),
            ("FORCE INSTALL spatial FROM core", Verb::Install, "spatial"),
            ("FORCE INSTALL AND LOAD spatial", Verb::Install, "spatial"),
            (
                "FORCE INSTALL AND LOAD spatial FROM core",
                Verb::Install,
                "spatial",
            ),
            (
                "FORCE INSTALL AND LOAD h3 FROM community",
                Verb::Install,
                "h3",
            ),
            (
                "INSTALL '/tmp/spatial.duckdb_extension'",
                Verb::Install,
                "/tmp/spatial.duckdb_extension",
            ),
            (
                "INSTALL AND LOAD '/tmp/spatial.duckdb_extension'",
                Verb::Install,
                "/tmp/spatial.duckdb_extension",
            ),
            ("LOAD h3", Verb::Load, "h3"),
            (
                "LOAD '/tmp/excel.duckdb_extension'",
                Verb::Load,
                "/tmp/excel.duckdb_extension",
            ),
            ("UPDATE EXTENSIONS", Verb::Update, ""),
        ] {
            let refused = refused_when_built_in(sql)
                .unwrap_or_else(|| panic!("{sql:?} should be refused when built in"));
            assert_eq!(refused.verb, verb, "{sql:?}");
            assert_eq!(refused.target, target, "{sql:?}");
        }
    }

    #[test]
    fn skip_built_in_installs_blanks_matched_spans_preserving_lines_and_comments() {
        assert!(matches!(
            skip_built_in_installs("SELECT 1; LOAD spatial;"),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            skip_built_in_installs("INSTALL spatial; LOAD spatial; SELECT ST_Point(1, 2);\n"),
            "                 LOAD spatial; SELECT ST_Point(1, 2);\n"
        );
        assert_eq!(
            skip_built_in_installs(
                "-- setup\nINSTALL /* ext */ SPATIAL FROM core; -- ok\nLOAD spatial;\n"
            ),
            "-- setup\n                                     -- ok\nLOAD spatial;\n"
        );
        assert_eq!(
            skip_built_in_installs(
                "INSTALL \"spatial\";\nINSTALL `sqlite`;\nINSTALL 'spatial' FROM core;\nSELECT 1;\n"
            ),
            "                  \n                 \n                            \nSELECT 1;\n"
        );
        assert_eq!(
            skip_built_in_installs("SELECT 1;\nINSTALL spatial"),
            "SELECT 1;\n               "
        );
        // Non-built-in, FORCE, other repo, and string literals (including E'' escape strings)
        // are left untouched.
        let untouched = "SELECT 'INSTALL spatial;'; FORCE INSTALL spatial; INSTALL h3; INSTALL spatial FROM community;";
        assert!(matches!(
            skip_built_in_installs(untouched),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            skip_built_in_installs("SELECT E'\\'; INSTALL spatial; ' AS x"),
            Cow::Borrowed(_)
        ));
        assert_eq!(
            skip_built_in_installs("SELECT E'\\\\'; INSTALL spatial;"),
            "SELECT E'\\\\';                 "
        );
        // INSTALL AND LOAD <built-in> [FROM core] blanks only the `INSTALL ... AND ` prefix,
        // leaving `LOAD ...` and line numbers intact.
        assert_eq!(
            skip_built_in_installs("INSTALL AND LOAD spatial; SELECT ST_Point(1, 2);\n"),
            "            LOAD spatial; SELECT ST_Point(1, 2);\n"
        );
        assert_eq!(
            skip_built_in_installs("INSTALL AND LOAD spatial FROM core;\nSELECT 1;\n"),
            "            LOAD spatial FROM core;\nSELECT 1;\n"
        );
        assert_eq!(
            skip_built_in_installs(
                "-- setup\nINSTALL /* c1 */ AND /* c2 */ LOAD spatial FROM core; -- ok\nSELECT 1;\n"
            ),
            "-- setup\n                              LOAD spatial FROM core; -- ok\nSELECT 1;\n"
        );
        assert_eq!(
            skip_built_in_installs("INSTALL /* café */ AND LOAD spatial;"),
            "                        LOAD spatial;"
        );
        assert_eq!(
            skip_built_in_installs("INSTALL -- c\nAND\nLOAD /* ext */ spatial;\n"),
            "            \n   \nLOAD /* ext */ spatial;\n"
        );
        assert_eq!(
            skip_built_in_installs(
                "INSTALL AND LOAD 'spatial' FROM core; INSTALL AND LOAD \"sqlite\";"
            ),
            "            LOAD 'spatial' FROM core;             LOAD \"sqlite\";"
        );
        let untouched_and_load = "FORCE INSTALL AND LOAD spatial; INSTALL AND LOAD h3; \
             INSTALL AND LOAD spatial FROM community; INSTALL AND LOAD spatial VERSION 'v1.0.0';";
        assert!(matches!(
            skip_built_in_installs(untouched_and_load),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn the_refusal_names_the_extension() {
        assert_eq!(
            one("INSTALL h3").refusal(),
            "This edition cannot install the DuckDB extension h3: it runs only the DuckDB \
             extensions built into it."
        );
    }

    #[test]
    fn strip_preloaded_query_farm_from_rewrites_only_preloaded_statements() {
        let preloaded = BTreeSet::from(["textplot".to_string()]);
        assert_eq!(
            strip_preloaded_query_farm_from(
                "LOAD textplot FROM query_farm;\nSELECT 1;\n",
                &preloaded
            ),
            "LOAD textplot                ;\nSELECT 1;\n"
        );
        assert_eq!(
            strip_preloaded_query_farm_from("LOAD textplot\nFROM query_farm;\n", &preloaded),
            "LOAD textplot\n               ;\n"
        );
        let untouched = "LOAD stochastic FROM query_farm; SELECT 'LOAD textplot FROM query_farm;';";
        assert!(matches!(
            strip_preloaded_query_farm_from(untouched, &preloaded),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn single_preloaded_load_line_accepts_only_preloaded_single_load_statements() {
        let preloaded = BTreeSet::from(["avro".to_string(), "delta".to_string()]);
        assert!(is_single_preloaded_load_line("LOAD avro;", &preloaded));
        assert!(is_single_preloaded_load_line("  load AVRO ;  ", &preloaded));
        assert!(is_single_preloaded_load_line(
            "LOAD delta FROM core;",
            &preloaded
        ));
        assert!(!is_single_preloaded_load_line("LOAD orc;", &preloaded));
        assert!(!is_single_preloaded_load_line("LOAD avro", &preloaded));
        assert!(!is_single_preloaded_load_line(
            "LOAD avro; COPY (SELECT 1) TO '/tmp/x';",
            &preloaded
        ));
        assert!(!is_single_preloaded_load_line(
            "LOAD '/tmp/avro.duckdb_extension';",
            &preloaded
        ));
        assert!(!is_single_preloaded_load_line("INSTALL avro;", &preloaded));
    }
}
