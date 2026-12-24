//! The SQL of the clauses a pick, a search and a list choice publish:
//! [`Predicate::PointSet`](crate::ir::Predicate::PointSet),
//! [`Predicate::Match`](crate::ir::Predicate::Match) and
//! [`Predicate::ListContains`](crate::ir::Predicate::ListContains).

use crate::ir::ScalarValue;

/// How a search compares its text with a column, by the name a file gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MatchMethod {
    #[default]
    Contains,
    Prefix,
    Suffix,
    Regexp,
}

impl MatchMethod {
    /// The method a file's `type` names, or `None` for a name that is no method.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name {
            "contains" => Self::Contains,
            "prefix" => Self::Prefix,
            "suffix" => Self::Suffix,
            "regexp" => Self::Regexp,
            _ => return None,
        })
    }

    fn function(self) -> &'static str {
        match self {
            Self::Contains => "contains",
            Self::Prefix => "prefix",
            Self::Suffix => "suffix",
            Self::Regexp => "regexp_matches",
        }
    }
}

/// Whether a list column must hold one of the chosen values or all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ListMatch {
    #[default]
    Any,
    All,
}

fn joined(parts: Vec<String>, with: &str) -> String {
    match parts.as_slice() {
        [one] => one.clone(),
        _ => format!("({})", parts.join(with)),
    }
}

/// Rows whose `fields` equal one of `tuples`, a null equalling a null. No tuples
/// is `FALSE`: something was asked for, and nothing answers to it.
pub(crate) fn point_set_sql(fields: &[String], tuples: &[Vec<Option<ScalarValue>>]) -> String {
    let (whole, with_null): (Vec<_>, Vec<_>) = tuples
        .iter()
        .partition(|tuple| tuple.iter().all(Option::is_some));
    let mut parts = Vec::new();
    if !whole.is_empty() {
        let list: Vec<String> = whole
            .iter()
            .map(|tuple| {
                let values: Vec<String> = tuple
                    .iter()
                    .flatten()
                    .map(ScalarValue::to_sql_literal)
                    .collect();
                match values.as_slice() {
                    [one] => one.clone(),
                    _ => format!("({})", values.join(", ")),
                }
            })
            .collect();
        let test = match fields {
            [one] => one.clone(),
            _ => format!("({})", fields.join(", ")),
        };
        parts.push(format!("{test} IN ({})", list.join(", ")));
    }
    for tuple in with_null {
        let tests = fields
            .iter()
            .zip(tuple)
            .map(|(field, value)| match value {
                Some(value) => format!("{field} = {}", value.to_sql_literal()),
                None => format!("{field} IS NULL"),
            })
            .collect();
        parts.push(joined(tests, " AND "));
    }
    if parts.is_empty() {
        return "FALSE".to_string();
    }
    joined(parts, " OR ")
}

/// Rows whose `column` matches `text`, whatever the case of either. A pattern is
/// kept as written, since lowering its case would turn `\D` into `\d`.
pub(crate) fn match_sql(column: &str, method: MatchMethod, text: &str) -> String {
    let text = ScalarValue::Text(text.to_string()).to_sql_literal();
    let function = method.function();
    match method {
        MatchMethod::Regexp => format!("{function}({column}, {text}, 'i')"),
        _ => format!("{function}(lower({column}), lower({text}))"),
    }
}

/// Rows whose list `column` holds any, or all, of `values`.
pub(crate) fn list_sql(column: &str, how: ListMatch, values: &[ScalarValue]) -> String {
    let function = match how {
        ListMatch::Any => "list_has_any",
        ListMatch::All => "list_has_all",
    };
    let values: Vec<String> = values.iter().map(ScalarValue::to_sql_literal).collect();
    format!("{function}({column}, [{}])", values.join(", "))
}
