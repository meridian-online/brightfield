//! Framework-free models for spec-declared page inputs (`menu`, `slider`,
//! `search`, `table`).
//!
//! Each input kind lives in its own child module and holds pure state, option
//! parsing, DuckDB refresh logic, and clause/param action emission — no UI
//! framework types. The windowed shell draws them on the page from these models.

use brightfield_engine::TableSource;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Input, ParamNode, ParamRef, Spec, SpecValue, ValueOrParamRef};
use brightfield_sql::ir::{Predicate, ScalarValue};

pub mod menu;
pub mod search;
pub mod slider;
pub mod table;

/// What an input widget writes when the user interacts with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputTarget {
    /// Writes a plain value into a declared scalar parameter.
    Param(String),
    /// Publishes or clears a clause in a selection (declared or undeclared).
    Selection {
        /// The selection's name (`as: $query` → `"query"`).
        name: String,
        /// The input's unique contributor path (`…/input[menu]`, etc.).
        contributor: ComponentPath,
    },
}

/// The interaction an input model emits when the user changes its state.
#[derive(Debug, Clone, PartialEq)]
pub enum InputAction {
    /// Set a declared scalar parameter.
    SetParam { name: String, value: SpecValue },
    /// Publish a selection clause under `contributor`.
    Select {
        name: String,
        contributor: ComponentPath,
        predicate: Predicate,
    },
    /// Clear the clause `contributor` previously published to `name`.
    ClearSelect {
        name: String,
        contributor: ComponentPath,
    },
}

/// Decide whether `as_param` writes to a declared scalar parameter or to a
/// selection (declared `ParamNode::Selection` or undeclared, which Mosaic
/// treats as an implicit `intersect` selection).
#[must_use]
pub fn resolve_target(
    spec: &Spec,
    as_param: Option<&ParamRef>,
    contributor_path: String,
) -> Option<InputTarget> {
    let name = as_param?.0.clone();
    match spec.params.get(&name) {
        Some(ParamNode::Value(_)) => Some(InputTarget::Param(name)),
        Some(ParamNode::Selection(_)) | None => Some(InputTarget::Selection {
            name,
            contributor: ComponentPath(contributor_path),
        }),
    }
}

/// Extract a literal string option from `input.options`.
#[must_use]
pub(crate) fn string_option(input: &Input, key: &str) -> Option<String> {
    match input.options.get(key) {
        Some(ValueOrParamRef::Value(SpecValue::String(s))) => Some(s.clone()),
        _ => None,
    }
}

/// Extract a literal finite numeric option from `input.options`.
#[must_use]
pub(crate) fn number_option(input: &Input, key: &str) -> Option<f64> {
    match input.options.get(key) {
        Some(ValueOrParamRef::Value(SpecValue::Integer(i))) => Some(*i as f64),
        Some(ValueOrParamRef::Value(SpecValue::Float(f))) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// Resolve the `from:` data source of an input node, handling plain table
/// names, `$param` references, and schema-qualified `[schema, table]` arrays.
#[must_use]
pub fn resolve_from_source(input: &Input) -> Option<TableSource> {
    if let Some(ref src) = input.from_source {
        return Some(TableSource::plain(src.clone()));
    }
    match input.options.get("from") {
        Some(ValueOrParamRef::Param(p)) => Some(TableSource::plain(format!("${}", p.0))),
        Some(ValueOrParamRef::Value(SpecValue::String(s))) => Some(TableSource::plain(s.clone())),
        Some(ValueOrParamRef::Value(SpecValue::Array(parts))) => {
            let names: Vec<String> = parts
                .iter()
                .filter_map(|v| match v {
                    SpecValue::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            TableSource::qualified(names)
        }
        _ => None,
    }
}

/// Double-quote a SQL column identifier, doubling embedded quotes.
#[must_use]
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Convert a scalar [`SpecValue`] to a SQL [`ScalarValue`]. Returns `None` for
/// `Null` and non-scalar variants.
#[must_use]
pub fn spec_value_to_scalar(value: &SpecValue) -> Option<ScalarValue> {
    match value {
        SpecValue::String(s) => Some(ScalarValue::Text(s.clone())),
        SpecValue::Integer(i) => Some(ScalarValue::Int(*i)),
        SpecValue::Float(f) => Some(ScalarValue::Float(*f)),
        SpecValue::Bool(b) => Some(ScalarValue::Bool(*b)),
        _ => None,
    }
}

/// Human-readable display text for an option value when no explicit `label` is
/// supplied.
#[must_use]
pub fn option_display_label(value: &SpecValue) -> String {
    match value {
        SpecValue::String(s) => s.clone(),
        SpecValue::Integer(i) => i.to_string(),
        SpecValue::Float(f) => f.to_string(),
        SpecValue::Bool(b) => b.to_string(),
        SpecValue::Null => "null".to_string(),
        SpecValue::Array(items) => {
            let inner: Vec<String> = items.iter().map(option_display_label).collect();
            format!("[{}]", inner.join(", "))
        }
        other => format!("{other:?}"),
    }
}
