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
//! A standalone `INSTALL <name>` or `INSTALL <name> FROM core` of an extension
//! in [`BUILT_IN`] is skipped rather than refused ([`skip_built_in_installs`]),
//! matching the rule arc applies before running a Protocol's SQL step. Other
//! installs (`FORCE INSTALL`, another repository, a `VERSION` clause, a path,
//! or an extension outside [`BUILT_IN`]), `UPDATE EXTENSIONS`, and a `LOAD` of
//! an extension outside [`BUILT_IN`] or from a file remain refused
//! (`built_in_sessions_skip_core_installs_of_built_ins_and_refuse_others`).
//!
//! Which one a session gets follows the DuckDB the engine links, as
//! [`Extensions::linked`] says, because "built in" is a fact about that library
//! rather than a choice a caller makes. A caller can still ask for
//! [`Extensions::BuiltIn`] on the bundled DuckDB through
//! [`crate::LoadOptions::extensions`], which is how the refusals and skips are
//! tested in every build.

use std::borrow::Cow;

/// The DuckDB extensions built into the managed edition's DuckDB, by the names
/// a statement may give them: those `scripts/duckdb-managed/extensions.cmake`
/// compiles in, and the four DuckDB's release links itself. The sqlite
/// extension answers to `sqlite` and to `sqlite_scanner`.
pub const BUILT_IN: &[&str] = &[
    "core_functions",
    "parquet",
    "json",
    "icu",
    "autocomplete",
    "excel",
    "sqlite",
    "sqlite_scanner",
    "httpfs",
    "ducklake",
    "spatial",
    "finetype",
];

/// Where a session's DuckDB extensions come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extensions {
    /// Installed from DuckDB's repository when a source needs one, then
    /// loaded: the full edition, on duckdb-rs's bundled DuckDB.
    Installable,
    /// Compiled into the DuckDB the engine links. Nothing is installed,
    /// automatic install and load are off, standalone `INSTALL <name>` and
    /// `INSTALL <name> FROM core` of a built-in extension are skipped, and any
    /// other install, `UPDATE EXTENSIONS`, or `LOAD` of anything but a
    /// built-in extension is refused.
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
    /// `INSTALL`, or `FORCE INSTALL`.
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
    /// Whether this statement is a standalone `INSTALL <name>` or
    /// `INSTALL <name> FROM core` with no `FORCE`, no other repository, and no
    /// trailing clauses such as `VERSION`.
    core_install: bool,
}

impl ExtensionStatement {
    /// Whether the statement names a built-in extension by name, rather than a
    /// file, address, or an extension outside [`BUILT_IN`].
    #[must_use]
    pub fn names_a_built_in(&self) -> bool {
        let is_path = self.target.contains(['.', '/', '\\']);
        !is_path
            && BUILT_IN
                .iter()
                .any(|b| b.eq_ignore_ascii_case(&self.target))
    }

    /// Whether a session with [`Extensions::BuiltIn`] skips this statement
    /// rather than refusing or running it: a standalone `INSTALL <name>` or
    /// `INSTALL <name> FROM core` naming a built-in extension, matching arc's
    /// skip rule.
    #[must_use]
    pub fn skipped_when_built_in(&self) -> bool {
        self.verb == Verb::Install && self.core_install && self.names_a_built_in()
    }

    /// Whether a session with [`Extensions::BuiltIn`] refuses it: any install
    /// that is not skipped (an extension outside [`BUILT_IN`], `FORCE INSTALL`,
    /// another repository, a `VERSION` or other trailing clause, or a path),
    /// an `UPDATE EXTENSIONS`, and a `LOAD` of a file or of an extension that
    /// is not built in (`built_in_sessions_skip_core_installs_of_built_ins_and_refuse_others`).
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
        format!("This edition can't {what}: it runs only the DuckDB extensions built into it.")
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
/// of an extension in [`BUILT_IN`] blanked out with ASCII spaces (preserving
/// `\n` and `\r` so line numbers stay aligned), matching the skip rule arc
/// applies before running a Protocol's SQL step.
///
/// Returns `sql` borrowed when no statement is skipped. Refused statements
/// (`FORCE INSTALL`, other repositories, `VERSION` clauses, non-built-in
/// extensions, paths, `UPDATE EXTENSIONS`, foreign `LOAD`s) are left untouched
/// so [`refused_when_built_in`] and the DuckDB library continue to refuse them.
#[must_use]
pub fn skip_built_in_installs(sql: &str) -> Cow<'_, str> {
    let ranges: Vec<(usize, usize)> = statement_spans(sql)
        .into_iter()
        .filter_map(|span| {
            let stmt = parse(&span.text)?;
            if stmt.skipped_when_built_in() {
                Some((span.start, span.end))
            } else {
                None
            }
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
    // Only ASCII bytes outside `\n`/`\r` inside complete statement token spans
    // (which start and end on UTF-8 char boundaries) were replaced with `b' '`.
    Cow::Owned(String::from_utf8(bytes).expect("blanking statement spans preserves UTF-8"))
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
        .filter_map(|span| parse(&span.text))
        .collect()
}

/// One statement cut out of `sql`, with its comment-stripped text and `[start, end)`
/// byte span in the original `sql` (from the statement's first non-comment token
/// through its terminating `;`, or the end of its last non-comment token if
/// unterminated).
struct StatementSpan {
    text: String,
    start: usize,
    end: usize,
}

/// One statement's words, read as an extension statement if it is one.
fn parse(statement: &str) -> Option<ExtensionStatement> {
    let words = words(statement);
    let word = |i: usize| words.get(i).map(String::as_str).unwrap_or_default();
    let is_kw = |i: usize, keyword: &str| {
        let w = word(i);
        !is_quoted(w) && w.eq_ignore_ascii_case(keyword)
    };
    let (verb, target, core_install) = if is_kw(0, "force") && is_kw(1, "install") {
        (Verb::Install, word(2), false)
    } else if is_kw(0, "install") {
        let name = word(1);
        let core_install = match words.len() {
            2 => is_name_token(name) && !is_kw(1, "from"),
            4 => {
                is_name_token(name)
                    && !is_kw(1, "from")
                    && is_kw(2, "from")
                    && is_core_repository(word(3))
            }
            _ => false,
        };
        (Verb::Install, name, core_install)
    } else if is_kw(0, "load") {
        (Verb::Load, word(1), false)
    } else if is_kw(0, "update") && is_kw(1, "extensions") {
        (Verb::Update, "", false)
    } else {
        return None;
    };
    Some(ExtensionStatement {
        verb,
        target: unquote(target).to_string(),
        core_install,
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

/// A statement's words: split at whitespace outside quotes, with a quoted
/// stretch kept as one word with its quotes. Doubled quotes inside a quoted
/// stretch stay inside that word.
fn words(statement: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = statement.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '\'' | '"' | '`') {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            word.push(c);
            while let Some(d) = chars.next() {
                word.push(d);
                if d == c {
                    if chars.peek() == Some(&c) {
                        word.push(chars.next().unwrap());
                    } else {
                        break;
                    }
                }
            }
            out.push(std::mem::take(&mut word));
        } else if c.is_whitespace() {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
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
/// and `--` / `/* */` comments.
fn statement_spans(sql: &str) -> Vec<StatementSpan> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut first_code: Option<usize> = None;
    let mut last_code_end: usize = 0;
    let bytes = sql.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\'' | b'"' | b'`' => {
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
                current.push_str(&sql[start..i]);
                last_code_end = i;
            }
            b'$' if dollar_quote_tag(&sql[i..]).is_some() => {
                first_code.get_or_insert(i);
                let tag = dollar_quote_tag(&sql[i..]).unwrap();
                let start = i;
                i += tag.len();
                if let Some(rel_end) = sql[i..].find(tag) {
                    i += rel_end + tag.len();
                } else {
                    i = bytes.len();
                }
                current.push_str(&sql[start..i]);
                last_code_end = i;
            }
            b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                if i < bytes.len() {
                    current.push('\n');
                    i += 1;
                } else {
                    current.push(' ');
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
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
                current.push(' ');
            }
            b';' => {
                let semi_end = i + 1;
                let text = std::mem::take(&mut current);
                if let Some(start) = first_code.take() {
                    out.push(StatementSpan {
                        text,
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
                if !ch.is_whitespace() {
                    first_code.get_or_insert(i);
                    last_code_end = next;
                }
                current.push(ch);
                i = next;
            }
        }
    }

    if let Some(start) = first_code {
        out.push(StatementSpan {
            text: current,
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
        assert_eq!(one("force install spatial").verb, Verb::Install);
        assert_eq!(
            one("LOAD '/x y/h3.duckdb_extension'").target,
            "/x y/h3.duckdb_extension"
        );
        assert_eq!(one("update extensions").verb, Verb::Update);
        assert!(statements("SELECT 'INSTALL h3'; CREATE TABLE load (x INT)").is_empty());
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
        // Standalone INSTALL and INSTALL ... FROM core of built-in extensions are skipped, not refused.
        for allowed in [
            "LOAD excel; LOAD 'spatial'",
            "INSTALL spatial; LOAD spatial;",
            "INSTALL SPATIAL FROM core; LOAD spatial;",
            "INSTALL /* ext */ spatial FROM core;",
            "INSTALL \"spatial\"; INSTALL `sqlite`; INSTALL 'spatial' FROM core;",
            "LOAD excel; INSTALL excel",
        ] {
            assert_eq!(refused_when_built_in(allowed), None, "{allowed:?}");
        }

        // Everything else stays refused.
        for (sql, verb, target) in [
            ("INSTALL h3", Verb::Install, "h3"),
            ("INSTALL h3 FROM core", Verb::Install, "h3"),
            ("INSTALL spatial FROM CORE", Verb::Install, "spatial"),
            ("INSTALL spatial FROM \"Core\"", Verb::Install, "spatial"),
            ("INSTALL spatial FROM community", Verb::Install, "spatial"),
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
            ("FORCE INSTALL spatial", Verb::Install, "spatial"),
            ("FORCE INSTALL spatial FROM core", Verb::Install, "spatial"),
            (
                "INSTALL '/tmp/spatial.duckdb_extension'",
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
    }

    #[test]
    fn the_refusal_names_the_extension() {
        assert_eq!(
            one("INSTALL h3").refusal(),
            "This edition can't install the DuckDB extension h3: it runs only the DuckDB \
             extensions built into it."
        );
    }
}
