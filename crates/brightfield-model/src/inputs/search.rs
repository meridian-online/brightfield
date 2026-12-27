//! Framework-free model for `input: search` widgets on the page.
//!
//! Supports Mosaic's `search` options (`as`, `from`, `column`, `field`,
//! `filterBy`, `label`, `type: contains | prefix | suffix | regexp`). Typing
//! coalesces to the newest text (`search_coalesces_typed_text_and_clears_on_empty`),
//! publishing a case-insensitive `Predicate::Match` clause when non-empty and
//! clearing the clause when empty.

use brightfield_engine::{Session, TableSource};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Input, Spec, SpecValue};
use brightfield_spec::vocab::InputKind;
use brightfield_sql::clause::MatchMethod;
use brightfield_sql::ir::Predicate;

use super::{
    option_display_label, quote_ident, resolve_from_source, resolve_target, string_option,
    InputAction, InputTarget,
};

/// Maximum distinct autocomplete values queried for a search input.
pub const PAGE_SEARCH_SUGGESTIONS_CAP: usize = 500;

/// Framework-free state and query model for one `input: search` widget.
#[derive(Debug, Clone, PartialEq)]
pub struct PageSearchModel {
    /// Layout component path (e.g. `root/hconcat[0]/vconcat[0]/hconcat[2]`).
    pub path: String,
    /// Unique contributor path (`{path}/input[search]`).
    pub contributor: ComponentPath,
    /// Selection or scalar param this search box writes to.
    pub target: Option<InputTarget>,
    /// Display label beside the text box.
    pub label: Option<String>,
    /// Optional `from:` table for autocomplete suggestions.
    pub from: Option<TableSource>,
    /// Optional `column:` in `from:` for autocomplete suggestions.
    pub column: Option<String>,
    /// Database column matched by emitted `Predicate::Match` (`field:` or `column:`).
    pub field: Option<String>,
    /// Optional `filterBy:` selection filtering autocomplete suggestions.
    pub filter_by: Option<String>,
    /// Match method (`contains`, `prefix`, `suffix`, or `regexp`).
    pub method: MatchMethod,
    /// Current text shown in the search box.
    pub query: String,
    /// Newest typed text queued for coalesced dispatch, if different from
    /// `dispatched_query`.
    pending_query: Option<String>,
    /// Last text dispatched to the session.
    dispatched_query: String,
    /// Autocomplete values queried from DuckDB when `from` + `column` are set.
    pub suggestions: Vec<String>,
    /// Last DuckDB refresh error, if any.
    pub last_error: Option<String>,
}

impl PageSearchModel {
    /// Build a [`PageSearchModel`] from an [`Input`] AST node at `path`.
    #[must_use]
    pub fn from_input(spec: &Spec, path: &str, input: &Input) -> Option<Self> {
        if input.kind != InputKind::Search {
            return None;
        }
        let contributor_str = format!("{path}/input[search]");
        let target = resolve_target(spec, input.as_param.as_ref(), contributor_str.clone());
        let label = string_option(input, "label");
        let from = resolve_from_source(input);
        let column = string_option(input, "column");
        let field = string_option(input, "field").or_else(|| column.clone());
        let filter_by = input.filter_by.as_ref().map(|p| p.0.clone());
        let method = string_option(input, "type")
            .as_deref()
            .and_then(MatchMethod::from_wire)
            .unwrap_or_default();

        Some(Self {
            path: path.to_string(),
            contributor: ComponentPath(contributor_str),
            target,
            label,
            from,
            column,
            field,
            filter_by,
            method,
            query: String::new(),
            pending_query: None,
            dispatched_query: String::new(),
            suggestions: Vec::new(),
            last_error: None,
        })
    }

    /// Refresh autocomplete suggestions from DuckDB, honouring `filterBy`.
    pub fn refresh(&mut self, session: &Session) -> Result<(), String> {
        let (Some(from), Some(col)) = (self.from.as_ref(), self.column.as_deref()) else {
            self.last_error = None;
            return Ok(());
        };
        let dv = match session.distinct_values_filtered(
            from,
            col,
            self.filter_by.as_deref(),
            &self.contributor.0,
            PAGE_SEARCH_SUGGESTIONS_CAP,
            false,
        ) {
            Ok(dv) => dv,
            Err(e) => {
                let msg = e.to_string();
                self.suggestions.clear();
                self.last_error = Some(msg.clone());
                return Err(msg);
            }
        };
        self.suggestions = dv.values.iter().map(option_display_label).collect();
        self.last_error = None;
        Ok(())
    }

    /// Re-sync displayed text from the live session (both restoring held
    /// clauses/params after a session swap and clearing after Escape / global
    /// Clear Selection).
    pub fn sync_from_session(&mut self, session: &Session) {
        if self.pending_query.is_some() {
            return;
        }
        match &self.target {
            Some(InputTarget::Param(name)) => {
                let text = match session.current_params().get(name) {
                    Some(SpecValue::String(s)) => s.clone(),
                    Some(other) => option_display_label(other),
                    None => String::new(),
                };
                self.query = text.clone();
                self.dispatched_query = text;
            }
            Some(InputTarget::Selection { name, contributor }) => {
                let held_text = session
                    .current_selections()
                    .get(name)
                    .and_then(|entries| entries.iter().find(|(c, _)| c == contributor))
                    .and_then(|(_, pred)| match pred {
                        Predicate::Match { text, .. } => Some(text.clone()),
                        _ => None,
                    });
                match held_text {
                    Some(text) => {
                        self.query = text.clone();
                        self.dispatched_query = text;
                    }
                    None if !self.dispatched_query.is_empty() || !self.query.is_empty() => {
                        self.query.clear();
                        self.dispatched_query.clear();
                    }
                    None => {}
                }
            }
            None => {}
        }
    }

    /// Record new typed text for coalesced dispatch (newest text supersedes
    /// earlier queued text).
    pub fn note_text(&mut self, text: String) {
        self.query = text.clone();
        if text != self.dispatched_query {
            self.pending_query = Some(text);
        } else {
            self.pending_query = None;
        }
    }

    /// Whether a typed update is queued for dispatch.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        self.pending_query.is_some()
    }

    /// Consume the queued text (if any) and produce the corresponding
    /// [`InputAction`].
    pub fn take_pending_action(&mut self) -> Option<InputAction> {
        let next = self.pending_query.take()?;
        self.dispatched_query = next.clone();
        self.action_for_text(&next)
    }

    /// Build the [`InputAction`] for `text` directly.
    #[must_use]
    pub fn action_for_text(&self, text: &str) -> Option<InputAction> {
        match self.target.as_ref()? {
            InputTarget::Param(name) => Some(InputAction::SetParam {
                name: name.clone(),
                value: SpecValue::String(text.to_string()),
            }),
            InputTarget::Selection { name, contributor } => {
                if text.is_empty() {
                    return Some(InputAction::ClearSelect {
                        name: name.clone(),
                        contributor: contributor.clone(),
                    });
                }
                let field = self.field.as_deref()?;
                Some(InputAction::Select {
                    name: name.clone(),
                    contributor: contributor.clone(),
                    predicate: Predicate::Match {
                        column: quote_ident(field),
                        method: self.method,
                        text: text.to_string(),
                    },
                })
            }
        }
    }

    /// Filter autocomplete suggestions against the current `query`, returning
    /// up to `limit` matches using the configured [`MatchMethod`] (including
    /// case-insensitive regular expressions for `MatchMethod::Regexp`).
    #[must_use]
    pub fn matching_suggestions(&self, limit: usize) -> Vec<&str> {
        if self.suggestions.is_empty() || limit == 0 {
            return Vec::new();
        }
        if self.query.is_empty() {
            return self
                .suggestions
                .iter()
                .take(limit)
                .map(String::as_str)
                .collect();
        }
        if self.method == MatchMethod::Regexp {
            let pattern = format!("(?i){}", self.query);
            return match regex::Regex::new(&pattern) {
                Ok(re) => self
                    .suggestions
                    .iter()
                    .filter(|s| re.is_match(s))
                    .take(limit)
                    .map(String::as_str)
                    .collect(),
                // Incomplete regex while typing: return no crash and no bogus matches.
                Err(_) => Vec::new(),
            };
        }
        let needle = self.query.to_lowercase();
        self.suggestions
            .iter()
            .filter(|s| {
                let hay = s.to_lowercase();
                match self.method {
                    MatchMethod::Prefix => hay.starts_with(&needle),
                    MatchMethod::Suffix => hay.ends_with(&needle),
                    MatchMethod::Contains | MatchMethod::Regexp => hay.contains(&needle),
                }
            })
            .take(limit)
            .map(String::as_str)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::Engine;
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::layout::collect_input_nodes;
    use brightfield_spec::{parse_spec, Format};
    use brightfield_sql::ir::ScalarValue;

    fn load(yaml: &str) -> (Spec, Session) {
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("load")
            .session;
        (parsed.spec, session)
    }

    fn first_search(spec: &Spec) -> PageSearchModel {
        let (path, input) = collect_input_nodes(spec)
            .into_iter()
            .find(|(_, inp)| inp.kind == InputKind::Search)
            .expect("search node");
        PageSearchModel::from_input(spec, &path, input).expect("search model")
    }

    #[test]
    fn search_coalesces_typed_text_and_clears_on_empty() {
        let yaml = r#"
params:
  q: { select: intersect }
data:
  t:
    - { name: Alice, x: 1 }
    - { name: Bob, x: 2 }
vconcat:
  - input: search
    label: Name
    as: $q
    from: t
    column: name
    type: prefix
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: x
        y: x
"#;
        let (spec, session) = load(yaml);
        let mut search = first_search(&spec);
        search.refresh(&session).expect("refresh");
        assert_eq!(search.suggestions, vec!["Alice", "Bob"]);

        // Rapid keystrokes coalesce to the newest text.
        search.note_text("a".to_string());
        search.note_text("al".to_string());
        search.note_text("ali".to_string());
        assert_eq!(
            search.take_pending_action(),
            Some(InputAction::Select {
                name: "q".to_string(),
                contributor: search.contributor.clone(),
                predicate: Predicate::Match {
                    column: "\"name\"".to_string(),
                    method: MatchMethod::Prefix,
                    text: "ali".to_string(),
                },
            })
        );
        assert!(!search.has_pending());
        assert_eq!(search.matching_suggestions(10), vec!["Alice"]);

        // Clearing emits ClearSelect.
        search.note_text(String::new());
        assert_eq!(
            search.take_pending_action(),
            Some(InputAction::ClearSelect {
                name: "q".to_string(),
                contributor: search.contributor.clone(),
            })
        );
    }

    #[test]
    fn search_honours_filter_by_for_suggestions_and_all_match_types() {
        let yaml = r#"
params:
  cat: { select: intersect }
  q: { select: intersect }
data:
  t:
    - { sport: aquatics, name: Phelps, x: 1 }
    - { sport: archery, name: Ki, x: 2 }
vconcat:
  - input: search
    as: $q
    from: t
    column: name
    filterBy: $cat
    type: regexp
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: x
        y: x
"#;
        let (spec, mut session) = load(yaml);
        let mut search = first_search(&spec);
        assert_eq!(search.method, MatchMethod::Regexp);
        search.refresh(&session).expect("unfiltered");
        assert_eq!(search.suggestions, vec!["Ki", "Phelps"]);

        session.set_selection_state(
            "cat",
            ComponentPath("other".to_string()),
            Predicate::Point {
                column: "\"sport\"".to_string(),
                values: vec![ScalarValue::Text("aquatics".to_string())],
                meta: None,
            },
        );
        search.refresh(&session).expect("filtered");
        assert_eq!(search.suggestions, vec!["Phelps"]);
    }

    #[test]
    fn regexp_autocomplete_matches_case_insensitive_and_handles_incomplete_patterns() {
        let yaml = r#"
params:
  q: { select: intersect }
data:
  t:
    - { name: Alice }
    - { name: Bob }
    - { name: albert }
input: search
as: $q
from: t
column: name
type: regexp
"#;
        let (spec, session) = load(yaml);
        let mut search = first_search(&spec);
        search.refresh(&session).expect("refresh");
        search.note_text("^Al".to_string());
        assert_eq!(search.matching_suggestions(8), vec!["Alice", "albert"]);
        search.note_text("^(Al".to_string());
        assert!(search.matching_suggestions(8).is_empty());
    }
}
