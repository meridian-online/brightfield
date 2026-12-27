//! Framework-free model for `input: menu` widgets on the page.
//!
//! Supports Mosaic's `menu` options (`as`, `from`, `column`, `field`,
//! `filterBy`, `label`, `options` as literals or `{ value, label }` objects,
//! `value`, `listMatch: any | all`) plus Brightfield's `style:` (`menu`,
//! `radio`, `checkbox`). Data-driven menus prepend a leading "All" entry
//! (`data_derived_menu_has_all_entry_and_publishes_and_clears`), honour
//! `filterBy`, and re-query when `filterBy` changes
//! (`menu_honours_filter_by_and_re_queries_when_it_changes`).

use brightfield_engine::{Session, TableSource};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Input, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::vocab::InputKind;
use brightfield_sql::clause::ListMatch;
use brightfield_sql::ir::{Predicate, ScalarValue};

use crate::menu::MenuStyle;

use super::{
    option_display_label, quote_ident, resolve_from_source, resolve_target, spec_value_to_scalar,
    string_option, InputAction, InputTarget,
};

/// Maximum distinct values queried for a page menu's data-derived option list.
pub const PAGE_MENU_OPTIONS_CAP: usize = 1000;

/// One selectable entry in a page menu.
#[derive(Debug, Clone, PartialEq)]
pub struct PageMenuOption {
    /// Underlying typed value (`SpecValue::Null`, scalars, lists, etc.).
    pub value: SpecValue,
    /// Label displayed to the user.
    pub label: String,
    /// `true` for the synthetic **All** option prepended to data-derived menus.
    pub is_all: bool,
}

/// Framework-free state and query model for one `input: menu` widget.
#[derive(Debug, Clone, PartialEq)]
pub struct PageMenuModel {
    /// Layout component path (e.g. `root/vconcat[0]/hconcat[0]`).
    pub path: String,
    /// Unique contributor path (`{path}/input[menu]`).
    pub contributor: ComponentPath,
    /// Param or selection this menu writes to.
    pub target: Option<InputTarget>,
    /// Display label beside the control.
    pub label: Option<String>,
    /// Optional `from:` source table for data-derived options.
    pub from: Option<TableSource>,
    /// Optional `column:` in `from:` whose distinct values populate options.
    pub column: Option<String>,
    /// Database column used in emitted selection predicates (`field:` or `column:`).
    pub field: Option<String>,
    /// Optional `filterBy:` selection name.
    pub filter_by: Option<String>,
    /// Optional `listMatch:` (`any` | `all`) for list-typed columns.
    pub list_match: Option<ListMatch>,
    /// Presentation style (`menu`, `radio`, or `checkbox`).
    pub style: MenuStyle,
    /// Whether options are queried from DuckDB (`from` + `column`, no literal `options`).
    pub derived: bool,
    /// Explicit initial `value:` declared in the spec, if any.
    pub declared_value: Option<SpecValue>,
    /// Current resolved options list.
    pub options: Vec<PageMenuOption>,
    /// Index of the currently selected entry in `options`.
    pub selected: usize,
    /// `true` when DuckDB truncated the distinct-values query at
    /// `PAGE_MENU_OPTIONS_CAP`.
    pub truncated: bool,
    /// `true` when a literal (non-derived) menu's selection clause was cleared
    /// externally (e.g. Escape / global Clear Selection) so no option is active.
    pub cleared: bool,
    /// Last DuckDB refresh error, if any.
    pub last_error: Option<String>,
    /// Whether `refresh` has seeded the initial selection once.
    seeded: bool,
}

impl PageMenuModel {
    /// Build a [`PageMenuModel`] from an [`Input`] AST node at `path`.
    #[must_use]
    pub fn from_input(spec: &Spec, path: &str, input: &Input) -> Option<Self> {
        if input.kind != InputKind::Menu {
            return None;
        }
        let contributor_str = format!("{path}/input[menu]");
        let target = resolve_target(spec, input.as_param.as_ref(), contributor_str.clone());
        let label = string_option(input, "label");
        let from = resolve_from_source(input);
        let column = string_option(input, "column");
        let field = string_option(input, "field").or_else(|| column.clone());
        let filter_by = input.filter_by.as_ref().map(|p| p.0.clone());
        let list_match = match string_option(input, "listMatch").as_deref() {
            Some("any") => Some(ListMatch::Any),
            Some("all") => Some(ListMatch::All),
            _ => None,
        };
        let style = match string_option(input, "style").as_deref() {
            Some("radio") => MenuStyle::Radio,
            Some("checkbox") => MenuStyle::Checkbox,
            _ => MenuStyle::Menu,
        };
        let declared_value = match input.options.get("value") {
            Some(ValueOrParamRef::Value(v)) => Some(v.clone()),
            _ => None,
        };

        let literal_options = parse_literal_options(input);
        let derived = literal_options.is_none() && from.is_some() && column.is_some();

        let options = if let Some(opts) = literal_options {
            opts
        } else if derived {
            vec![all_option()]
        } else if style == MenuStyle::Checkbox {
            vec![
                PageMenuOption {
                    value: SpecValue::Bool(true),
                    label: "true".to_string(),
                    is_all: false,
                },
                PageMenuOption {
                    value: SpecValue::Bool(false),
                    label: "false".to_string(),
                    is_all: false,
                },
            ]
        } else {
            Vec::new()
        };

        let mut model = Self {
            path: path.to_string(),
            contributor: ComponentPath(contributor_str),
            target,
            label,
            from,
            column,
            field,
            filter_by,
            list_match,
            style,
            derived,
            declared_value,
            options,
            selected: 0,
            truncated: false,
            cleared: false,
            last_error: None,
            seeded: false,
        };

        // For literal options, select initial value immediately from declared_value
        // or declared param default.
        if !model.derived {
            let initial = model
                .declared_value
                .clone()
                .or_else(|| match &model.target {
                    Some(InputTarget::Param(name)) => match spec.params.get(name) {
                        Some(brightfield_spec::ast::ParamNode::Value(v)) => Some(v.clone()),
                        _ => None,
                    },
                    _ => None,
                });
            if let Some(val) = initial {
                model.select_matching_value(&val, false);
            }
        }

        Some(model)
    }

    /// Refresh data-derived options from DuckDB (honouring `filterBy` and
    /// `listMatch` unnesting) and reconcile the current selection.
    ///
    /// Returns `Ok(Some(InputAction::ClearSelect { .. }))` when `filterBy`
    /// narrows out a previously chosen value and the menu resets to index 0
    /// (`menu_honours_filter_by_and_re_queries_when_it_changes`), so callers
    /// can retract the stale clause from the session.
    pub fn refresh(&mut self, session: &Session) -> Result<Option<InputAction>, String> {
        let prev_selected = if self.seeded {
            self.options.get(self.selected).cloned()
        } else {
            None
        };

        if self.derived {
            let (Some(from), Some(col)) = (self.from.as_ref(), self.column.as_deref()) else {
                self.last_error = None;
                return Ok(None);
            };
            let dv = match session.distinct_values_filtered(
                from,
                col,
                self.filter_by.as_deref(),
                &self.contributor.0,
                PAGE_MENU_OPTIONS_CAP,
                self.list_match.is_some(),
            ) {
                Ok(dv) => dv,
                Err(e) => {
                    let msg = e.to_string();
                    self.last_error = Some(msg.clone());
                    return Err(msg);
                }
            };
            self.truncated = dv.truncated;
            self.last_error = None;

            let mut next = Vec::with_capacity(dv.values.len() + 1);
            next.push(all_option());
            for value in dv.values {
                let label = option_display_label(&value);
                next.push(PageMenuOption {
                    value,
                    label,
                    is_all: false,
                });
            }
            self.options = next;
        } else {
            self.truncated = false;
            self.last_error = None;
        }

        let mut cleared_action = None;
        if !self.seeded {
            self.seeded = true;
            let initial = self.declared_value.clone().or_else(|| match &self.target {
                Some(InputTarget::Param(name)) => session.current_params().get(name).cloned(),
                _ => None,
            });
            if let Some(val) = initial {
                let is_empty_all =
                    self.derived && matches!(&val, SpecValue::String(s) if s.is_empty());
                if is_empty_all {
                    self.selected = 0;
                } else {
                    self.select_matching_value(&val, true);
                }
            } else {
                self.selected = 0;
            }
        } else if let Some(prev) = prev_selected {
            if prev.is_all {
                self.selected = 0;
            } else if let Some(idx) = self
                .options
                .iter()
                .position(|o| !o.is_all && values_match(&o.value, &prev.value))
            {
                self.selected = idx;
                self.cleared = false;
            } else {
                // When the distinct-values query was truncated at the cap,
                // verify whether `prev.value` still exists under the effective
                // filter before retracting a valid selection sorted past the cap.
                let still_exists = self.truncated
                    && self.derived
                    && match (self.from.as_ref(), self.column.as_deref()) {
                        (Some(from), Some(col)) => session
                            .value_exists_filtered(
                                from,
                                col,
                                self.filter_by.as_deref(),
                                &self.contributor.0,
                                &prev.value,
                                self.list_match.is_some(),
                            )
                            .unwrap_or(false),
                        _ => false,
                    };
                if still_exists {
                    self.options.push(prev);
                    self.selected = self.options.len() - 1;
                    self.cleared = false;
                } else {
                    // Fall back to index 0 when `filterBy` narrows out the prior
                    // choice, and return ClearSelect if the session still holds
                    // this contributor's clause (`stale_menu_under_single_selection_does_not_clear_another_contributors_clause`).
                    self.selected = 0;
                    if !self.derived {
                        self.cleared = true;
                    }
                    if let Some(InputTarget::Selection { name, contributor }) = &self.target {
                        let owns_clause = session
                            .current_selections()
                            .get(name)
                            .is_some_and(|entries| entries.iter().any(|(c, _)| c == contributor));
                        if owns_clause {
                            cleared_action = Some(InputAction::ClearSelect {
                                name: name.clone(),
                                contributor: contributor.clone(),
                            });
                        }
                    }
                }
            }
        }

        Ok(cleared_action)
    }

    /// Re-sync the displayed selection from the live session (reconstructing
    /// active clauses after a session swap or clearing after Escape / global
    /// Clear Selection).
    pub fn sync_from_session(&mut self, session: &Session) {
        match &self.target {
            Some(InputTarget::Param(name)) => {
                if let Some(val) = session.current_params().get(name) {
                    self.select_matching_value(val, false);
                    self.cleared = false;
                }
            }
            Some(InputTarget::Selection { name, contributor }) => {
                let held = session
                    .current_selections()
                    .get(name)
                    .and_then(|entries| entries.iter().find(|(c, _)| c == contributor))
                    .map(|(_, pred)| pred);
                match held {
                    Some(pred) => {
                        self.cleared = false;
                        if let Some(idx) = self.options.iter().position(|opt| {
                            matches!(
                                self.action_for_option(opt),
                                Some(InputAction::Select { ref predicate, .. }) if predicate == pred
                            )
                        }) {
                            self.selected = idx;
                        } else if let Some(val) = spec_value_from_menu_predicate(pred) {
                            self.select_matching_value(&val, self.derived);
                        }
                    }
                    None => {
                        if self.derived {
                            self.selected = 0;
                            self.cleared = false;
                        } else if let Some(idx) = self.options.iter().position(|opt| {
                            matches!(
                                self.action_for_option(opt),
                                Some(InputAction::ClearSelect { .. })
                            )
                        }) {
                            self.selected = idx;
                            self.cleared = false;
                        } else {
                            self.cleared = true;
                        }
                    }
                }
            }
            None => {}
        }
    }

    /// The action this menu should publish immediately on load, if any.
    ///
    /// A selection-bound menu with an explicit `value:` in the spec (such as
    /// `sorted-bars.yaml`'s `value: aquatics`) publishes its initial clause so
    /// subscribed views open already filtered.
    #[must_use]
    pub fn initial_action(&self) -> Option<InputAction> {
        let Some(InputTarget::Selection { .. }) = &self.target else {
            return None;
        };
        let declared = self.declared_value.as_ref()?;
        if self.derived && matches!(declared, SpecValue::String(s) if s.is_empty()) {
            return None;
        }
        let opt = PageMenuOption {
            value: declared.clone(),
            label: option_display_label(declared),
            is_all: false,
        };
        self.action_for_option(&opt)
    }

    /// Currently selected option, if any. Returns `None` when a literal menu
    /// was explicitly cleared by an external Clear Selection.
    #[must_use]
    pub fn current_option(&self) -> Option<&PageMenuOption> {
        if self.cleared {
            return None;
        }
        self.options.get(self.selected)
    }

    /// Current display label shown in a closed menu box.
    #[must_use]
    pub fn current_label(&self) -> &str {
        self.current_option().map_or("", |opt| opt.label.as_str())
    }

    /// Choose the option at `index`, updating `self.selected` and returning the
    /// action to dispatch.
    pub fn choose(&mut self, index: usize) -> Option<InputAction> {
        if index >= self.options.len() {
            return None;
        }
        self.selected = index;
        self.cleared = false;
        self.action_for_option(&self.options[index])
    }

    /// Choose the first option matching `value` (or **All** for empty string on
    /// a data-derived menu), returning the action to dispatch.
    pub fn choose_value(&mut self, value: &SpecValue) -> Option<InputAction> {
        if self.derived && matches!(value, SpecValue::String(s) if s.is_empty()) {
            return self.choose(0);
        }
        let idx = self
            .options
            .iter()
            .position(|o| !o.is_all && values_match(&o.value, value))?;
        self.choose(idx)
    }

    /// Compute the [`InputAction`] corresponding to `opt`.
    #[must_use]
    pub fn action_for_option(&self, opt: &PageMenuOption) -> Option<InputAction> {
        match self.target.as_ref()? {
            InputTarget::Param(name) => Some(InputAction::SetParam {
                name: name.clone(),
                value: opt.value.clone(),
            }),
            InputTarget::Selection { name, contributor } => {
                if opt.is_all {
                    return Some(InputAction::ClearSelect {
                        name: name.clone(),
                        contributor: contributor.clone(),
                    });
                }
                let field = self.field.as_deref()?;
                let quoted = quote_ident(field);

                if let Some(how) = self.list_match {
                    let values = list_match_values(&opt.value);
                    if values.is_empty() {
                        return Some(InputAction::ClearSelect {
                            name: name.clone(),
                            contributor: contributor.clone(),
                        });
                    }
                    return Some(InputAction::Select {
                        name: name.clone(),
                        contributor: contributor.clone(),
                        predicate: Predicate::ListContains {
                            column: quoted,
                            how,
                            values,
                        },
                    });
                }

                // Standard equality / membership match.
                match &opt.value {
                    SpecValue::String(s) if s.is_empty() => Some(InputAction::ClearSelect {
                        name: name.clone(),
                        contributor: contributor.clone(),
                    }),
                    SpecValue::Null => Some(InputAction::Select {
                        name: name.clone(),
                        contributor: contributor.clone(),
                        predicate: Predicate::PointSet {
                            fields: vec![quoted],
                            tuples: vec![vec![None]],
                        },
                    }),
                    SpecValue::Array(items) => {
                        if items.is_empty() {
                            return Some(InputAction::ClearSelect {
                                name: name.clone(),
                                contributor: contributor.clone(),
                            });
                        }
                        if items.iter().any(|v| matches!(v, SpecValue::Null)) {
                            let tuples: Vec<Vec<Option<ScalarValue>>> = items
                                .iter()
                                .map(|v| vec![spec_value_to_scalar(v)])
                                .collect();
                            Some(InputAction::Select {
                                name: name.clone(),
                                contributor: contributor.clone(),
                                predicate: Predicate::PointSet {
                                    fields: vec![quoted],
                                    tuples,
                                },
                            })
                        } else {
                            let values: Vec<ScalarValue> =
                                items.iter().filter_map(spec_value_to_scalar).collect();
                            if values.is_empty() {
                                return Some(InputAction::ClearSelect {
                                    name: name.clone(),
                                    contributor: contributor.clone(),
                                });
                            }
                            Some(InputAction::Select {
                                name: name.clone(),
                                contributor: contributor.clone(),
                                predicate: Predicate::Point {
                                    column: quoted,
                                    values,
                                    meta: None,
                                },
                            })
                        }
                    }
                    scalar => {
                        let sv = spec_value_to_scalar(scalar)?;
                        Some(InputAction::Select {
                            name: name.clone(),
                            contributor: contributor.clone(),
                            predicate: Predicate::Point {
                                column: quoted,
                                values: vec![sv],
                                meta: None,
                            },
                        })
                    }
                }
            }
        }
    }

    fn select_matching_value(&mut self, value: &SpecValue, insert_if_missing: bool) {
        if let Some(idx) = self
            .options
            .iter()
            .position(|o| !o.is_all && values_match(&o.value, value))
        {
            self.selected = idx;
        } else if insert_if_missing {
            let opt = PageMenuOption {
                value: value.clone(),
                label: option_display_label(value),
                is_all: false,
            };
            let pos = usize::from(self.derived && !self.options.is_empty());
            self.options.insert(pos, opt);
            self.selected = pos;
        }
    }
}

fn all_option() -> PageMenuOption {
    PageMenuOption {
        value: SpecValue::String(String::new()),
        label: "All".to_string(),
        is_all: true,
    }
}

fn parse_literal_options(input: &Input) -> Option<Vec<PageMenuOption>> {
    let Some(ValueOrParamRef::Value(SpecValue::Array(items))) = input.options.get("options") else {
        return None;
    };
    if items.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            SpecValue::Object(map) if map.contains_key("value") => {
                let value = map.get("value").cloned().unwrap_or(SpecValue::Null);
                let label = match map.get("label") {
                    Some(SpecValue::String(s)) => s.clone(),
                    Some(other) => option_display_label(other),
                    None => option_display_label(&value),
                };
                out.push(PageMenuOption {
                    value,
                    label,
                    is_all: false,
                });
            }
            other => {
                let label = option_display_label(other);
                out.push(PageMenuOption {
                    value: other.clone(),
                    label,
                    is_all: false,
                });
            }
        }
    }
    Some(out)
}

fn list_match_values(value: &SpecValue) -> Vec<ScalarValue> {
    match value {
        SpecValue::Null => Vec::new(),
        SpecValue::String(s) if s.is_empty() => Vec::new(),
        SpecValue::Array(items) => items.iter().filter_map(spec_value_to_scalar).collect(),
        other => spec_value_to_scalar(other).into_iter().collect(),
    }
}

/// Equality helper that matches integer/float numbers when they represent the
/// same numeric value (e.g. `0` in `params:` and `0.0` in `{ value: 0.0 }`),
/// while preserving exact equality for all other variants.
fn values_match(a: &SpecValue, b: &SpecValue) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (SpecValue::Integer(i), SpecValue::Float(f))
        | (SpecValue::Float(f), SpecValue::Integer(i)) => (*i as f64 - *f).abs() < f64::EPSILON,
        _ => false,
    }
}

fn scalar_to_spec_value(v: &ScalarValue) -> SpecValue {
    match v {
        ScalarValue::Text(s) => SpecValue::String(s.clone()),
        ScalarValue::Int(i) => SpecValue::Integer(*i),
        ScalarValue::Float(f) => SpecValue::Float(*f),
        ScalarValue::Bool(b) => SpecValue::Bool(*b),
        ScalarValue::RawNumber(s) => s
            .parse::<i64>()
            .map(SpecValue::Integer)
            .or_else(|_| s.parse::<f64>().map(SpecValue::Float))
            .unwrap_or_else(|_| SpecValue::String(s.clone())),
        ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us) => {
            SpecValue::Integer(*us)
        }
    }
}

fn spec_value_from_menu_predicate(pred: &Predicate) -> Option<SpecValue> {
    match pred {
        Predicate::Point { values, .. } | Predicate::ListContains { values, .. } => {
            match values.as_slice() {
                [single] => Some(scalar_to_spec_value(single)),
                many if !many.is_empty() => Some(SpecValue::Array(
                    many.iter().map(scalar_to_spec_value).collect(),
                )),
                _ => None,
            }
        }
        Predicate::PointSet { fields, tuples } if fields.len() == 1 => match tuples.as_slice() {
            [single] if single.len() == 1 => Some(
                single[0]
                    .as_ref()
                    .map_or(SpecValue::Null, scalar_to_spec_value),
            ),
            many if !many.is_empty() && many.iter().all(|t| t.len() == 1) => {
                Some(SpecValue::Array(
                    many.iter()
                        .map(|t| t[0].as_ref().map_or(SpecValue::Null, scalar_to_spec_value))
                        .collect(),
                ))
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::Engine;
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::layout::collect_input_nodes;
    use brightfield_spec::{parse_spec, Format};

    fn load(yaml: &str) -> (Spec, Session) {
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("load")
            .session;
        (parsed.spec, session)
    }

    fn first_menu(spec: &Spec) -> PageMenuModel {
        let (path, input) = collect_input_nodes(spec)
            .into_iter()
            .find(|(_, inp)| inp.kind == InputKind::Menu)
            .expect("menu node");
        PageMenuModel::from_input(spec, &path, input).expect("menu model")
    }

    #[test]
    fn data_derived_menu_has_all_entry_and_publishes_and_clears() {
        let yaml = r#"
params:
  cat: { select: intersect }
data:
  t:
    - { sport: aquatics, x: 1 }
    - { sport: archery, x: 2 }
vconcat:
  - input: menu
    label: Sport
    as: $cat
    from: t
    column: sport
  - plot:
      - mark: dot
        data: { from: t, filterBy: $cat }
        x: x
        y: x
"#;
        let (spec, session) = load(yaml);
        let mut menu = first_menu(&spec);
        menu.refresh(&session).expect("refresh");
        assert_eq!(menu.options.len(), 3);
        assert!(menu.options[0].is_all);
        assert_eq!(menu.options[0].label, "All");
        assert_eq!(menu.options[1].label, "aquatics");
        assert_eq!(menu.options[2].label, "archery");
        assert_eq!(menu.selected, 0);

        let act = menu.choose(1).expect("choose aquatics");
        assert_eq!(
            act,
            InputAction::Select {
                name: "cat".to_string(),
                contributor: menu.contributor.clone(),
                predicate: Predicate::Point {
                    column: "\"sport\"".to_string(),
                    values: vec![ScalarValue::Text("aquatics".to_string())],
                    meta: None,
                },
            }
        );

        let clear = menu.choose(0).expect("choose All");
        assert_eq!(
            clear,
            InputAction::ClearSelect {
                name: "cat".to_string(),
                contributor: menu.contributor.clone(),
            }
        );
    }

    #[test]
    fn menu_reads_value_label_objects_null_and_list_values() {
        let yaml = r#"
params:
  frame: [-6, 0]
  offset: null
data:
  t:
    - { x: 1 }
vconcat:
  - input: menu
    label: Window Frame
    as: $frame
    options:
      - { label: 'Prior 6', value: [-6, 0] }
      - { label: 'Global', value: [null, null] }
  - input: menu
    label: Offset
    as: $offset
    options:
      - { label: none, value: null }
      - { label: center, value: center }
  - plot:
      - mark: dot
        data: { from: t }
        x: x
        y: x
"#;
        let (spec, session) = load(yaml);
        let inputs = collect_input_nodes(&spec);
        let mut frame_menu =
            PageMenuModel::from_input(&spec, &inputs[0].0, inputs[0].1).expect("frame");
        frame_menu.refresh(&session).expect("refresh");
        assert_eq!(frame_menu.options[0].label, "Prior 6");
        assert_eq!(frame_menu.options[1].label, "Global");
        assert_eq!(frame_menu.selected, 0);
        assert_eq!(
            frame_menu.choose(1),
            Some(InputAction::SetParam {
                name: "frame".to_string(),
                value: SpecValue::Array(vec![SpecValue::Null, SpecValue::Null]),
            })
        );

        let mut offset_menu =
            PageMenuModel::from_input(&spec, &inputs[1].0, inputs[1].1).expect("offset");
        offset_menu.refresh(&session).expect("refresh");
        assert_eq!(offset_menu.selected, 0);
        assert_eq!(
            offset_menu.choose(0),
            Some(InputAction::SetParam {
                name: "offset".to_string(),
                value: SpecValue::Null,
            })
        );
    }

    #[test]
    fn menu_with_list_match_publishes_list_contains_and_clears_on_empty() {
        let yaml = r#"
params:
  sel: { select: intersect }
data:
  t:
    query: "SELECT 1 AS x, ['a', 'b'] AS tags UNION ALL SELECT 2, ['b', 'c']"
vconcat:
  - input: menu
    as: $sel
    column: tags
    listMatch: all
    options:
      - { label: All, value: [] }
      - { label: A and B, value: [a, b] }
      - { label: Only C, value: c }
  - plot:
      - mark: dot
        data: { from: t, filterBy: $sel }
        x: x
        y: x
"#;
        let (spec, session) = load(yaml);
        let mut menu = first_menu(&spec);
        menu.refresh(&session).expect("refresh");

        // Empty list clears the clause.
        assert_eq!(
            menu.choose(0),
            Some(InputAction::ClearSelect {
                name: "sel".to_string(),
                contributor: menu.contributor.clone(),
            })
        );

        // Multi-item list produces ListContains with ListMatch::All.
        assert_eq!(
            menu.choose(1),
            Some(InputAction::Select {
                name: "sel".to_string(),
                contributor: menu.contributor.clone(),
                predicate: Predicate::ListContains {
                    column: "\"tags\"".to_string(),
                    how: ListMatch::All,
                    values: vec![
                        ScalarValue::Text("a".to_string()),
                        ScalarValue::Text("b".to_string()),
                    ],
                },
            })
        );

        // Single scalar wraps into a 1-element list.
        assert_eq!(
            menu.choose(2),
            Some(InputAction::Select {
                name: "sel".to_string(),
                contributor: menu.contributor.clone(),
                predicate: Predicate::ListContains {
                    column: "\"tags\"".to_string(),
                    how: ListMatch::All,
                    values: vec![ScalarValue::Text("c".to_string())],
                },
            })
        );
    }

    #[test]
    fn menu_honours_filter_by_and_re_queries_when_it_changes() {
        let yaml = r#"
params:
  f: { select: crossfilter }
data:
  t:
    - { team: Dream, player: Rhyne, x: 1 }
    - { team: Aces, player: Aja, x: 2 }
vconcat:
  - input: menu
    from: t
    column: team
    as: $f
  - input: menu
    from: t
    column: player
    filterBy: $f
    as: $f
  - plot:
      - mark: dot
        data: { from: t, filterBy: $f }
        x: x
        y: x
"#;
        let (spec, mut session) = load(yaml);
        let inputs = collect_input_nodes(&spec);
        let mut team = PageMenuModel::from_input(&spec, &inputs[0].0, inputs[0].1).expect("team");
        let mut player =
            PageMenuModel::from_input(&spec, &inputs[1].0, inputs[1].1).expect("player");

        team.refresh(&session).expect("team refresh");
        player.refresh(&session).expect("player refresh");
        assert_eq!(player.options.len(), 3, "All + Aja + Rhyne");

        // Choose Dream in team menu -> push into session.
        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = team.choose_value(&SpecValue::String("Dream".to_string()))
        else {
            panic!("expected Select");
        };
        session.set_selection_state(&name, contributor, predicate);

        // Refresh player menu: narrowed to Dream's players only.
        assert_eq!(
            player.refresh(&session).expect("player filtered refresh"),
            None
        );
        let labels: Vec<&str> = player.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, vec!["All", "Rhyne"]);

        // Choose Rhyne and push into session, then switch team to Aces -> Rhyne
        // disappears from player menu and refresh emits ClearSelect so the stale
        // clause is retracted.
        let Some(InputAction::Select {
            name: pname,
            contributor: pcontrib,
            predicate: ppred,
        }) = player.choose_value(&SpecValue::String("Rhyne".to_string()))
        else {
            panic!("choose Rhyne");
        };
        session.set_selection_state(&pname, pcontrib, ppred);
        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = team.choose_value(&SpecValue::String("Aces".to_string()))
        else {
            panic!("expected Select");
        };
        session.set_selection_state(&name, contributor, predicate);
        assert_eq!(
            player.refresh(&session).expect("stale choice cleared"),
            Some(InputAction::ClearSelect {
                name: "f".to_string(),
                contributor: player.contributor.clone(),
            })
        );
        assert_eq!(player.selected, 0);
    }

    #[test]
    fn menu_with_initial_value_emits_initial_selection_action() {
        let yaml = r#"
data:
  t:
    - { sport: aquatics, x: 1 }
    - { sport: archery, x: 2 }
vconcat:
  - input: menu
    as: $query
    from: t
    column: sport
    value: aquatics
  - plot:
      - mark: dot
        data: { from: t, filterBy: $query }
        x: x
        y: x
"#;
        let (spec, session) = load(yaml);
        let mut menu = first_menu(&spec);
        menu.refresh(&session).expect("refresh");
        assert_eq!(menu.current_label(), "aquatics");
        assert_eq!(
            menu.initial_action(),
            Some(InputAction::Select {
                name: "query".to_string(),
                contributor: menu.contributor.clone(),
                predicate: Predicate::Point {
                    column: "\"sport\"".to_string(),
                    values: vec![ScalarValue::Text("aquatics".to_string())],
                    meta: None,
                },
            })
        );
    }

    #[test]
    fn stale_menu_under_single_selection_does_not_clear_another_contributors_clause() {
        let yaml = r#"
params:
  f: { select: single }
data:
  t:
    - { team: Aces, player: Aja }
    - { team: Dream, player: Rhyne }
vconcat:
  - input: menu
    as: $f
    from: t
    column: team
  - input: menu
    as: $f
    from: t
    column: player
    filterBy: $f
"#;
        let (spec, mut session) = load(yaml);
        let nodes = collect_input_nodes(&spec);
        let mut team = PageMenuModel::from_input(&spec, &nodes[0].0, nodes[0].1).unwrap();
        let mut player = PageMenuModel::from_input(&spec, &nodes[1].0, nodes[1].1).unwrap();
        team.refresh(&session).unwrap();
        player.refresh(&session).unwrap();

        // Pick player=Rhyne, then pick team=Aces (under `single`, team replaces player).
        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = player.choose_value(&SpecValue::String("Rhyne".to_string()))
        else {
            panic!("player select");
        };
        session.propagate_selection(&name, contributor, predicate);

        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = team.choose_value(&SpecValue::String("Aces".to_string()))
        else {
            panic!("team select");
        };
        // Under single resolution, team's clause supersedes player's.
        session.clear_selection_state(&name, player.contributor.clone());
        session.propagate_selection(&name, contributor, predicate);

        // Refreshing player sees Rhyne is gone, resets to All, and MUST NOT
        // emit ClearSelect because player no longer owns the clause.
        let clear = player.refresh(&session).expect("player refresh");
        assert_eq!(clear, None, "must not retract another contributor's clause");
        assert_eq!(player.selected, 0);
    }

    #[test]
    fn menu_sync_reconstructs_selection_on_rebuild_and_clears_literal_menu() {
        let yaml = r#"
params:
  f: { select: intersect }
data:
  t:
    - { sport: aquatics }
    - { sport: archery }
vconcat:
  - input: menu
    as: $f
    from: t
    column: sport
  - input: menu
    as: $f
    field: sport
    options: [aquatics, archery]
"#;
        let (spec, mut session) = load(yaml);
        let nodes = collect_input_nodes(&spec);
        let mut derived = PageMenuModel::from_input(&spec, &nodes[0].0, nodes[0].1).unwrap();
        derived.refresh(&session).unwrap();
        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = derived.choose_value(&SpecValue::String("archery".to_string()))
        else {
            panic!("derived select");
        };
        session.propagate_selection(&name, contributor, predicate);

        // Rebuild a fresh derived model against the existing session and sync:
        // it must recover "archery" instead of resetting to "All".
        let mut rebuilt = PageMenuModel::from_input(&spec, &nodes[0].0, nodes[0].1).unwrap();
        rebuilt.refresh(&session).unwrap();
        rebuilt.sync_from_session(&session);
        assert_eq!(rebuilt.current_label(), "archery");

        // Literal menu synced when no clause is held marks itself cleared.
        let mut literal = PageMenuModel::from_input(&spec, &nodes[1].0, nodes[1].1).unwrap();
        assert_eq!(literal.current_label(), "aquatics");
        literal.sync_from_session(&session);
        assert!(literal.cleared);
        assert_eq!(literal.current_label(), "");
    }

    #[test]
    fn truncated_menu_preserves_valid_choice_sorted_past_cap() {
        // Generate 1050 distinct string values ("v0000".."v1049") so "v1049"
        // sorts past PAGE_MENU_OPTIONS_CAP (1000).
        let yaml = r#"
params:
  f: { select: crossfilter }
data:
  t:
    query: "SELECT printf('v%04d', i) AS k, CASE WHEN i >= 1040 THEN 'tail' ELSE 'head' END AS grp FROM range(1050) r(i)"
vconcat:
  - input: menu
    as: $f
    from: t
    column: grp
  - input: menu
    as: $f
    from: t
    column: k
    filterBy: $f
"#;
        let (spec, mut session) = load(yaml);
        let nodes = collect_input_nodes(&spec);
        let mut grp = PageMenuModel::from_input(&spec, &nodes[0].0, nodes[0].1).unwrap();
        let mut item = PageMenuModel::from_input(&spec, &nodes[1].0, nodes[1].1).unwrap();
        grp.refresh(&session).unwrap();
        // Narrow to 'tail' first so v1049 is in the first 1000.
        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = grp.choose_value(&SpecValue::String("tail".to_string()))
        else {
            panic!("grp select");
        };
        session.propagate_selection(&name, contributor.clone(), predicate);
        item.refresh(&session).unwrap();
        assert!(!item.truncated);
        let Some(InputAction::Select {
            name: iname,
            contributor: icontrib,
            predicate: ipred,
        }) = item.choose_value(&SpecValue::String("v1049".to_string()))
        else {
            panic!("pick v1049");
        };
        session.propagate_selection(&iname, icontrib, ipred);

        // Broaden grp back to All: now 1050 values exist (truncated=true) and
        // v1049 sorts past index 1000, but it still exists in DuckDB!
        session.clear_selection_state(&name, contributor);
        let clear = item.refresh(&session).expect("broadened refresh");
        assert!(item.truncated);
        assert_eq!(clear, None, "valid choice past cap must not be retracted");
        assert_eq!(item.current_label(), "v1049");
    }

    #[test]
    fn literal_menu_clearing_option_and_list_or_null_predicates_sync_cleanly() {
        let yaml = r#"
params:
  f: { select: intersect }
data:
  t:
    - { tag: ["a", "b"], kind: null }
    - { tag: ["b"], kind: "x" }
vconcat:
  - input: menu
    as: $f
    field: tag
    listMatch: any
    options:
      - { label: "All tags", value: [] }
      - { label: "Tag A", value: "a" }
  - input: menu
    as: $f
    field: kind
    options:
      - { label: "All kinds", value: "" }
      - { label: "Missing", value: null }
      - { label: "Missing or X", value: [null, "x"] }
"#;
        let (spec, mut session) = load(yaml);
        let nodes = collect_input_nodes(&spec);

        // With no clause held, literal menus declaring a clearing option select
        // that option rather than setting `cleared = true`.
        let mut list_menu = PageMenuModel::from_input(&spec, &nodes[0].0, nodes[0].1).unwrap();
        list_menu.sync_from_session(&session);
        assert!(!list_menu.cleared);
        assert_eq!(list_menu.current_label(), "All tags");

        let mut null_menu = PageMenuModel::from_input(&spec, &nodes[1].0, nodes[1].1).unwrap();
        null_menu.sync_from_session(&session);
        assert!(!null_menu.cleared);
        assert_eq!(null_menu.current_label(), "All kinds");

        // Choose Tag A (`ListContains`) and Missing (`PointSet` with Null),
        // push both into the session, and verify rebuilt models recover both.
        let Some(InputAction::Select {
            name: n1,
            contributor: c1,
            predicate: p1,
        }) = list_menu.choose(1)
        else {
            panic!("list select");
        };
        session.propagate_selection(&n1, c1, p1);
        let Some(InputAction::Select {
            name: n2,
            contributor: c2,
            predicate: p2,
        }) = null_menu.choose(1)
        else {
            panic!("null select");
        };
        session.propagate_selection(&n2, c2, p2);

        let mut rebuilt_list = PageMenuModel::from_input(&spec, &nodes[0].0, nodes[0].1).unwrap();
        rebuilt_list.sync_from_session(&session);
        assert_eq!(rebuilt_list.current_label(), "Tag A");

        let mut rebuilt_null = PageMenuModel::from_input(&spec, &nodes[1].0, nodes[1].1).unwrap();
        rebuilt_null.sync_from_session(&session);
        assert_eq!(rebuilt_null.current_label(), "Missing");
    }
}
