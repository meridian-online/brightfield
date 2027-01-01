//! DuckDB 2.0 SQL lexer, statement splitter, `json_serialize_sql` span aligner,
//! CTE rewriter, and scoped SQL completions for live query inspection.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use duckdb::Connection;
use serde_json::Value;

use crate::sql_gate::serialized_sql;
use crate::step_preview::{PrefixStatement, WarmSchema};

/// Multi-character operators checked in longest-first order by [`lex_sql`].
const MULTI_CHAR_OPS: &[&str] = &[
    "->>", "**=", "//=", "<<=", ">>=", "::", "->", "!=", "<>", "<=", ">=", "||", ":=", "==", "//",
    "**", "<<", ">>", "&&", "~~", "!~", "~*",
];

/// Core SQL keywords offered in [`CompletionScope::Expression`] suggestions.
const CORE_COMPLETION_KEYWORDS: &[&str] = &[
    "ALL",
    "AND",
    "AS",
    "ASC",
    "BETWEEN",
    "BY",
    "CASE",
    "CAST",
    "COLUMNS",
    "CROSS JOIN",
    "DESC",
    "DISTINCT",
    "ELSE",
    "END",
    "EXCEPT",
    "EXCLUDE",
    "FALSE",
    "FILTER",
    "FROM",
    "FULL OUTER JOIN",
    "GROUP BY",
    "HAVING",
    "ILIKE",
    "IN",
    "INNER JOIN",
    "INTERSECT",
    "IS NOT NULL",
    "IS NULL",
    "JOIN",
    "LEFT JOIN",
    "LIKE",
    "LIMIT",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER BY",
    "OVER",
    "PARTITION BY",
    "QUALIFY",
    "RECURSIVE",
    "RENAME",
    "REPLACE",
    "RIGHT JOIN",
    "SELECT",
    "THEN",
    "TRUE",
    "UNION",
    "UNION ALL",
    "USING",
    "WHEN",
    "WHERE",
    "WITH",
];

/// Words DuckDB does not take bare as the name of a table or column, less those
/// [`is_sql_keyword`] holds: the `reserved` and `type_function` words of
/// `duckdb_keywords()`. Kept apart from that list, which says what is inked as
/// a keyword (`an_accepted_name_parses_whatever_duckdb_reserves`).
const RESERVED_NAMES: &[&str] = &[
    "ANALYSE",
    "ANY",
    "ARRAY",
    "ASYMMETRIC",
    "AT",
    "AUTHORIZATION",
    "BINARY",
    "BOTH",
    "COLLATE",
    "COLLATION",
    "COLUMN",
    "CONCURRENTLY",
    "DEFERRABLE",
    "DO",
    "FETCH",
    "FOR",
    "FREEZE",
    "GENERATED",
    "GLOB",
    "INITIALLY",
    "ISNULL",
    "LAMBDA",
    "LEADING",
    "NOTNULL",
    "ONLY",
    "OVERLAPS",
    "PIVOT_LONGER",
    "PIVOT_WIDER",
    "PLACING",
    "SOME",
    "SYMMETRIC",
    "TO",
    "TRAILING",
    "TUPLE",
    "UNPACK",
    "VARIADIC",
    "VERBOSE",
];

/// Kind of token produced by [`lex_sql`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlTokenKind {
    Identifier,
    QuotedIdentifier,
    Keyword,
    Number,
    String,
    DollarString,
    LineComment,
    BlockComment,
    Punct,
    Operator,
}

/// One lexical token with its exact UTF-8 byte span in the source SQL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlToken {
    pub kind: SqlTokenKind,
    pub span: Range<usize>,
}

/// Byte spans for one top-level CTE in a `WITH` clause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CteSpan {
    pub name: String,
    pub span: Range<usize>,
    pub body_span: Range<usize>,
}

/// Completion context inferred at the cursor position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionScope {
    TableRef,
    QualifiedColumn {
        qualifier: String,
    },
    Expression {
        tables_in_scope: Vec<String>,
        ctes_in_scope: Vec<String>,
    },
}

/// Cursor-centric analysis of a SQL script for live query inspection and SQL completions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorAnalysis {
    pub active_statement_index: usize,
    pub prefix_statements: Vec<PrefixStatement>,
    pub active_select_span: Option<Range<usize>>,
    pub active_expr_span: Option<Range<usize>>,
    pub active_cte: Option<String>,
    pub ctes: Vec<CteSpan>,
    pub preview_sql: String,
    pub target_table: Option<String>,
    pub query_read_tables: BTreeSet<String>,
    pub script_in_place_tables: BTreeSet<String>,
    pub completion_scope: CompletionScope,
    pub prefix_span: Range<usize>,
    /// Lowercased table/CTE alias mapped to its underlying relation name.
    pub aliases: BTreeMap<String, String>,
}

/// Category of a SQL completion candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Table,
    Cte,
    Column,
    Function,
    Keyword,
}

/// One ranked SQL completion suggestion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlCompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: Option<String>,
}

impl SqlCompletionItem {
    /// The text accepting this item puts in the statement: [`Self::label`],
    /// with the name of a table, CTE or column quoted when it is a keyword or
    /// holds a character a bare name cannot.
    #[must_use]
    pub fn insert_text(&self) -> String {
        match self.kind {
            CompletionKind::Table | CompletionKind::Cte | CompletionKind::Column => {
                quote_ident_if_needed(&self.label)
            }
            CompletionKind::Function | CompletionKind::Keyword => self.label.clone(),
        }
    }
}

/// Leading `CREATE ... TABLE|VIEW` header metadata extracted from tokens.
struct CreateHeader {
    target_table: String,
    /// What is written before the table's name: its schema, or its database
    /// and schema.
    within: Vec<String>,
    is_table: bool,
    is_temp: bool,
    is_if_not_exists: bool,
    /// Byte offset in the script where the inner query after `AS` begins.
    query_start: Option<usize>,
}

/// Parsed metadata for one top-level statement in a script.
struct ParsedStatement {
    range: Range<usize>,
    header: Option<CreateHeader>,
    inner_range: Range<usize>,
    read_tables: BTreeSet<String>,
}

/// Candidate AST spans updated while walking DuckDB's serialized parse tree.
struct SpanSearch {
    cursor: usize,
    /// When the cursor lies inside a top-level CTE, restrict `SELECT_NODE`
    /// candidates to spans contained within that CTE's body so the enclosing
    /// query cannot leak into the CTE's scope.
    cte_body_bounds: Option<Range<usize>>,
    best_select: Option<Range<usize>>,
    active_select_node_idx: Option<usize>,
    select_nodes: Vec<(Range<usize>, Value)>,
    all_exprs: Vec<Range<usize>>,
}

/// Scan DuckDB 2.0 SQL into tokens carrying exact UTF-8 byte spans.
#[must_use]
pub fn lex_sql(sql: &str) -> Vec<SqlToken> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment (`-- ...` up to newline).
        if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            tokens.push(SqlToken {
                kind: SqlTokenKind::LineComment,
                span: start..i,
            });
            continue;
        }
        // Nested block comment (`/* /* ... */ ... */`).
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += sql[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            tokens.push(SqlToken {
                kind: SqlTokenKind::BlockComment,
                span: start..i,
            });
            continue;
        }
        // PostgreSQL/DuckDB escape string literal (`E'...'` or `e'...'`).
        if matches!(b, b'e' | b'E') && bytes.get(i + 1) == Some(&b'\'') {
            let start = i;
            i += 2;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i += sql[i..].chars().next().map_or(1, char::len_utf8);
                    }
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    if bytes.get(i) == Some(&b'\'') {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += sql[i..].chars().next().map_or(1, char::len_utf8);
            }
            tokens.push(SqlToken {
                kind: SqlTokenKind::String,
                span: start..i,
            });
            continue;
        }
        // Single-quoted string or double/backtick-quoted identifier with doubled-quote escapes.
        if matches!(b, b'\'' | b'"' | b'`') {
            let quote = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == quote {
                    i += 1;
                    if bytes.get(i) == Some(&quote) {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += sql[i..].chars().next().map_or(1, char::len_utf8);
            }
            let kind = if quote == b'\'' {
                SqlTokenKind::String
            } else {
                SqlTokenKind::QuotedIdentifier
            };
            tokens.push(SqlToken {
                kind,
                span: start..i,
            });
            continue;
        }
        // Dollar-quoted string (`$$...$$` or `$tag$...$tag$`).
        if b == b'$' {
            if let Some(tag) = dollar_quote_tag(&sql[i..]) {
                let start = i;
                i += tag.len();
                if let Some(rel_end) = sql[i..].find(tag) {
                    i += rel_end + tag.len();
                } else {
                    i = bytes.len();
                }
                tokens.push(SqlToken {
                    kind: SqlTokenKind::DollarString,
                    span: start..i,
                });
                continue;
            }
        }
        // Numeric literal (decimal, optional fraction/exponent, hex, binary).
        if b.is_ascii_digit() {
            let start = i;
            i = scan_number(bytes, i);
            tokens.push(SqlToken {
                kind: SqlTokenKind::Number,
                span: start..i,
            });
            continue;
        }
        // Identifier or SQL keyword.
        let ch = sql[i..].chars().next().unwrap_or('\0');
        if b.is_ascii_alphabetic() || b == b'_' || (!b.is_ascii() && ch.is_alphabetic()) {
            let start = i;
            i += ch.len_utf8();
            while i < bytes.len() {
                let next_b = bytes[i];
                if next_b.is_ascii_alphanumeric() || next_b == b'_' || next_b == b'$' {
                    i += 1;
                } else if !next_b.is_ascii() {
                    let next_ch = sql[i..].chars().next().unwrap_or('\0');
                    if next_ch.is_alphanumeric() {
                        i += next_ch.len_utf8();
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            let kind = if is_sql_keyword(&sql[start..i]) {
                SqlTokenKind::Keyword
            } else {
                SqlTokenKind::Identifier
            };
            tokens.push(SqlToken {
                kind,
                span: start..i,
            });
            continue;
        }
        // Multi-character operators checked longest-first.
        let rest = &sql[i..];
        if let Some(op) = MULTI_CHAR_OPS.iter().find(|op| rest.starts_with(**op)) {
            let start = i;
            i += op.len();
            tokens.push(SqlToken {
                kind: SqlTokenKind::Operator,
                span: start..i,
            });
            continue;
        }
        // Single-character punctuation or operator.
        let kind = match b {
            b'(' | b')' | b',' | b';' | b'.' | b'[' | b']' | b'{' | b'}' => SqlTokenKind::Punct,
            b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'<' | b'>' | b'!' | b':' | b'|' | b'&'
            | b'^' | b'~' | b'@' | b'?' | b'#' | b'\\' => SqlTokenKind::Operator,
            _ => SqlTokenKind::Punct,
        };
        let start = i;
        i += ch.len_utf8();
        tokens.push(SqlToken {
            kind,
            span: start..i,
        });
    }

    tokens
}

/// Split `sql` into top-level statement byte ranges separated by `;` outside
/// comments, strings, dollar strings, and parenthesised expressions.
#[must_use]
pub fn split_statements(sql: &str) -> Vec<Range<usize>> {
    let tokens = lex_sql(sql);
    let mut statements = Vec::new();
    let mut paren_depth = 0usize;
    let mut stmt_start: Option<usize> = None;
    let mut stmt_end = 0usize;

    for tok in tokens {
        if !is_code(&tok) {
            continue;
        }
        if is_punct(sql, &tok, "(") {
            paren_depth += 1;
        } else if is_punct(sql, &tok, ")") {
            paren_depth = paren_depth.saturating_sub(1);
        } else if paren_depth == 0 && is_punct(sql, &tok, ";") {
            if let Some(start) = stmt_start.take() {
                statements.push(start..stmt_end);
            }
            continue;
        }
        if stmt_start.is_none() {
            stmt_start = Some(tok.span.start);
        }
        stmt_end = tok.span.end;
    }
    if let Some(start) = stmt_start {
        statements.push(start..stmt_end);
    }

    statements
}

/// Analyse `sql` around `cursor_byte` using DuckDB's `json_serialize_sql`
/// parser with a token-level fallback for incomplete mid-typing queries.
#[must_use]
pub fn analyse_cursor(conn: &Connection, sql: &str, cursor_byte: usize) -> CursorAnalysis {
    let cursor = clamp_to_char_boundary(sql, cursor_byte);
    let all_tokens = lex_sql(sql);
    let stmt_ranges = split_statements(sql);

    if stmt_ranges.is_empty() {
        return CursorAnalysis {
            active_statement_index: 0,
            prefix_statements: Vec::new(),
            active_select_span: None,
            active_expr_span: None,
            active_cte: None,
            ctes: Vec::new(),
            preview_sql: String::new(),
            target_table: None,
            query_read_tables: BTreeSet::new(),
            script_in_place_tables: BTreeSet::new(),
            completion_scope: CompletionScope::Expression {
                tables_in_scope: Vec::new(),
                ctes_in_scope: Vec::new(),
            },
            prefix_span: cursor..cursor,
            aliases: BTreeMap::new(),
        };
    }

    let mut parsed_stmts = Vec::with_capacity(stmt_ranges.len());
    let mut active_tree: Option<Value> = None;
    let active_idx = statement_to_preview(sql, &all_tokens, &stmt_ranges, cursor);

    for (idx, range) in stmt_ranges.into_iter().enumerate() {
        let code_tokens = slice_code_tokens(&all_tokens, &range);
        let header = parse_create_header(sql, &code_tokens);
        let (inner_range, tree, read_tables) =
            collect_statement_read_tables(conn, sql, &all_tokens, &range, header.as_ref());
        if idx == active_idx {
            active_tree = tree;
        }
        parsed_stmts.push(ParsedStatement {
            range,
            header,
            inner_range,
            read_tables,
        });
    }

    let script_in_place_tables = compute_script_in_place_tables(&parsed_stmts);
    let prefix_statements = parsed_stmts[..active_idx]
        .iter()
        .map(|stmt| PrefixStatement {
            sql: sql[stmt.range.clone()].to_owned(),
            target_table: stmt
                .header
                .as_ref()
                .filter(|h| h.is_table)
                .map(|h| h.target_table.clone()),
            read_tables: stmt.read_tables.clone(),
        })
        .collect();

    let active = &parsed_stmts[active_idx];
    let target_table = active.header.as_ref().map(|h| h.target_table.clone());
    let inner_sql = &sql[active.inner_range.clone()];
    let header_end = active.inner_range.start;
    let inner_code = slice_code_tokens(&all_tokens, &active.inner_range);
    let (ctes, is_recursive, body_start_idx) = extract_top_ctes(sql, &inner_code);

    let active_cte_idx = ctes
        .iter()
        .position(|cte| cte.span.start <= cursor && cursor <= cte.span.end);
    let active_cte = active_cte_idx.map(|idx| ctes[idx].name.clone());

    let preview_sql = if let Some(idx) = active_cte_idx {
        let joined = ctes[..=idx]
            .iter()
            .map(|cte| &sql[cte.span.clone()])
            .collect::<Vec<_>>()
            .join(", ");
        let recursive = if is_recursive { "RECURSIVE " } else { "" };
        format!(
            "WITH {recursive}{joined} SELECT * FROM {}",
            quote_ident_if_needed(&ctes[idx].name)
        )
    } else {
        inner_sql.to_owned()
    };

    let (active_select_span, active_expr_span, active_select_node) = match active_tree.as_ref() {
        Some(tree) => align_spans_from_ast(
            tree,
            inner_sql,
            header_end,
            cursor,
            active_cte_idx.map(|idx| ctes[idx].body_span.clone()),
            active.inner_range.clone(),
        ),
        None => (None, None, None),
    };

    let (scope_range, ctes_in_scope) = match active_cte_idx {
        Some(idx) => {
            let end = if is_recursive { idx + 1 } else { idx };
            let names = ctes[..end].iter().map(|c| c.name.clone()).collect();
            (ctes[idx].body_span.clone(), names)
        }
        None => {
            let body_start = inner_code
                .get(body_start_idx)
                .map_or(active.inner_range.start, |t| t.span.start);
            let names = ctes.iter().map(|c| c.name.clone()).collect();
            (body_start..active.inner_range.end, names)
        }
    };

    let scope_tokens = slice_code_tokens(&all_tokens, &scope_range);
    let (ast_tables, ast_aliases) = active_select_node
        .as_ref()
        .map(collect_from_tables_and_aliases_from_ast)
        .unwrap_or_default();
    let (tables_in_scope, aliases) = if ast_tables.is_empty() {
        scan_from_tables_and_aliases(sql, &scope_tokens)
    } else {
        (ast_tables, ast_aliases)
    };

    let (completion_scope, prefix_span) =
        infer_completion_scope(sql, &scope_tokens, cursor, tables_in_scope, ctes_in_scope);

    CursorAnalysis {
        active_statement_index: active_idx,
        prefix_statements,
        active_select_span,
        active_expr_span,
        active_cte,
        ctes,
        preview_sql,
        target_table,
        query_read_tables: active.read_tables.clone(),
        script_in_place_tables,
        completion_scope,
        prefix_span,
        aliases,
    }
}

/// Compute ranked SQL completions for `scope`, `prefix`, and `schema`.
#[must_use]
pub fn complete_sql(
    scope: &CompletionScope,
    prefix: &str,
    schema: &WarmSchema,
) -> Vec<SqlCompletionItem> {
    complete_sql_in_context(scope, prefix, schema, &[], &BTreeMap::new())
}

/// Compute ranked SQL completions with visible top-level CTEs and table aliases.
#[must_use]
pub fn complete_sql_in_context(
    scope: &CompletionScope,
    prefix: &str,
    schema: &WarmSchema,
    ctes: &[CteSpan],
    aliases: &BTreeMap<String, String>,
) -> Vec<SqlCompletionItem> {
    let needle = prefix.to_ascii_lowercase();
    let mut ranked: Vec<(u8, u8, String, SqlCompletionItem)> = Vec::new();
    let mut seen: BTreeSet<(u8, String)> = BTreeSet::new();

    let mut push = |kind: CompletionKind, label: String, detail: Option<String>, priority: u8| {
        let label_lower = label.to_ascii_lowercase();
        let tier = match_tier(&label_lower, &needle);
        let Some(tier) = tier else {
            return;
        };
        if !seen.insert((priority, label_lower.clone())) {
            return;
        }
        ranked.push((
            tier,
            priority,
            label_lower,
            SqlCompletionItem {
                label,
                kind,
                detail,
            },
        ));
    };

    match scope {
        CompletionScope::TableRef => {
            for cte in ctes {
                push(
                    CompletionKind::Cte,
                    cte.name.clone(),
                    Some("CTE".to_owned()),
                    0,
                );
            }
            for (table_name, cols) in &schema.tables {
                push(
                    CompletionKind::Table,
                    table_name.clone(),
                    Some(format!("{} columns", cols.len())),
                    1,
                );
            }
        }
        CompletionScope::QualifiedColumn { qualifier } => {
            let qual_lower = qualifier.to_ascii_lowercase();
            let target_table = aliases
                .get(&qual_lower)
                .map_or(qualifier.as_str(), String::as_str);
            if let Some((_, cols)) = schema
                .tables
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(target_table))
            {
                for (col_name, col_type) in cols {
                    push(
                        CompletionKind::Column,
                        col_name.clone(),
                        Some(col_type.clone()),
                        0,
                    );
                }
            }
        }
        CompletionScope::Expression {
            tables_in_scope,
            ctes_in_scope,
        } => {
            for table_ref in tables_in_scope {
                if let Some((_, cols)) = schema
                    .tables
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(table_ref))
                {
                    for (col_name, col_type) in cols {
                        push(
                            CompletionKind::Column,
                            col_name.clone(),
                            Some(col_type.clone()),
                            0,
                        );
                    }
                }
            }
            for cte_name in ctes_in_scope {
                push(
                    CompletionKind::Cte,
                    cte_name.clone(),
                    Some("CTE".to_owned()),
                    1,
                );
            }
            for func in &schema.functions {
                push(
                    CompletionKind::Function,
                    func.clone(),
                    Some("function".to_owned()),
                    2,
                );
            }
            for kw in CORE_COMPLETION_KEYWORDS {
                push(CompletionKind::Keyword, (*kw).to_owned(), None, 3);
            }
        }
    }

    ranked.sort_by(|a, b| (a.0, a.1, &a.2, &a.3.label).cmp(&(b.0, b.1, &b.2, &b.3.label)));
    ranked.into_iter().map(|(_, _, _, item)| item).collect()
}

/// Compute ranked SQL completions directly from a [`CursorAnalysis`].
#[must_use]
pub fn complete_sql_for_cursor(
    analysis: &CursorAnalysis,
    prefix: &str,
    schema: &WarmSchema,
) -> Vec<SqlCompletionItem> {
    complete_sql_in_context(
        &analysis.completion_scope,
        prefix,
        schema,
        &analysis.ctes,
        &analysis.aliases,
    )
}

fn match_tier(label_lower: &str, needle: &str) -> Option<u8> {
    if needle.is_empty() || label_lower.starts_with(needle) {
        Some(0)
    } else if label_lower.contains(needle) {
        Some(1)
    } else {
        None
    }
}

fn clamp_to_char_boundary(sql: &str, byte: usize) -> usize {
    let mut idx = byte.min(sql.len());
    while idx > 0 && !sql.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn trim_whitespace(sql: &str, mut start: usize, mut end: usize) -> Range<usize> {
    let bytes = sql.as_bytes();
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    start..end
}

fn dollar_quote_tag(rest: &str) -> Option<&str> {
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let mut i = 1;
    if bytes.get(i) == Some(&b'$') {
        return Some(&rest[..2]);
    }
    let first = *bytes.get(i)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    i += 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    (bytes.get(i) == Some(&b'$')).then_some(&rest[..=i])
}

fn scan_number(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    if bytes[i] == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X')) {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    if bytes[i] == b'0' && matches!(bytes.get(i + 1), Some(b'b' | b'B')) {
        i += 2;
        while i < bytes.len() && matches!(bytes[i], b'0' | b'1' | b'_') {
            i += 1;
        }
        return i;
    }
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let exp_start = i;
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if bytes.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
                j += 1;
            }
            i = j;
        } else {
            i = exp_start;
        }
    }
    i
}

fn is_sql_keyword(word: &str) -> bool {
    if !word.is_ascii() {
        return false;
    }
    matches!(
        word.to_ascii_uppercase().as_str(),
        "ALL"
            | "ALTER"
            | "ANALYZE"
            | "AND"
            | "ANTI"
            | "AS"
            | "ASC"
            | "ASOF"
            | "ATTACH"
            | "BETWEEN"
            | "BIGINT"
            | "BOOLEAN"
            | "BY"
            | "CASE"
            | "CAST"
            | "CHECK"
            | "COLUMNS"
            | "CONSTRAINT"
            | "COPY"
            | "CREATE"
            | "CROSS"
            | "CURRENT"
            | "DATE"
            | "DECIMAL"
            | "DEFAULT"
            | "DELETE"
            | "DESC"
            | "DESCRIBE"
            | "DETACH"
            | "DISTINCT"
            | "DOUBLE"
            | "DROP"
            | "ELSE"
            | "END"
            | "ENUM"
            | "EXCEPT"
            | "EXCLUDE"
            | "EXISTS"
            | "EXPLAIN"
            | "EXPORT"
            | "FALSE"
            | "FILTER"
            | "FIRST"
            | "FLOAT"
            | "FOLLOWING"
            | "FOREIGN"
            | "FROM"
            | "FULL"
            | "GLOBAL"
            | "GROUP"
            | "GROUPS"
            | "HAVING"
            | "IF"
            | "ILIKE"
            | "IN"
            | "INNER"
            | "INSERT"
            | "INTEGER"
            | "INTERSECT"
            | "INTERVAL"
            | "INTO"
            | "IS"
            | "JOIN"
            | "KEY"
            | "LAST"
            | "LATERAL"
            | "LEFT"
            | "LIKE"
            | "LIMIT"
            | "LIST"
            | "LOCAL"
            | "MACRO"
            | "MAP"
            | "MATERIALIZED"
            | "NATURAL"
            | "NOT"
            | "NULL"
            | "NULLS"
            | "OFFSET"
            | "ON"
            | "OR"
            | "ORDER"
            | "OUTER"
            | "OVER"
            | "PARTITION"
            | "PIVOT"
            | "POSITIONAL"
            | "PRECEDING"
            | "PRIMARY"
            | "QUALIFY"
            | "RANGE"
            | "RECURSIVE"
            | "REFERENCES"
            | "RENAME"
            | "REPLACE"
            | "RETURNING"
            | "RIGHT"
            | "ROW"
            | "ROWS"
            | "SAMPLE"
            | "SELECT"
            | "SEMI"
            | "SET"
            | "SHOW"
            | "SIMILAR"
            | "STRUCT"
            | "SUMMARIZE"
            | "TABLE"
            | "TABLESAMPLE"
            | "TEMP"
            | "TEMPORARY"
            | "THEN"
            | "TIME"
            | "TIMESTAMP"
            | "TRUE"
            | "TRUNCATE"
            | "TRY_CAST"
            | "TYPE"
            | "UNBOUNDED"
            | "UNION"
            | "UNIQUE"
            | "UNNEST"
            | "UNPIVOT"
            | "UPDATE"
            | "USING"
            | "VALUES"
            | "VARCHAR"
            | "VARIABLE"
            | "VIEW"
            | "WHEN"
            | "WHERE"
            | "WINDOW"
            | "WITH"
            | "XOR"
    )
}

pub(crate) fn is_code(tok: &SqlToken) -> bool {
    !matches!(
        tok.kind,
        SqlTokenKind::LineComment | SqlTokenKind::BlockComment
    )
}

pub(crate) fn is_word(sql: &str, tok: &SqlToken, word: &str) -> bool {
    matches!(tok.kind, SqlTokenKind::Keyword | SqlTokenKind::Identifier)
        && sql[tok.span.clone()].eq_ignore_ascii_case(word)
}

pub(crate) fn is_ident_like(tok: &SqlToken) -> bool {
    matches!(
        tok.kind,
        SqlTokenKind::Identifier | SqlTokenKind::QuotedIdentifier | SqlTokenKind::Keyword
    )
}

pub(crate) fn is_punct(sql: &str, tok: &SqlToken, punct: &str) -> bool {
    tok.kind == SqlTokenKind::Punct && &sql[tok.span.clone()] == punct
}

pub(crate) fn unquote_ident(sql: &str, tok: &SqlToken) -> String {
    let raw = &sql[tok.span.clone()];
    match tok.kind {
        SqlTokenKind::QuotedIdentifier => {
            if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                inner.replace("\"\"", "\"")
            } else if let Some(inner) = raw.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
                inner.replace("``", "`")
            } else {
                raw.to_owned()
            }
        }
        _ => raw.to_owned(),
    }
}

/// `name` as SQL spells it: bare where DuckDB reads it bare, and quoted otherwise.
pub(crate) fn quote_ident_if_needed(name: &str) -> String {
    let mut chars = name.chars();
    let plain = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !is_sql_keyword(name)
        && !RESERVED_NAMES.iter().any(|w| w.eq_ignore_ascii_case(name));
    if plain {
        name.to_owned()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

fn slice_code_tokens(tokens: &[SqlToken], range: &Range<usize>) -> Vec<SqlToken> {
    tokens
        .iter()
        .filter(|tok| is_code(tok) && tok.span.start >= range.start && tok.span.end <= range.end)
        .cloned()
        .collect()
}

pub(crate) fn matching_rparen(sql: &str, tokens: &[SqlToken], lparen_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(lparen_idx) {
        if is_punct(sql, tok, "(") {
            depth += 1;
        } else if is_punct(sql, tok, ")") {
            depth -= 1;
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn locate_active_statement(stmt_ranges: &[Range<usize>], cursor: usize) -> usize {
    for (idx, range) in stmt_ranges.iter().enumerate() {
        if cursor <= range.end {
            return idx;
        }
    }
    stmt_ranges.len().saturating_sub(1)
}

/// The statement the preview shows for `cursor`: the one it is in, or, when that
/// one only prepares the session and so has no rows, the next that does more.
/// A load step opens with the cursor on such a statement.
fn statement_to_preview(
    sql: &str,
    tokens: &[SqlToken],
    stmt_ranges: &[Range<usize>],
    cursor: usize,
) -> usize {
    let at = locate_active_statement(stmt_ranges, cursor);
    let prepares_session = |range: &Range<usize>| {
        slice_code_tokens(tokens, range).first().is_some_and(|t| {
            ["SET", "RESET", "INSTALL", "LOAD", "ATTACH", "DETACH"]
                .iter()
                .any(|word| is_word(sql, t, word))
        })
    };
    stmt_ranges[at..]
        .iter()
        .position(|range| !prepares_session(range))
        .map_or(at, |further| at + further)
}

/// The names of the views the statements of `sql` make and leave in the
/// database, each with the schema it is written with, except `main`. A view's
/// rows are read from its tables each time it is.
#[must_use]
pub fn views_made(sql: &str) -> Vec<String> {
    let tokens = lex_sql(sql);
    let statements = split_statements(sql);
    let made = statements.iter().filter_map(|range| {
        let statement = slice_code_tokens(&tokens, range);
        parse_create_header(sql, &statement).filter(|header| !header.is_table && !header.is_temp)
    });
    made.map(|header| {
        let mut path = header.within;
        path.retain(|part| !part.eq_ignore_ascii_case("main"));
        path.push(header.target_table);
        path.join(".")
    })
    .collect()
}

/// Whether the table a statement of `sql` makes may not be the one a run's
/// record counts by its bare name: `CREATE ... IF NOT EXISTS` leaves one it
/// finds in place, and a temporary one or one in a schema other than `main` is
/// not counted.
pub(crate) fn makes_a_table_not_counted(sql: &str) -> bool {
    let tokens = lex_sql(sql);
    split_statements(sql).iter().any(|range| {
        let statement = slice_code_tokens(&tokens, range);
        parse_create_header(sql, &statement).is_some_and(|header| {
            let in_main = match header.within.as_slice() {
                [] => true,
                [schema] => schema.eq_ignore_ascii_case("main"),
                _ => false,
            };
            header.is_if_not_exists || header.is_temp || !in_main
        })
    })
}

fn parse_create_header(sql: &str, tokens: &[SqlToken]) -> Option<CreateHeader> {
    let first = tokens.first()?;
    if !is_word(sql, first, "CREATE") {
        return None;
    }
    let mut idx = 1;
    if tokens.get(idx).is_some_and(|t| is_word(sql, t, "OR"))
        && tokens
            .get(idx + 1)
            .is_some_and(|t| is_word(sql, t, "REPLACE"))
    {
        idx += 2;
    }
    let mut is_temp = false;
    if tokens
        .get(idx)
        .is_some_and(|t| is_word(sql, t, "TEMP") || is_word(sql, t, "TEMPORARY"))
    {
        is_temp = true;
        idx += 1;
    }
    let kind_tok = tokens.get(idx)?;
    let is_table = if is_word(sql, kind_tok, "TABLE") {
        true
    } else if is_word(sql, kind_tok, "VIEW") {
        false
    } else {
        return None;
    };
    idx += 1;

    let mut is_if_not_exists = false;
    if tokens.get(idx).is_some_and(|t| is_word(sql, t, "IF"))
        && tokens.get(idx + 1).is_some_and(|t| is_word(sql, t, "NOT"))
        && tokens
            .get(idx + 2)
            .is_some_and(|t| is_word(sql, t, "EXISTS"))
    {
        is_if_not_exists = true;
        idx += 3;
    }

    let mut parts = Vec::new();
    while let Some(tok) = tokens.get(idx) {
        if !is_ident_like(tok) {
            break;
        }
        parts.push(unquote_ident(sql, tok));
        idx += 1;
        if tokens.get(idx).is_some_and(|t| is_punct(sql, t, ".")) {
            idx += 1;
            continue;
        }
        break;
    }
    let target_table = parts.pop()?;
    if parts
        .first()
        .is_some_and(|db| db.eq_ignore_ascii_case("temp"))
    {
        is_temp = true;
    }

    if tokens.get(idx).is_some_and(|t| is_punct(sql, t, "(")) {
        if let Some(rparen) = matching_rparen(sql, tokens, idx) {
            idx = rparen + 1;
        }
    }
    let query_start = if tokens.get(idx).is_some_and(|t| is_word(sql, t, "AS")) {
        tokens.get(idx + 1).map(|t| t.span.start)
    } else {
        None
    };

    Some(CreateHeader {
        target_table,
        within: parts,
        is_table,
        is_temp,
        is_if_not_exists,
        query_start,
    })
}

fn extract_top_ctes(sql: &str, tokens: &[SqlToken]) -> (Vec<CteSpan>, bool, usize) {
    let Some(first) = tokens.first() else {
        return (Vec::new(), false, 0);
    };
    if !is_word(sql, first, "WITH") {
        return (Vec::new(), false, 0);
    }
    let mut idx = 1;
    let mut is_recursive = false;
    if tokens
        .get(idx)
        .is_some_and(|t| is_word(sql, t, "RECURSIVE"))
    {
        is_recursive = true;
        idx += 1;
    }

    let mut ctes = Vec::new();
    while let Some(name_tok) = tokens.get(idx) {
        if !is_ident_like(name_tok) {
            break;
        }
        let name = unquote_ident(sql, name_tok);
        let span_start = name_tok.span.start;
        idx += 1;

        if tokens.get(idx).is_some_and(|t| is_punct(sql, t, "(")) {
            let Some(rparen) = matching_rparen(sql, tokens, idx) else {
                break;
            };
            idx = rparen + 1;
        }
        if !tokens.get(idx).is_some_and(|t| is_word(sql, t, "AS")) {
            break;
        }
        idx += 1;

        if tokens.get(idx).is_some_and(|t| is_word(sql, t, "NOT"))
            && tokens
                .get(idx + 1)
                .is_some_and(|t| is_word(sql, t, "MATERIALIZED"))
        {
            idx += 2;
        } else if tokens
            .get(idx)
            .is_some_and(|t| is_word(sql, t, "MATERIALIZED"))
        {
            idx += 1;
        }

        if !tokens.get(idx).is_some_and(|t| is_punct(sql, t, "(")) {
            break;
        }
        let Some(rparen) = matching_rparen(sql, tokens, idx) else {
            break;
        };
        let body_span = trim_whitespace(sql, tokens[idx].span.end, tokens[rparen].span.start);
        let span = span_start..tokens[rparen].span.end;
        ctes.push(CteSpan {
            name,
            span,
            body_span,
        });
        idx = rparen + 1;

        if tokens.get(idx).is_some_and(|t| is_punct(sql, t, ",")) {
            idx += 1;
            continue;
        }
        break;
    }

    (ctes, is_recursive, idx)
}

pub(crate) fn read_tables_in_sql(conn: &Connection, sql: &str) -> BTreeSet<String> {
    let all_tokens = lex_sql(sql);
    let mut tables = BTreeSet::new();
    for range in split_statements(sql) {
        let code_tokens = slice_code_tokens(&all_tokens, &range);
        let header = parse_create_header(sql, &code_tokens);
        let (_, _, stmt_tables) =
            collect_statement_read_tables(conn, sql, &all_tokens, &range, header.as_ref());
        tables.extend(stmt_tables);
    }
    tables
}

fn collect_statement_read_tables(
    conn: &Connection,
    sql: &str,
    all_tokens: &[SqlToken],
    range: &Range<usize>,
    header: Option<&CreateHeader>,
) -> (Range<usize>, Option<Value>, BTreeSet<String>) {
    let inner_range = match header.and_then(|h| h.query_start) {
        Some(start) if start <= range.end => trim_whitespace(sql, start, range.end),
        _ => range.clone(),
    };
    let inner_sql = &sql[inner_range.clone()];
    let tree = serialized_sql(conn, inner_sql).ok();
    let tables = match tree.as_ref() {
        Some(parsed) => collect_ast_read_tables(parsed),
        None => {
            let inner_code = slice_code_tokens(all_tokens, &inner_range);
            let (ctes, _, body_idx) = extract_top_ctes(sql, &inner_code);
            let mut bound: BTreeSet<String> = BTreeSet::new();
            let mut tables = BTreeSet::new();
            for cte in &ctes {
                let cte_code = slice_code_tokens(all_tokens, &cte.body_span);
                let (cte_tables, _) = scan_from_tables_and_aliases(sql, &cte_code);
                for tbl in cte_tables {
                    if !bound.contains(&tbl.to_ascii_lowercase()) {
                        tables.insert(tbl);
                    }
                }
                bound.insert(cte.name.to_ascii_lowercase());
            }
            let (body_tables, _) = scan_from_tables_and_aliases(sql, &inner_code[body_idx..]);
            for tbl in body_tables {
                if !bound.contains(&tbl.to_ascii_lowercase()) {
                    tables.insert(tbl);
                }
            }
            tables
        }
    };
    (inner_range, tree, tables)
}

fn collect_ast_read_tables(tree: &Value) -> BTreeSet<String> {
    let mut tables = BTreeSet::new();
    let mut seen_lower = BTreeSet::new();
    let bound = BTreeSet::new();
    if let Some(statements) = tree.get("statements").and_then(Value::as_array) {
        for stmt in statements {
            collect_base_tables_scoped(&stmt["node"], &bound, &mut seen_lower, &mut tables);
        }
    }
    tables
}

fn collect_base_tables_scoped(
    node: &Value,
    bound: &BTreeSet<String>,
    seen_lower: &mut BTreeSet<String>,
    out: &mut BTreeSet<String>,
) {
    match node {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("BASE_TABLE") {
                if let Some(name) = map.get("table_name").and_then(Value::as_str) {
                    let lower = name.to_ascii_lowercase();
                    if !name.is_empty() && !bound.contains(&lower) && seen_lower.insert(lower) {
                        out.insert(name.to_owned());
                    }
                }
            }
            let mut local_bound = bound.clone();
            if let Some(entries) = map
                .get("cte_map")
                .and_then(|m| m.get("map"))
                .and_then(Value::as_array)
            {
                for entry in entries {
                    let key = entry.get("key").and_then(Value::as_str);
                    let is_recursive = entry
                        .get("value")
                        .and_then(|v| v.get("query_node"))
                        .and_then(|q| q.get("type"))
                        .and_then(Value::as_str)
                        == Some("RECURSIVE_CTE_NODE");
                    if is_recursive {
                        if let Some(k) = key {
                            local_bound.insert(k.to_ascii_lowercase());
                        }
                    }
                    if let Some(val) = entry.get("value") {
                        collect_base_tables_scoped(val, &local_bound, seen_lower, out);
                    }
                    if !is_recursive {
                        if let Some(k) = key {
                            local_bound.insert(k.to_ascii_lowercase());
                        }
                    }
                }
            }
            for (k, v) in map {
                if k == "cte_map" {
                    continue;
                }
                collect_base_tables_scoped(v, &local_bound, seen_lower, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_base_tables_scoped(item, bound, seen_lower, out);
            }
        }
        _ => {}
    }
}

fn compute_script_in_place_tables(stmts: &[ParsedStatement]) -> BTreeSet<String> {
    let mut created_earlier: BTreeSet<String> = BTreeSet::new();
    let mut read_from_db: BTreeMap<String, String> = BTreeMap::new();
    let mut in_place: BTreeSet<String> = BTreeSet::new();

    for stmt in stmts {
        for read in &stmt.read_tables {
            let lower = read.to_ascii_lowercase();
            if !created_earlier.contains(&lower) {
                read_from_db.entry(lower).or_insert_with(|| read.clone());
            }
        }
        if let Some(header) = stmt.header.as_ref() {
            if header.is_table && !header.is_if_not_exists && !header.is_temp {
                let lower = header.target_table.to_ascii_lowercase();
                if let Some(orig) = read_from_db.get(&lower) {
                    in_place.insert(orig.clone());
                }
                created_earlier.insert(lower);
            }
        }
    }

    in_place
}

fn align_spans_from_ast(
    tree: &Value,
    inner_sql: &str,
    header_end: usize,
    cursor: usize,
    cte_body_bounds: Option<Range<usize>>,
    inner_range: Range<usize>,
) -> (Option<Range<usize>>, Option<Range<usize>>, Option<Value>) {
    let Some(root) = tree
        .get("statements")
        .and_then(Value::as_array)
        .and_then(|s| s.first())
        .and_then(|s| s.get("node"))
    else {
        return (None, None, None);
    };

    let mut search = SpanSearch {
        cursor,
        cte_body_bounds: cte_body_bounds.clone(),
        best_select: None,
        active_select_node_idx: None,
        select_nodes: Vec::new(),
        all_exprs: Vec::new(),
    };
    walk_ast_spans(root, inner_sql, header_end, &mut search);

    let active_select_span = search
        .best_select
        .or_else(|| cte_body_bounds.clone())
        .or(Some(inner_range));
    let active_select_node = search
        .active_select_node_idx
        .and_then(|idx| search.select_nodes.get(idx))
        .map(|(_, node)| node.clone())
        .or_else(|| {
            (cte_body_bounds.is_none()
                && root.get("type").and_then(Value::as_str) == Some("SELECT_NODE"))
            .then(|| root.clone())
        });

    let mut best_expr: Option<Range<usize>> = None;
    for span in search.all_exprs {
        if !contains_inclusive(&span, cursor) {
            continue;
        }
        if let Some(sel) = active_select_span.as_ref() {
            if span.start < sel.start || span.end > sel.end {
                continue;
            }
        }
        let replace = match best_expr.as_ref() {
            None => true,
            Some(prev) => span_len(&span) <= span_len(prev),
        };
        if replace {
            best_expr = Some(span);
        }
    }

    (active_select_span, best_expr, active_select_node)
}

fn walk_ast_spans(node: &Value, inner_sql: &str, header_end: usize, search: &mut SpanSearch) {
    match node {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("SELECT_NODE") {
                if let Some(span) = node_span(node, inner_sql, header_end) {
                    let within_bounds = search
                        .cte_body_bounds
                        .as_ref()
                        .is_none_or(|bounds| span.start >= bounds.start && span.end <= bounds.end);
                    if within_bounds {
                        let idx = search.select_nodes.len();
                        search.select_nodes.push((span.clone(), node.clone()));
                        if contains_inclusive(&span, search.cursor) {
                            let replace = match search.best_select.as_ref() {
                                None => true,
                                Some(prev) => span_len(&span) <= span_len(prev),
                            };
                            if replace {
                                search.best_select = Some(span);
                                search.active_select_node_idx = Some(idx);
                            }
                        }
                    }
                }
            }
            if is_expr_or_ref_node(map) {
                if let Some(span) = node_span(node, inner_sql, header_end) {
                    search.all_exprs.push(span);
                }
            }
            for value in map.values() {
                walk_ast_spans(value, inner_sql, header_end, search);
            }
        }
        Value::Array(items) => {
            for item in items {
                walk_ast_spans(item, inner_sql, header_end, search);
            }
        }
        _ => {}
    }
}

fn is_expr_or_ref_node(map: &serde_json::Map<String, Value>) -> bool {
    if map.get("type").and_then(Value::as_str) == Some("BASE_TABLE") {
        return true;
    }
    matches!(
        map.get("class").and_then(Value::as_str),
        Some(
            "COLUMN_REF"
                | "FUNCTION"
                | "CONSTANT"
                | "CAST"
                | "CASE"
                | "CONJUNCTION"
                | "COMPARISON"
                | "BETWEEN"
                | "OPERATOR"
                | "STAR"
                | "WINDOW"
                | "SUBQUERY"
                | "LAMBDA"
                | "POSITIONAL_REFERENCE"
                | "PARAMETER"
        )
    )
}

fn node_span(node: &Value, inner_sql: &str, header_end: usize) -> Option<Range<usize>> {
    let start = usize::try_from(node.get("query_location")?.as_u64()?).ok()?;
    let len = usize::try_from(node.get("query_location_length")?.as_u64()?).ok()?;
    if len == 0 || start > inner_sql.len() || !inner_sql.is_char_boundary(start) {
        return None;
    }
    let end = start.checked_add(len)?;
    if end > inner_sql.len() || !inner_sql.is_char_boundary(end) {
        return None;
    }
    Some((header_end + start)..(header_end + end))
}

fn contains_inclusive(span: &Range<usize>, pos: usize) -> bool {
    span.start <= pos && pos <= span.end
}

fn span_len(span: &Range<usize>) -> usize {
    span.end.saturating_sub(span.start)
}

fn collect_from_tables_and_aliases_from_ast(
    select_node: &Value,
) -> (Vec<String>, BTreeMap<String, String>) {
    let mut tables = Vec::new();
    let mut seen = BTreeSet::new();
    let mut aliases = BTreeMap::new();
    if let Some(from) = select_node.get("from_table") {
        walk_from_node(from, &mut seen, &mut tables, &mut aliases);
    }
    (tables, aliases)
}

fn walk_from_node(
    node: &Value,
    seen: &mut BTreeSet<String>,
    tables: &mut Vec<String>,
    aliases: &mut BTreeMap<String, String>,
) {
    let Some(kind) = node.get("type").and_then(Value::as_str) else {
        return;
    };
    match kind {
        "BASE_TABLE" => {
            if let Some(name) = node
                .get("table_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                if seen.insert(name.to_ascii_lowercase()) {
                    tables.push(name.to_owned());
                }
                if let Some(alias) = node
                    .get("alias")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    aliases.insert(alias.to_ascii_lowercase(), name.to_owned());
                }
            }
        }
        "JOIN" | "CROSS_PRODUCT" => {
            if let Some(left) = node.get("left") {
                walk_from_node(left, seen, tables, aliases);
            }
            if let Some(right) = node.get("right") {
                walk_from_node(right, seen, tables, aliases);
            }
        }
        _ => {}
    }
}

fn scan_from_tables_and_aliases(
    sql: &str,
    tokens: &[SqlToken],
) -> (Vec<String>, BTreeMap<String, String>) {
    let mut tables = Vec::new();
    let mut seen = BTreeSet::new();
    let mut aliases = BTreeMap::new();
    let mut paren_depth = 0usize;
    let mut in_from_clause = false;
    let mut idx = 0;

    while idx < tokens.len() {
        let tok = &tokens[idx];
        if is_punct(sql, tok, "(") {
            paren_depth += 1;
            idx += 1;
            continue;
        }
        if is_punct(sql, tok, ")") {
            paren_depth = paren_depth.saturating_sub(1);
            idx += 1;
            continue;
        }
        if paren_depth == 0 {
            if is_word(sql, tok, "FROM") || is_word(sql, tok, "JOIN") {
                in_from_clause = true;
                idx += 1;
                if let Some((table_name, alias, next_idx)) = parse_table_ref(sql, tokens, idx) {
                    if seen.insert(table_name.to_ascii_lowercase()) {
                        tables.push(table_name.clone());
                    }
                    if let Some(a) = alias {
                        aliases.insert(a.to_ascii_lowercase(), table_name);
                    }
                    idx = next_idx;
                    continue;
                }
                continue;
            }
            if in_from_clause && is_punct(sql, tok, ",") {
                idx += 1;
                if let Some((table_name, alias, next_idx)) = parse_table_ref(sql, tokens, idx) {
                    if seen.insert(table_name.to_ascii_lowercase()) {
                        tables.push(table_name.clone());
                    }
                    if let Some(a) = alias {
                        aliases.insert(a.to_ascii_lowercase(), table_name);
                    }
                    idx = next_idx;
                    continue;
                }
                continue;
            }
            if is_from_clause_terminator(sql, tok) {
                in_from_clause = false;
            }
        }
        idx += 1;
    }

    (tables, aliases)
}

fn parse_table_ref(
    sql: &str,
    tokens: &[SqlToken],
    mut idx: usize,
) -> Option<(String, Option<String>, usize)> {
    let first = tokens.get(idx)?;
    if !is_ident_like(first) || is_from_clause_keyword(sql, first) {
        return None;
    }
    let mut parts = Vec::new();
    while let Some(tok) = tokens.get(idx) {
        if !is_ident_like(tok) {
            break;
        }
        parts.push(unquote_ident(sql, tok));
        idx += 1;
        if tokens.get(idx).is_some_and(|t| is_punct(sql, t, ".")) {
            idx += 1;
            continue;
        }
        break;
    }
    // Skip table functions like `read_csv(...)`.
    if tokens.get(idx).is_some_and(|t| is_punct(sql, t, "(")) {
        return None;
    }
    let table_name = parts.pop()?;
    let mut alias = None;
    if tokens.get(idx).is_some_and(|t| is_word(sql, t, "AS")) {
        if let Some(alias_tok) = tokens.get(idx + 1).filter(|t| is_ident_like(t)) {
            alias = Some(unquote_ident(sql, alias_tok));
            idx += 2;
        }
    } else if let Some(alias_tok) = tokens
        .get(idx)
        .filter(|t| is_ident_like(t) && !is_from_clause_keyword(sql, t))
    {
        alias = Some(unquote_ident(sql, alias_tok));
        idx += 1;
    }
    Some((table_name, alias, idx))
}

fn is_from_clause_terminator(sql: &str, tok: &SqlToken) -> bool {
    matches!(tok.kind, SqlTokenKind::Keyword | SqlTokenKind::Identifier)
        && matches!(
            sql[tok.span.clone()].to_ascii_uppercase().as_str(),
            "WHERE"
                | "SELECT"
                | "GROUP"
                | "HAVING"
                | "QUALIFY"
                | "ORDER"
                | "LIMIT"
                | "OFFSET"
                | "WINDOW"
                | "UNION"
                | "INTERSECT"
                | "EXCEPT"
                | "SET"
                | "VALUES"
                | "INTO"
                | "RETURNING"
                | "PIVOT"
                | "UNPIVOT"
        )
}

fn is_from_clause_keyword(sql: &str, tok: &SqlToken) -> bool {
    is_from_clause_terminator(sql, tok)
        || (matches!(tok.kind, SqlTokenKind::Keyword | SqlTokenKind::Identifier)
            && matches!(
                sql[tok.span.clone()].to_ascii_uppercase().as_str(),
                "JOIN"
                    | "INNER"
                    | "LEFT"
                    | "RIGHT"
                    | "FULL"
                    | "OUTER"
                    | "CROSS"
                    | "NATURAL"
                    | "ANTI"
                    | "SEMI"
                    | "POSITIONAL"
                    | "ASOF"
                    | "ON"
                    | "USING"
                    | "SAMPLE"
                    | "TABLESAMPLE"
                    | "LATERAL"
                    | "FROM"
            ))
}

fn infer_completion_scope(
    sql: &str,
    scope_tokens: &[SqlToken],
    cursor: usize,
    tables_in_scope: Vec<String>,
    ctes_in_scope: Vec<String>,
) -> (CompletionScope, Range<usize>) {
    let mut prefix_span = cursor..cursor;
    let mut prev_idx: Option<usize> = None;

    for (idx, tok) in scope_tokens.iter().enumerate() {
        if tok.span.start < cursor
            && cursor <= tok.span.end
            && matches!(tok.kind, SqlTokenKind::Identifier | SqlTokenKind::Keyword)
        {
            prefix_span = tok.span.start..cursor;
            prev_idx = idx.checked_sub(1);
            break;
        }
        if tok.span.end <= cursor {
            prev_idx = Some(idx);
        } else {
            break;
        }
    }

    let Some(prev_i) = prev_idx else {
        return (
            CompletionScope::Expression {
                tables_in_scope,
                ctes_in_scope,
            },
            prefix_span,
        );
    };
    let prev = &scope_tokens[prev_i];

    if is_punct(sql, prev, ".") {
        if let Some(qual_tok) = prev_i
            .checked_sub(1)
            .and_then(|i| scope_tokens.get(i))
            .filter(|t| is_ident_like(t))
        {
            return (
                CompletionScope::QualifiedColumn {
                    qualifier: unquote_ident(sql, qual_tok),
                },
                prefix_span,
            );
        }
    }

    if is_word(sql, prev, "FROM")
        || is_word(sql, prev, "JOIN")
        || is_word(sql, prev, "INTO")
        || is_word(sql, prev, "UPDATE")
        || (is_punct(sql, prev, ",") && inside_from_clause_at(sql, scope_tokens, prev_i))
    {
        return (CompletionScope::TableRef, prefix_span);
    }

    (
        CompletionScope::Expression {
            tables_in_scope,
            ctes_in_scope,
        },
        prefix_span,
    )
}

fn inside_from_clause_at(sql: &str, tokens: &[SqlToken], up_to: usize) -> bool {
    let mut stack = vec![false];
    for tok in &tokens[..up_to] {
        if is_punct(sql, tok, "(") {
            stack.push(false);
            continue;
        }
        if is_punct(sql, tok, ")") {
            if stack.len() > 1 {
                stack.pop();
            } else {
                stack[0] = false;
            }
            continue;
        }
        if let Some(in_from) = stack.last_mut() {
            if is_word(sql, tok, "FROM") || is_word(sql, tok, "JOIN") {
                *in_from = true;
            } else if is_from_clause_terminator(sql, tok)
                || is_word(sql, tok, "ON")
                || is_word(sql, tok, "USING")
            {
                *in_from = false;
            }
        }
    }
    *stack.last().unwrap_or(&false)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use duckdb::Connection;

    use super::{
        analyse_cursor, complete_sql, complete_sql_for_cursor, complete_sql_in_context, lex_sql,
        split_statements, CompletionKind, CompletionScope, CteSpan, SqlCompletionItem,
        SqlTokenKind,
    };
    use crate::sql_gate::probe_statement_count;
    use crate::step_preview::WarmSchema;

    fn test_conn() -> Connection {
        Connection::open_in_memory().expect("in-memory DuckDB")
    }

    fn tok_pairs(sql: &str) -> Vec<(SqlTokenKind, &str)> {
        lex_sql(sql)
            .into_iter()
            .map(|t| (t.kind, &sql[t.span]))
            .collect()
    }

    #[test]
    fn a_view_is_named_with_its_schema_and_a_temporary_one_is_not_named() {
        let sql = "CREATE VIEW recent AS SELECT 1; CREATE OR REPLACE VIEW main.late AS SELECT 2; \
                   CREATE VIEW sales.recent AS SELECT 3; CREATE TEMP VIEW held AS SELECT 4; \
                   CREATE TABLE kept AS SELECT 5";
        assert_eq!(super::views_made(sql), ["recent", "late", "sales.recent"]);
    }

    /// Taking a name leaves a statement DuckDB parses, though the name is a
    /// word it reserves, and an ordinary name stays bare.
    #[test]
    fn an_accepted_name_parses_whatever_duckdb_reserves() {
        let conn = test_conn();
        let mut words = conn
            .prepare(
                "SELECT DISTINCT keyword_name FROM duckdb_keywords() \
                 WHERE keyword_category IN ('reserved', 'type_function')",
            )
            .expect("duckdb_keywords");
        let words: Vec<String> = words
            .query_map([], |r| r.get(0))
            .expect("the words")
            .collect::<Result<_, _>>()
            .expect("each a word");
        assert!(words.iter().any(|w| w.eq_ignore_ascii_case("to")));
        let name = |label: &str| {
            SqlCompletionItem {
                label: label.to_owned(),
                kind: CompletionKind::Column,
                detail: None,
            }
            .insert_text()
        };
        for word in words {
            let name = name(&word);
            let sql = format!("WITH {name} AS (SELECT 1 AS {name}) SELECT {name} FROM {name}");
            assert!(conn.prepare(&sql).is_ok(), "{sql}");
        }
        assert_eq!(name("house_age"), "house_age");
    }

    #[test]
    fn lex_sql_handles_duckdb_tokens_comments_and_dollar_strings() {
        let sql = concat!(
            "SELECT 'it''s', E'line\\n', \"my col\", $$a;b$$, $tag$c;$$d$tag$ ",
            "-- line comment\n",
            "/* outer /* inner */ still outer */ ",
            "42 3.14 1e-5 ",
            ":: -> ->> != <>"
        );
        let pairs = tok_pairs(sql);
        assert_eq!(
            pairs,
            vec![
                (SqlTokenKind::Keyword, "SELECT"),
                (SqlTokenKind::String, "'it''s'"),
                (SqlTokenKind::Punct, ","),
                (SqlTokenKind::String, "E'line\\n'"),
                (SqlTokenKind::Punct, ","),
                (SqlTokenKind::QuotedIdentifier, "\"my col\""),
                (SqlTokenKind::Punct, ","),
                (SqlTokenKind::DollarString, "$$a;b$$"),
                (SqlTokenKind::Punct, ","),
                (SqlTokenKind::DollarString, "$tag$c;$$d$tag$"),
                (SqlTokenKind::LineComment, "-- line comment"),
                (
                    SqlTokenKind::BlockComment,
                    "/* outer /* inner */ still outer */"
                ),
                (SqlTokenKind::Number, "42"),
                (SqlTokenKind::Number, "3.14"),
                (SqlTokenKind::Number, "1e-5"),
                (SqlTokenKind::Operator, "::"),
                (SqlTokenKind::Operator, "->"),
                (SqlTokenKind::Operator, "->>"),
                (SqlTokenKind::Operator, "!="),
                (SqlTokenKind::Operator, "<>"),
            ]
        );
    }

    #[test]
    fn lex_sql_keeps_accented_identifiers_whole() {
        let sql = "CREATE OR REPLACE TABLE café AS SELECT größe, été FROM `café`";
        let pairs = tok_pairs(sql);
        assert_eq!(
            pairs,
            vec![
                (SqlTokenKind::Keyword, "CREATE"),
                (SqlTokenKind::Keyword, "OR"),
                (SqlTokenKind::Keyword, "REPLACE"),
                (SqlTokenKind::Keyword, "TABLE"),
                (SqlTokenKind::Identifier, "café"),
                (SqlTokenKind::Keyword, "AS"),
                (SqlTokenKind::Keyword, "SELECT"),
                (SqlTokenKind::Identifier, "größe"),
                (SqlTokenKind::Punct, ","),
                (SqlTokenKind::Identifier, "été"),
                (SqlTokenKind::Keyword, "FROM"),
                (SqlTokenKind::QuotedIdentifier, "`café`"),
            ]
        );
    }

    #[test]
    fn analyse_cursor_maps_chained_ctes_and_rewrites_preview_sql() {
        let conn = test_conn();
        let sql = "WITH a AS (SELECT id, amt FROM orders), b AS (SELECT id, amt * 2 AS dbl FROM a) SELECT * FROM b";
        let pos_a = sql.find("id, amt FROM").expect("cursor inside a");
        let pos_b = sql.find("amt * 2").expect("cursor inside b");
        let pos_final = sql.find("* FROM b").expect("cursor inside final SELECT");

        let a = analyse_cursor(&conn, sql, pos_a);
        assert_eq!(a.active_cte.as_deref(), Some("a"));
        assert_eq!(a.ctes.len(), 2);
        assert_eq!(a.ctes[0].name, "a");
        assert_eq!(
            &sql[a.ctes[0].body_span.clone()],
            "SELECT id, amt FROM orders"
        );
        assert_eq!(
            a.preview_sql,
            "WITH a AS (SELECT id, amt FROM orders) SELECT * FROM a"
        );
        assert_eq!(a.query_read_tables, BTreeSet::from(["orders".to_string()]));

        let b = analyse_cursor(&conn, sql, pos_b);
        assert_eq!(b.active_cte.as_deref(), Some("b"));
        assert_eq!(b.ctes[1].name, "b");
        assert_eq!(
            &sql[b.ctes[1].body_span.clone()],
            "SELECT id, amt * 2 AS dbl FROM a"
        );
        assert_eq!(
            b.preview_sql,
            "WITH a AS (SELECT id, amt FROM orders), b AS (SELECT id, amt * 2 AS dbl FROM a) SELECT * FROM b"
        );

        let fin = analyse_cursor(&conn, sql, pos_final);
        assert_eq!(fin.active_cte, None);
        assert_eq!(fin.preview_sql, sql);
    }

    #[test]
    fn analyse_cursor_handles_duckdb_2_idioms_and_create_table_wrapper() {
        let conn = test_conn();
        let sql = "CREATE OR REPLACE TABLE out AS FROM orders SELECT * EXCLUDE (raw), COLUMNS('amt_.*') GROUP BY ALL";
        let pos_expr = sql.find("COLUMNS('amt_.*')").expect("cursor in COLUMNS");
        let analysis = analyse_cursor(&conn, sql, pos_expr);

        assert_eq!(analysis.target_table.as_deref(), Some("out"));
        assert_eq!(
            analysis.preview_sql,
            "FROM orders SELECT * EXCLUDE (raw), COLUMNS('amt_.*') GROUP BY ALL"
        );
        assert_eq!(
            analysis.query_read_tables,
            BTreeSet::from(["orders".to_string()])
        );
        let select_span = analysis
            .active_select_span
            .clone()
            .expect("active_select_span present");
        assert_eq!(
            &sql[select_span],
            "FROM orders SELECT * EXCLUDE (raw), COLUMNS('amt_.*') GROUP BY ALL"
        );
        let expr_span = analysis
            .active_expr_span
            .clone()
            .expect("active_expr_span present");
        assert_eq!(&sql[expr_span], "COLUMNS('amt_.*')");
        assert!(analysis.script_in_place_tables.is_empty());

        // Self-referential replacement flags `orders`.
        let self_ref = "CREATE OR REPLACE TABLE orders AS SELECT id FROM orders";
        let self_analysis = analyse_cursor(&conn, self_ref, self_ref.find("id").expect("id"));
        assert_eq!(
            self_analysis.script_in_place_tables,
            BTreeSet::from(["orders".to_string()])
        );

        // Read in statement 1, replace in statement 2 flags `orders` even when cursor is in statement 1.
        let read_then_replace = "CREATE TABLE tmp AS SELECT * FROM orders; CREATE OR REPLACE TABLE orders AS SELECT * FROM tmp;";
        let rtr_analysis = analyse_cursor(
            &conn,
            read_then_replace,
            read_then_replace.find("orders").expect("orders in stmt 1"),
        );
        assert_eq!(
            rtr_analysis.script_in_place_tables,
            BTreeSet::from(["orders".to_string()])
        );

        // Freshly created earlier table later replaced is NOT flagged.
        let fresh_then_replace = "CREATE TABLE scratch AS SELECT 1 AS x; CREATE OR REPLACE TABLE scratch AS SELECT x + 1 AS x FROM scratch;";
        let fresh_analysis = analyse_cursor(
            &conn,
            fresh_then_replace,
            fresh_then_replace.find("x + 1").expect("x + 1"),
        );
        assert!(fresh_analysis.script_in_place_tables.is_empty());

        // CREATE TABLE IF NOT EXISTS does not count as overwriting an existing table or freshly creating it.
        let if_not_exists = "CREATE TABLE IF NOT EXISTS orders AS SELECT * FROM orders;";
        let ine_analysis = analyse_cursor(
            &conn,
            if_not_exists,
            if_not_exists.find("orders").expect("orders"),
        );
        assert!(ine_analysis.script_in_place_tables.is_empty());

        let ine_then_replace = "CREATE TABLE IF NOT EXISTS scratch AS SELECT 1 AS x; CREATE OR REPLACE TABLE scratch AS SELECT x FROM scratch;";
        let ine_r_analysis = analyse_cursor(
            &conn,
            ine_then_replace,
            ine_then_replace.find("scratch").expect("scratch"),
        );
        assert_eq!(
            ine_r_analysis.script_in_place_tables,
            BTreeSet::from(["scratch".to_string()])
        );

        // CREATE TEMP TABLE must not mask a subsequent main-table read and replace.
        let temp_then_replace = "CREATE TEMP TABLE orders AS SELECT 1 AS id; CREATE OR REPLACE TABLE orders AS SELECT * FROM main.orders;";
        let temp_r_analysis = analyse_cursor(
            &conn,
            temp_then_replace,
            temp_then_replace.find("main.orders").expect("main.orders"),
        );
        assert_eq!(
            temp_r_analysis.script_in_place_tables,
            BTreeSet::from(["orders".to_string()])
        );
    }

    #[test]
    fn analyse_cursor_isolates_active_statement_in_multi_statement_script_and_agrees_with_duckdb() {
        let conn = test_conn();
        let script = "CREATE TABLE staging AS SELECT id, $$a;b$$ AS note FROM orders; \
                      /* nested /* ; */ comment */ CREATE OR REPLACE TABLE clean AS SELECT id FROM staging; \
                      SELECT id FROM clean WHERE id > 0;";
        let spans = split_statements(script);
        assert_eq!(
            spans.len(),
            probe_statement_count(script, "script").expect("duckdb extracts statements")
        );
        assert_eq!(spans.len(), 3);

        // Additional fixtures with dollar strings and nested comments.
        for fixture in [
            "SELECT $q$one;two;three$q$; /* /* ; */ */ SELECT 2;",
            "SELECT 1; -- trailing comment with ;\n",
            "WITH x AS (SELECT 1) SELECT * FROM x; SELECT 2;",
        ] {
            assert_eq!(
                split_statements(fixture).len(),
                probe_statement_count(fixture, "fixture").expect("duckdb extracts fixture"),
                "mismatch for fixture: {fixture}"
            );
        }

        let pos_last = script.find("id > 0").expect("cursor in statement 3");
        let analysis = analyse_cursor(&conn, script, pos_last);
        assert_eq!(analysis.active_statement_index, 2);
        assert_eq!(analysis.prefix_statements.len(), 2);
        assert_eq!(
            analysis.prefix_statements[0].target_table.as_deref(),
            Some("staging")
        );
        assert_eq!(
            analysis.prefix_statements[0].read_tables,
            BTreeSet::from(["orders".to_string()])
        );
        assert_eq!(
            analysis.prefix_statements[1].target_table.as_deref(),
            Some("clean")
        );
        assert_eq!(
            analysis.prefix_statements[1].read_tables,
            BTreeSet::from(["staging".to_string()])
        );
        assert_eq!(analysis.preview_sql, "SELECT id FROM clean WHERE id > 0");
        assert_eq!(
            analysis.query_read_tables,
            BTreeSet::from(["clean".to_string()])
        );
    }

    #[test]
    fn analyse_cursor_recovers_completion_scope_on_incomplete_sql() {
        let conn = test_conn();

        let qual = "SELECT o. FROM orders o";
        let q_analysis = analyse_cursor(&conn, qual, qual.find('.').expect("dot") + 1);
        assert_eq!(
            q_analysis.completion_scope,
            CompletionScope::QualifiedColumn {
                qualifier: "o".to_string()
            }
        );
        assert_eq!(
            q_analysis.aliases.get("o").map(String::as_str),
            Some("orders")
        );
        assert_eq!(&qual[q_analysis.prefix_span], "");

        let tbl = "SELECT * FROM ord";
        let t_analysis = analyse_cursor(&conn, tbl, tbl.len());
        assert_eq!(t_analysis.completion_scope, CompletionScope::TableRef);
        assert_eq!(&tbl[t_analysis.prefix_span], "ord");

        let expr = "WITH c AS (SELECT 1 AS x) SELECT  FROM c";
        let e_pos = expr.find("  FROM").expect("double space") + 1;
        let e_analysis = analyse_cursor(&conn, expr, e_pos);
        assert_eq!(
            e_analysis.completion_scope,
            CompletionScope::Expression {
                tables_in_scope: vec!["c".to_string()],
                ctes_in_scope: vec!["c".to_string()],
            }
        );
        assert_eq!(&expr[e_analysis.prefix_span], "");
    }

    #[test]
    fn complete_sql_scopes_columns_tables_ctes_and_functions() {
        let schema = WarmSchema {
            tables: vec![
                (
                    "orders".to_string(),
                    vec![
                        ("order_id".to_string(), "BIGINT".to_string()),
                        ("amount".to_string(), "DOUBLE".to_string()),
                    ],
                ),
                (
                    "customers".to_string(),
                    vec![("customer_id".to_string(), "BIGINT".to_string())],
                ),
            ],
            functions: vec!["abs".to_string(), "amount_bucket".to_string()],
        };
        let ctes = vec![CteSpan {
            name: "ord_recent".to_string(),
            span: 0..10,
            body_span: 0..10,
        }];
        let aliases = BTreeMap::from([("o".to_string(), "orders".to_string())]);

        // TableRef via context ranks matching warm tables and CTEs with no columns.
        let table_items =
            complete_sql_in_context(&CompletionScope::TableRef, "ord", &schema, &ctes, &aliases);
        assert!(table_items
            .iter()
            .any(|i| i.kind == CompletionKind::Cte && i.label == "ord_recent"));
        assert!(table_items
            .iter()
            .any(|i| i.kind == CompletionKind::Table && i.label == "orders"));
        assert!(table_items
            .iter()
            .all(|i| matches!(i.kind, CompletionKind::Table | CompletionKind::Cte)));

        // Direct `complete_sql` without context still returns matching warm tables.
        let bare_table_items = complete_sql(&CompletionScope::TableRef, "ord", &schema);
        assert!(bare_table_items
            .iter()
            .any(|i| i.kind == CompletionKind::Table && i.label == "orders"));

        // QualifiedColumn resolves alias `o` -> `orders` and returns only its columns with DuckDB types.
        let qual_items = complete_sql_in_context(
            &CompletionScope::QualifiedColumn {
                qualifier: "o".to_string(),
            },
            "",
            &schema,
            &ctes,
            &aliases,
        );
        assert_eq!(qual_items.len(), 2);
        assert!(qual_items.iter().all(|i| i.kind == CompletionKind::Column));
        assert!(qual_items
            .iter()
            .any(|i| i.label == "order_id" && i.detail.as_deref() == Some("BIGINT")));
        assert!(qual_items
            .iter()
            .any(|i| i.label == "amount" && i.detail.as_deref() == Some("DOUBLE")));

        // Expression ranks in-scope columns above functions and keywords.
        let expr_items = complete_sql(
            &CompletionScope::Expression {
                tables_in_scope: vec!["orders".to_string()],
                ctes_in_scope: vec!["ord_recent".to_string()],
            },
            "a",
            &schema,
        );
        assert_eq!(expr_items[0].kind, CompletionKind::Column);
        assert_eq!(expr_items[0].label, "amount");
        let first_fn = expr_items
            .iter()
            .position(|i| i.kind == CompletionKind::Function)
            .expect("function present");
        let first_kw = expr_items
            .iter()
            .position(|i| i.kind == CompletionKind::Keyword)
            .expect("keyword present");
        assert!(0 < first_fn);
        assert!(first_fn < first_kw);

        // `complete_sql_for_cursor` ties `analyse_cursor` directly into alias-aware completions.
        let conn = test_conn();
        let sql = "SELECT o.am FROM orders o";
        let analysis = analyse_cursor(&conn, sql, sql.find("am").expect("am") + 2);
        let cursor_items =
            complete_sql_for_cursor(&analysis, &sql[analysis.prefix_span.clone()], &schema);
        assert_eq!(cursor_items.len(), 1);
        assert_eq!(cursor_items[0].label, "amount");
        assert_eq!(cursor_items[0].detail.as_deref(), Some("DOUBLE"));
    }

    #[test]
    fn analyse_cursor_distinguishes_expression_commas_from_from_clause_commas() {
        let conn = test_conn();

        // Comma inside a parenthesised FROM subquery's SELECT list is an expression, not TableRef.
        let subq = "SELECT * FROM (SELECT a, b FROM orders)";
        let subq_pos = subq.find("a, ").expect("subquery comma") + 2;
        let subq_analysis = analyse_cursor(&conn, subq, subq_pos);
        assert!(
            matches!(
                subq_analysis.completion_scope,
                CompletionScope::Expression { .. }
            ),
            "expected Expression inside subquery SELECT list, got {:?}",
            subq_analysis.completion_scope
        );

        // Comma inside JOIN ... ON coalesce(o.a, o.b) is an expression, not TableRef.
        let join_on = "SELECT * FROM orders o JOIN customers c ON coalesce(o.a, o.b)";
        let join_pos = join_on.find("o.a, ").expect("coalesce comma") + 4;
        let join_analysis = analyse_cursor(&conn, join_on, join_pos);
        assert!(
            matches!(
                join_analysis.completion_scope,
                CompletionScope::Expression { .. }
            ),
            "expected Expression inside JOIN ON function call, got {:?}",
            join_analysis.completion_scope
        );

        // Comma inside a table function call argument list is an expression, not TableRef.
        let tbl_fn = "SELECT * FROM orders, read_csv(a, b)";
        let tbl_fn_pos = tbl_fn.find("a, ").expect("read_csv comma") + 2;
        let tbl_fn_analysis = analyse_cursor(&conn, tbl_fn, tbl_fn_pos);
        assert!(
            matches!(
                tbl_fn_analysis.completion_scope,
                CompletionScope::Expression { .. }
            ),
            "expected Expression inside table function args, got {:?}",
            tbl_fn_analysis.completion_scope
        );

        // Top-level comma in a FROM clause remains TableRef.
        let from_comma = "SELECT * FROM orders, ";
        let from_analysis = analyse_cursor(&conn, from_comma, from_comma.len());
        assert_eq!(from_analysis.completion_scope, CompletionScope::TableRef);
    }

    #[test]
    fn analyse_cursor_does_not_leak_outer_query_tables_into_cte_header_or_union_body() {
        let conn = test_conn();

        // Cursor on the CTE header (`a AS (`) must not inherit outer query FROM `a`.
        let header_sql = "WITH a AS (SELECT id FROM orders) SELECT * FROM a";
        let header_pos = header_sql.find("AS (").expect("CTE header");
        let header_analysis = analyse_cursor(&conn, header_sql, header_pos);
        assert_eq!(header_analysis.active_cte.as_deref(), Some("a"));
        assert_eq!(
            header_analysis.completion_scope,
            CompletionScope::Expression {
                tables_in_scope: vec!["orders".to_string()],
                ctes_in_scope: Vec::new(),
            }
        );

        // Cursor on `UNION ALL` inside a SET_OPERATION_NODE CTE body must not inherit outer `a`.
        let union_sql =
            "WITH a AS (SELECT id FROM orders UNION ALL SELECT id FROM items) SELECT * FROM a";
        let union_pos = union_sql.find("UNION ALL").expect("UNION ALL in CTE") + 3;
        let union_analysis = analyse_cursor(&conn, union_sql, union_pos);
        assert_eq!(union_analysis.active_cte.as_deref(), Some("a"));
        assert_eq!(
            union_analysis.completion_scope,
            CompletionScope::Expression {
                tables_in_scope: vec!["orders".to_string(), "items".to_string()],
                ctes_in_scope: Vec::new(),
            }
        );
    }
}
