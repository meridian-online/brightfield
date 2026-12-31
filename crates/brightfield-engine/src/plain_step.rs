//! **A filter's condition and a sort's order as the few parts plain words
//! can say**, read from DuckDB's own parse tree and written back as SQL.
//!
//! [`plain_condition`] reads one column compared with one value, and
//! [`plain_order`] one column and a direction. Two conditions, an expression, a
//! cast, `NULLS FIRST` or a comment answers `None`, so an edit of the words
//! does not drop a part of the SQL they did not say.

use crate::sql_ast::{lex_sql, quote_ident_if_needed, SqlTokenKind};
use crate::sql_gate::serialized_sql;

/// How a [`PlainCondition`] compares its column with its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    /// `=`
    Is,
    /// `<>`
    IsNot,
    /// `>=`
    AtLeast,
    /// `>`
    MoreThan,
    /// `<=`
    AtMost,
    /// `<`
    LessThan,
}

impl Comparison {
    /// Every comparison, in the order a menu lists them.
    pub const ALL: [Self; 6] = [
        Self::Is,
        Self::IsNot,
        Self::AtLeast,
        Self::MoreThan,
        Self::AtMost,
        Self::LessThan,
    ];

    fn sql(self) -> &'static str {
        match self {
            Self::Is => "=",
            Self::IsNot => "<>",
            Self::AtLeast => ">=",
            Self::MoreThan => ">",
            Self::AtMost => "<=",
            Self::LessThan => "<",
        }
    }

    fn of_node(kind: &str) -> Option<Self> {
        Some(match kind {
            "COMPARE_EQUAL" => Self::Is,
            "COMPARE_NOTEQUAL" => Self::IsNot,
            "COMPARE_GREATERTHANOREQUALTO" => Self::AtLeast,
            "COMPARE_GREATERTHAN" => Self::MoreThan,
            "COMPARE_LESSTHANOREQUALTO" => Self::AtMost,
            "COMPARE_LESSTHAN" => Self::LessThan,
            _ => return None,
        })
    }
}

/// One column compared with one value, such as `mag >= 6.0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainCondition {
    /// The column, unquoted.
    pub column: String,
    /// The comparison.
    pub comparison: Comparison,
    /// The value as written, without the quotes of a text value.
    pub value: String,
    /// Whether the value is text, which SQL quotes.
    pub text: bool,
}

impl PlainCondition {
    /// The condition as SQL.
    #[must_use]
    pub fn sql(&self) -> String {
        let value = if self.text {
            format!("'{}'", self.value.replace('\'', "''"))
        } else {
            self.value.clone()
        };
        format!(
            "{} {} {value}",
            quote_ident_if_needed(&self.column),
            self.comparison.sql()
        )
    }
}

/// One column and the way it is sorted, such as `time DESC`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainOrder {
    /// The column, unquoted.
    pub column: String,
    /// Whether the largest comes first.
    pub descending: bool,
}

impl PlainOrder {
    /// The order as SQL.
    #[must_use]
    pub fn sql(&self) -> String {
        let way = if self.descending { "DESC" } else { "ASC" };
        format!("{} {way}", quote_ident_if_needed(&self.column))
    }
}

/// `sql`'s one select node, or `None` where it is not one or holds a comment,
/// which a parse tree leaves out.
fn select_node(sql: &str) -> Option<serde_json::Value> {
    let comment = |kind| matches!(kind, SqlTokenKind::LineComment | SqlTokenKind::BlockComment);
    if lex_sql(sql).iter().any(|token| comment(token.kind)) {
        return None;
    }
    let conn = duckdb::Connection::open_in_memory().ok()?;
    let mut tree = serialized_sql(&conn, sql).ok()?;
    let statements = tree.get_mut("statements")?.as_array_mut()?;
    match statements.as_mut_slice() {
        [one] => Some(one["node"].take()),
        _ => None,
    }
}

/// The one column `node` is, unquoted and with no table before it.
fn bare_column(node: &serde_json::Value) -> Option<String> {
    let names = node["column_names"].as_array()?;
    match names.as_slice() {
        [name] if node["class"] == "COLUMN_REF" => name.as_str().map(str::to_owned),
        _ => None,
    }
}

/// `condition` as one column compared with one written number or text.
#[must_use]
pub fn plain_condition(condition: &str) -> Option<PlainCondition> {
    let condition = condition.trim();
    let node = select_node(&format!("SELECT 1 FROM t WHERE {condition}"))?;
    if node["modifiers"].as_array().is_some_and(|m| !m.is_empty()) {
        return None;
    }
    let compared = &node["where_clause"];
    if compared["class"] != "COMPARISON" {
        return None;
    }
    let comparison = Comparison::of_node(compared["type"].as_str()?)?;
    let column = bare_column(&compared["left"])?;
    if compared["right"]["class"] != "CONSTANT" {
        return None;
    }
    // The tree says the right side is one constant; its text is what follows
    // the comparison, so a number keeps the digits it was typed with.
    let written = [">=", "<=", "<>", "!=", "==", "=", ">", "<"]
        .iter()
        .find_map(|op| {
            let after = condition.strip_prefix(&spelled_column(condition, &column)?)?;
            after.trim_start().strip_prefix(op).map(str::trim)
        })?;
    let read = match written
        .strip_prefix('\'')
        .and_then(|w| w.strip_suffix('\''))
    {
        // A quote on its own ends the value, with more SQL or a second piece of
        // the text after it.
        Some(inner) if inner.replace("''", "").contains('\'') => return None,
        Some(inner) => PlainCondition {
            column,
            comparison,
            value: inner.replace("''", "'"),
            text: true,
        },
        None if written.parse::<f64>().is_ok_and(f64::is_finite) => PlainCondition {
            column,
            comparison,
            value: written.to_owned(),
            text: false,
        },
        None => return None,
    };
    Some(read)
}

/// How `condition` spells the `column` it opens with, bare or quoted.
fn spelled_column(condition: &str, column: &str) -> Option<String> {
    let quoted = format!("\"{}\"", column.replace('"', "\"\""));
    if condition.starts_with(&quoted) {
        return Some(quoted);
    }
    condition
        .get(..column.len())
        .filter(|head| head.eq_ignore_ascii_case(column))
        .map(str::to_owned)
}

/// `order` as one column and a direction.
#[must_use]
pub fn plain_order(order: &str) -> Option<PlainOrder> {
    let node = select_node(&format!("SELECT 1 FROM t ORDER BY {order}"))?;
    let [modifier] = node["modifiers"].as_array()?.as_slice() else {
        return None;
    };
    let [by] = modifier["orders"].as_array()?.as_slice() else {
        return None;
    };
    if modifier["type"] != "ORDER_MODIFIER" || by["null_order"] != "ORDER_DEFAULT" {
        return None;
    }
    let descending = match by["type"].as_str()? {
        "DESCENDING" => true,
        "ASCENDING" | "ORDER_DEFAULT" => false,
        _ => return None,
    };
    Some(PlainOrder {
        column: bare_column(&by["expression"])?,
        descending,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn condition(column: &str, comparison: Comparison, value: &str, text: bool) -> PlainCondition {
        PlainCondition {
            column: column.to_owned(),
            comparison,
            value: value.to_owned(),
            text,
        }
    }

    #[test]
    fn one_column_against_one_value_reads_and_writes_back() {
        for (sql, want) in [
            (
                "mag >= 6.0",
                condition("mag", Comparison::AtLeast, "6.0", false),
            ),
            (
                "depth < -3",
                condition("depth", Comparison::LessThan, "-3", false),
            ),
            (
                "n > 1e3",
                condition("n", Comparison::MoreThan, "1e3", false),
            ),
            (
                "place <> 'O''Higgins'",
                condition("place", Comparison::IsNot, "O'Higgins", true),
            ),
            (
                "\"Mag type\" = 'mb'",
                condition("Mag type", Comparison::Is, "mb", true),
            ),
            (
                "place = 'a -- b /* c'",
                condition("place", Comparison::Is, "a -- b /* c", true),
            ),
            (
                "\"select\" <= 4",
                condition("select", Comparison::AtMost, "4", false),
            ),
        ] {
            assert_eq!(plain_condition(sql), Some(want.clone()), "{sql}");
            assert_eq!(want.sql(), sql);
        }
    }

    #[test]
    fn a_condition_the_words_cannot_say_whole_is_left_to_the_sql() {
        for sql in [
            "mag >= 6.0 AND depth < 10",
            "mag >= depth",
            "abs(mag) >= 6",
            "mag >= 6 -- strong",
            "mag >= 6 /* strong */",
            "mag BETWEEN 5 AND 6",
            "place IS NULL",
            "q.mag >= 6",
            "mag >= 6 ORDER BY mag",
            "mag >= DATE '2024-01-01'",
            "6 <= mag",
            "place = 'a' HAVING 'x' = 'x'",
            "place = 'a' GROUP BY 'x'",
            "place = 'a'\n'b'",
            "mag >= ",
            "",
        ] {
            assert_eq!(plain_condition(sql), None, "{sql:?}");
        }
    }

    #[test]
    fn one_column_and_a_direction_reads_as_an_order() {
        let order = |column: &str, descending| {
            Some(PlainOrder {
                column: column.to_owned(),
                descending,
            })
        };
        assert_eq!(plain_order("\"time\" DESC"), order("time", true));
        assert_eq!(plain_order("mag asc"), order("mag", false));
        assert_eq!(plain_order("mag"), order("mag", false));
        for sql in [
            "mag DESC, time",
            "-mag",
            "mag DESC NULLS LAST",
            "mag -- up",
            "mag LIMIT 3",
        ] {
            assert_eq!(plain_order(sql), None, "{sql:?}");
        }
        let written = order("Mag type", true).map(|o| o.sql());
        assert_eq!(written.as_deref(), Some("\"Mag type\" DESC"));
    }
}
