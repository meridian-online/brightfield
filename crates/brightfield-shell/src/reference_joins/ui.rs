//! Shared UI presentation items and actions for reference-data join suggestions
//! rendered in the Model inspector, Column inspector, and Column Explorer cards.

use super::accept::ReferenceJoinRequest;
use super::match_engine::ReferenceSuggestion;

/// One suggested reference join enriched with Protocol-specific state
/// (`already_joined`, `unavailable`, and `source_columns`) for inspector display.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceSuggestionItem {
    pub suggestion: ReferenceSuggestion,
    /// True when the Protocol already records a reference join for this exact
    /// `(source_table, source_column, dataset_id, target_key_column)`.
    pub already_joined: bool,
    /// When `Some`, the Protocol cannot currently accept a join (for example
    /// untrusted, read-only, beyond edition, or busy running); the Join button
    /// is shown dimmed with this reason on hover.
    pub unavailable: Option<String>,
    /// Existing column names on `source_table`, used to avoid column collisions
    /// in generated join SQL.
    pub source_columns: Vec<String>,
}

impl ReferenceSuggestionItem {
    /// Build a [`ReferenceJoinRequest`] when the explorer clicks **Join**.
    #[must_use]
    pub fn into_request(&self) -> ReferenceJoinRequest {
        ReferenceJoinRequest {
            suggestion: self.suggestion.clone(),
            source_columns: self.source_columns.clone(),
        }
    }

    /// Concise single-line matched-column summary, including postcode/code
    /// tidying when applied.
    #[must_use]
    pub fn matched_column_line(&self) -> String {
        let s = &self.suggestion;
        match s.tidying_note.as_deref() {
            Some(note) => format!(
                "{} \u{2192} {} \u{b7} {note}",
                s.source_column, s.target_key_column
            ),
            None => format!("{} \u{2192} {}", s.source_column, s.target_key_column),
        }
    }

    /// Concise licence and download-size line (`OGL-UK-3.0 · 52.9 MB`).
    #[must_use]
    pub fn licence_and_size_line(&self) -> String {
        format!(
            "{} \u{b7} {}",
            self.suggestion.licence_label(),
            self.suggestion.size_label()
        )
    }
}

/// Suggestions and status for one table in the Model inspector.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableReferenceSuggestions {
    /// True while background local matching is running for this table.
    pub checking: bool,
    /// Ranked suggested reference joins across all columns of the table.
    pub items: Vec<ReferenceSuggestionItem>,
    /// Label of the last reference join accepted into this Protocol if Undo is
    /// currently available.
    pub undo_label: Option<String>,
}

/// User interaction emitted by a reference-join block in an inspector.
#[derive(Debug, Clone, PartialEq)]
pub enum ReferenceJoinAction {
    /// Accept the suggested join.
    Accept(Box<ReferenceJoinRequest>),
    /// Undo the most recently accepted reference join in this Protocol.
    Undo,
}
