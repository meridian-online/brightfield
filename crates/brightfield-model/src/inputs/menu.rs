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
                return Ok(None);
            };
            let dv = session
                .distinct_values_filtered(
                    from,
                    col,
                    self.filter_by.as_deref(),
                    &self.contributor.0,
                    PAGE_MENU_OPTIONS_CAP,
                    self.list_match.is_some(),
                )
                .map_err(|e| e.to_string())?;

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
            } else {
                // Fall back to index 0 when `filterBy` narrows out the prior choice,
                // and return ClearSelect so the session drops the stale clause.
                self.selected = 0;
                if let Some(InputTarget::Selection { name, contributor }) = &self.target {
                    cleared_action = Some(InputAction::ClearSelect {
                        name: name.clone(),
                        contributor: contributor.clone(),
                    });
                }
            }
        }

        Ok(cleared_action)
    }

    /// Re-sync the displayed selection from the live session (e.g. after a
    /// global Clear Selection or an external param change).
    pub fn sync_from_session(&mut self, session: &Session) {
        match &self.target {
            Some(InputTarget::Param(name)) => {
                if let Some(val) = session.current_params().get(name) {
                    self.select_matching_value(val, false);
                }
            }
            Some(InputTarget::Selection { name, contributor }) => {
                let has_clause = session
                    .current_selections()
                    .get(name)
                    .is_some_and(|entries| entries.iter().any(|(c, _)| c == contributor));
                if !has_clause && self.derived {
                    self.selected = 0;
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

    /// Currently selected option, if any.
    #[must_use]
    pub fn current_option(&self) -> Option<&PageMenuOption> {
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

        // Choose Rhyne, then switch team to Aces -> Rhyne disappears from player
        // menu and refresh emits ClearSelect so the stale clause is retracted.
        let _ = player
            .choose_value(&SpecValue::String("Rhyne".to_string()))
            .expect("choose Rhyne");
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
}
