//! Framework-free model for `input: slider` widgets on the page and in the
//! controls rail.
//!
//! Supports Mosaic's `slider` options (`as`, `from`, `column`, `field`,
//! `filterBy`, `label`, `min`, `max`, `step`, `value`, `select: point |
//! interval`, `width`). When `min` or `max` is omitted and `from` + `column`
//! are declared, the range is queried from DuckDB (honouring `filterBy`, held
//! by `slider_range_honours_filter_by`), with a default `step` of
//! `(max - min) / 500` (`slider_derives_range_and_one_five_hundredth_step_from_data`).

use brightfield_engine::{Session, TableSource};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Input, ParamNode, Spec, SpecValue};
use brightfield_spec::vocab::InputKind;
use brightfield_sql::ir::{Predicate, ScalarValue};

use super::{
    number_option, quote_ident, resolve_from_source, resolve_target, string_option, InputAction,
    InputTarget,
};

/// How a slider publishes its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderSelectMode {
    /// Sets a declared scalar parameter (`Interaction::SetParam`).
    Param,
    /// Publishes an equality clause `field = value` into a selection.
    Point,
    /// Publishes an interval clause `field BETWEEN min AND value` into a selection.
    Interval,
}

/// Framework-free state and query model for one `input: slider` widget.
#[derive(Debug, Clone, PartialEq)]
pub struct PageSliderModel {
    /// Layout component path (e.g. `root/vconcat[0]/hconcat[0]`).
    pub path: String,
    /// Unique contributor path (`{path}/input[slider]`).
    pub contributor: ComponentPath,
    /// Target parameter or selection.
    pub target: Option<InputTarget>,
    /// Whether this slider writes a param, point clause, or interval clause.
    pub mode: SliderSelectMode,
    /// Display label beside the slider.
    pub label: Option<String>,
    /// Optional `from:` table for data-derived range.
    pub from: Option<TableSource>,
    /// Optional `column:` in `from:` whose min/max sets the range.
    pub column: Option<String>,
    /// Database column used in emitted selection predicates (`field:` or `column:`).
    pub field: Option<String>,
    /// Optional `filterBy:` selection name for the range query.
    pub filter_by: Option<String>,
    /// Declared `min:` if literal in the spec.
    pub declared_min: Option<f64>,
    /// Declared `max:` if literal in the spec.
    pub declared_max: Option<f64>,
    /// Declared `step:` if literal in the spec.
    pub declared_step: Option<f64>,
    /// Declared initial `value:` if literal in the spec.
    pub declared_value: Option<f64>,
    /// Effective minimum bound.
    pub min: f64,
    /// Effective maximum bound.
    pub max: f64,
    /// Effective step (`None` = continuous).
    pub step: Option<f64>,
    /// Current slider value.
    pub value: f64,
    /// Optional explicit pixel width from `width:`.
    pub width: Option<f64>,
    /// Whether this slider has resolved valid `[min, max]` bounds (false when
    /// data-derived bounds have not loaded or failed, preventing dispatch
    /// against placeholder `[0, 1]` bounds).
    pub range_ready: bool,
    /// Last DuckDB refresh error, if any.
    pub last_error: Option<String>,
    /// Whether `refresh` has seeded the initial value once.
    seeded: bool,
}

impl PageSliderModel {
    /// Build a [`PageSliderModel`] from an [`Input`] AST node at `path`.
    ///
    /// Uses [`brightfield_spec::analysis::slider_selection_mode`] so page
    /// sliders, rail controls, and analysis agree on selection vs scalar mode
    /// and reject incomplete selection sliders lacking both literal bounds and
    /// a `from:` + `column:` data source.
    #[must_use]
    pub fn from_input(spec: &Spec, path: &str, input: &Input) -> Option<Self> {
        if input.kind != InputKind::Slider {
            return None;
        }
        let contributor_str = format!("{path}/input[slider]");
        let target = resolve_target(spec, input.as_param.as_ref(), contributor_str.clone());
        let mode = match (
            &target,
            brightfield_spec::analysis::slider_selection_mode(spec, input),
        ) {
            (Some(InputTarget::Param(_)), _) => SliderSelectMode::Param,
            (_, Some(false)) => SliderSelectMode::Interval,
            (_, Some(true)) => SliderSelectMode::Point,
            (_, None) => SliderSelectMode::Param,
        };

        let label = string_option(input, "label");
        let from = resolve_from_source(input);
        let column = string_option(input, "column");
        let field = string_option(input, "field").or_else(|| column.clone());
        let filter_by = input.filter_by.as_ref().map(|p| p.0.clone());
        let declared_min = number_option(input, "min");
        let declared_max = number_option(input, "max");
        let declared_step = number_option(input, "step").filter(|s| *s > 0.0);
        let declared_value = number_option(input, "value");
        let width = number_option(input, "width").filter(|w| *w > 0.0);

        let has_literal_bounds = declared_min.is_some() && declared_max.is_some();
        let has_data_source = from.is_some() && column.is_some();
        // Match `build_interval_sliders`: omit incomplete selection sliders
        // lacking a target selection, column/field, or both literal bounds and
        // a data source.
        if mode != SliderSelectMode::Param
            && (target.is_none() || field.is_none() || (!has_literal_bounds && !has_data_source))
        {
            return None;
        }

        let min = declared_min.unwrap_or(0.0);
        let max = declared_max.unwrap_or(1.0);
        let param_default = match &target {
            Some(InputTarget::Param(name)) => match spec.params.get(name) {
                Some(ParamNode::Value(SpecValue::Integer(i))) => Some(*i as f64),
                Some(ParamNode::Value(SpecValue::Float(f))) if f.is_finite() => Some(*f),
                _ => None,
            },
            _ => None,
        };
        let value = match &target {
            Some(InputTarget::Param(_)) => param_default.or(declared_value),
            _ => declared_value.or(param_default),
        }
        .unwrap_or(match mode {
            SliderSelectMode::Interval => max,
            SliderSelectMode::Param | SliderSelectMode::Point => (min + max) / 2.0,
        })
        .clamp(min.min(max), min.max(max));

        Some(Self {
            path: path.to_string(),
            contributor: ComponentPath(contributor_str),
            target,
            mode,
            label,
            from,
            column,
            field,
            filter_by,
            declared_min,
            declared_max,
            declared_step,
            declared_value,
            min,
            max,
            step: declared_step,
            value,
            width,
            range_ready: has_literal_bounds || !has_data_source,
            last_error: None,
            seeded: false,
        })
    }

    /// Stable key matching `IntervalControl::key` so page sliders and rail
    /// sliders share UI drag state.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.contributor.0
    }

    /// Whether this slider needs a DuckDB range query (either `min` or `max`
    /// omitted with `from` + `column` present).
    #[must_use]
    pub fn derives_range(&self) -> bool {
        (self.declared_min.is_none() || self.declared_max.is_none())
            && self.from.is_some()
            && self.column.is_some()
    }

    /// Query DuckDB for data-derived `min`/`max` (honouring `filterBy`), set
    /// default step `(max - min) / 500` when derived without explicit `step:`,
    /// and reconcile the value and any held selection clause when the range
    /// shifts.
    ///
    /// Returns `Ok(Some(action))` when a post-seed range shift requires
    /// retracting or updating an active selection clause (or clamping a bound
    /// scalar parameter) in DuckDB.
    pub fn refresh(&mut self, session: &Session) -> Result<Option<InputAction>, String> {
        let old_min = self.min;
        let old_max = self.max;
        let mut derived_from_data = false;
        if self.derives_range() {
            if let (Some(from), Some(col)) = (self.from.as_ref(), self.column.as_deref()) {
                match session.column_min_max(
                    from,
                    col,
                    self.filter_by.as_deref(),
                    &self.contributor.0,
                ) {
                    Ok(Some((lo, hi))) => {
                        if self.declared_min.is_none() {
                            self.min = lo;
                            derived_from_data = true;
                        }
                        if self.declared_max.is_none() {
                            self.max = hi;
                            derived_from_data = true;
                        }
                        self.range_ready = true;
                        self.last_error = None;
                    }
                    Ok(None) => {
                        self.range_ready =
                            self.declared_min.is_some() && self.declared_max.is_some();
                        self.last_error = None;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        self.range_ready =
                            self.declared_min.is_some() && self.declared_max.is_some();
                        self.last_error = Some(msg.clone());
                        return Err(msg);
                    }
                }
            }
        } else {
            self.range_ready = true;
            self.last_error = None;
        }

        if !self.range_ready {
            // Data range unavailable: retract any active clause if held, and do
            // not dispatch against placeholder `[0, 1]` bounds.
            let clear = match &self.target {
                Some(InputTarget::Selection { name, contributor })
                    if session
                        .current_selections()
                        .get(name)
                        .is_some_and(|entries| entries.iter().any(|(c, _)| c == contributor)) =>
                {
                    Some(InputAction::ClearSelect {
                        name: name.clone(),
                        contributor: contributor.clone(),
                    })
                }
                _ => None,
            };
            return Ok(clear);
        }

        if self.declared_step.is_none() && derived_from_data {
            let span = self.max - self.min;
            if span > 0.0 && span.is_finite() {
                self.step = Some(span / 500.0);
            }
        }

        let (lo, hi) = (self.min.min(self.max), self.min.max(self.max));
        let param_val = match &self.target {
            Some(InputTarget::Param(name)) => match session.current_params().get(name) {
                Some(SpecValue::Integer(i)) => Some(*i as f64),
                Some(SpecValue::Float(f)) if f.is_finite() => Some(*f),
                _ => None,
            },
            _ => None,
        };
        let held_clause = match &self.target {
            Some(InputTarget::Selection { name, contributor }) => session
                .current_selections()
                .get(name)
                .and_then(|entries| entries.iter().find(|(c, _)| c == contributor))
                .map(|(_, pred)| pred),
            _ => None,
        };
        if !self.seeded {
            self.seeded = true;
            let held_val = held_clause.and_then(slider_value_from_predicate);
            let raw = held_val
                .or_else(|| match &self.target {
                    Some(InputTarget::Param(_)) => param_val.or(self.declared_value),
                    _ => self.declared_value.or(param_val),
                })
                .unwrap_or_else(|| self.resting_default());
            self.value = raw.clamp(lo, hi);
            return Ok(None);
        }

        if let Some(live_param) = param_val {
            self.value = live_param;
        }

        let out_of_range = self.value < lo || self.value > hi;
        if out_of_range {
            self.value = match self.mode {
                SliderSelectMode::Interval => self.max,
                SliderSelectMode::Param | SliderSelectMode::Point => self.value.clamp(lo, hi),
            };
            let action = match &self.target {
                Some(InputTarget::Selection { name, contributor }) if held_clause.is_some() => {
                    Some(InputAction::ClearSelect {
                        name: name.clone(),
                        contributor: contributor.clone(),
                    })
                }
                Some(InputTarget::Param(_)) => self.action_for(self.value),
                _ => None,
            };
            return Ok(action);
        }

        if let Some(pred) = held_clause {
            if self.mode == SliderSelectMode::Interval {
                let held_lo_differs = match pred {
                    Predicate::Interval {
                        lo: ScalarValue::Float(v),
                        ..
                    } => (*v - self.min).abs() > f64::EPSILON,
                    _ => (self.min - old_min).abs() > f64::EPSILON,
                };
                if held_lo_differs {
                    return Ok(self.action_for(self.value));
                }
            }
        } else if self.mode == SliderSelectMode::Interval
            && (self.value - old_max).abs() <= f64::EPSILON
        {
            // Resting at the top of an unfiltered range tracks the new max.
            self.value = self.max;
        } else {
            self.value = self.value.clamp(lo, hi);
        }

        Ok(None)
    }

    /// Resting default value when no selection clause is held (upper bound for
    /// interval sliders, declared value or midpoint for point/param sliders).
    #[must_use]
    pub fn resting_default(&self) -> f64 {
        let (lo, hi) = (self.min.min(self.max), self.min.max(self.max));
        match self.mode {
            SliderSelectMode::Interval => self.max.clamp(lo, hi),
            SliderSelectMode::Param | SliderSelectMode::Point => self
                .declared_value
                .unwrap_or((self.min + self.max) / 2.0)
                .clamp(lo, hi),
        }
    }

    /// Whether the live session currently holds a selection clause contributed
    /// by this slider.
    #[must_use]
    pub fn has_held_clause(&self, session: &Session) -> bool {
        matches!(
            &self.target,
            Some(InputTarget::Selection { name, contributor })
                if session
                    .current_selections()
                    .get(name)
                    .is_some_and(|entries| entries.iter().any(|(c, _)| c == contributor))
        )
    }

    /// Re-sync `self.value` against the live session's selection clauses and
    /// params (recovering a restored session's held bound or resetting to the
    /// resting default after an external Clear Selection). Returns `true` when
    /// `self.value` changed.
    pub fn sync_from_session(&mut self, session: &Session) -> bool {
        let (lo, hi) = (self.min.min(self.max), self.min.max(self.max));
        let next = match &self.target {
            Some(InputTarget::Param(name)) => match session.current_params().get(name) {
                Some(SpecValue::Integer(i)) => Some((*i as f64).clamp(lo, hi)),
                Some(SpecValue::Float(f)) if f.is_finite() => Some(f.clamp(lo, hi)),
                _ => None,
            },
            Some(InputTarget::Selection { name, contributor }) => {
                let held = session
                    .current_selections()
                    .get(name)
                    .and_then(|entries| entries.iter().find(|(c, _)| c == contributor))
                    .and_then(|(_, pred)| slider_value_from_predicate(pred));
                match held {
                    Some(v) => Some(v.clamp(lo, hi)),
                    None => Some(self.resting_default()),
                }
            }
            None => None,
        };
        if let Some(target_val) = next {
            if (target_val - self.value).abs() > f64::EPSILON {
                self.value = target_val;
                return true;
            }
        }
        false
    }

    /// Display label: explicit `label:`, else parameter/selection name, else
    /// column name.
    #[must_use]
    pub fn display_label(&self) -> &str {
        if let Some(label) = self.label.as_deref() {
            return label;
        }
        match &self.target {
            Some(InputTarget::Param(name) | InputTarget::Selection { name, .. }) => name,
            None => self.column.as_deref().unwrap_or(""),
        }
    }

    /// Build the [`InputAction`] for setting the slider to `value`.
    #[must_use]
    pub fn action_for(&self, value: f64) -> Option<InputAction> {
        match self.target.as_ref()? {
            InputTarget::Param(name) => Some(InputAction::SetParam {
                name: name.clone(),
                value: SpecValue::Float(value),
            }),
            InputTarget::Selection { name, contributor } => {
                let field = self.field.as_deref()?;
                let quoted = quote_ident(field);
                let predicate = match self.mode {
                    SliderSelectMode::Interval => Predicate::Interval {
                        column: quoted,
                        lo: ScalarValue::Float(self.min),
                        hi: ScalarValue::Float(value),
                        meta: None,
                    },
                    SliderSelectMode::Point | SliderSelectMode::Param => Predicate::Point {
                        column: quoted,
                        values: vec![ScalarValue::Float(value)],
                        meta: None,
                    },
                };
                Some(InputAction::Select {
                    name: name.clone(),
                    contributor: contributor.clone(),
                    predicate,
                })
            }
        }
    }
}

/// Extract a numeric slider handle value from a held interval or point
/// selection predicate.
#[must_use]
pub fn slider_value_from_predicate(pred: &Predicate) -> Option<f64> {
    let scalar_f64 = |v: &ScalarValue| match v {
        ScalarValue::Float(f) if f.is_finite() => Some(*f),
        ScalarValue::Int(i) => Some(*i as f64),
        ScalarValue::RawNumber(s) => s.parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    };
    match pred {
        Predicate::Interval { hi, .. } => scalar_f64(hi),
        Predicate::Point { values, .. } => values.first().and_then(scalar_f64),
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

    fn first_slider(spec: &Spec) -> PageSliderModel {
        let (path, input) = collect_input_nodes(spec)
            .into_iter()
            .find(|(_, inp)| inp.kind == InputKind::Slider)
            .expect("slider node");
        PageSliderModel::from_input(spec, &path, input).expect("slider model")
    }

    #[test]
    fn slider_derives_range_and_one_five_hundredth_step_from_data() {
        let yaml = r#"
params:
  q: { select: single }
data:
  t:
    - { v: 10, y: 1 }
    - { v: 510, y: 2 }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: v
    label: Max V
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: v
        y: y
"#;
        let (spec, session) = load(yaml);
        let mut slider = first_slider(&spec);
        assert!(slider.derives_range());
        slider.refresh(&session).expect("refresh");
        assert_eq!(slider.min, 10.0);
        assert_eq!(slider.max, 510.0);
        assert_eq!(slider.step, Some(1.0));
        assert_eq!(slider.value, 510.0);
        assert_eq!(
            slider.action_for(250.0),
            Some(InputAction::Select {
                name: "q".to_string(),
                contributor: slider.contributor.clone(),
                predicate: Predicate::Interval {
                    column: "\"v\"".to_string(),
                    lo: ScalarValue::Float(10.0),
                    hi: ScalarValue::Float(250.0),
                    meta: None,
                },
            })
        );
    }

    #[test]
    fn slider_select_point_emits_point_predicate_over_field_override() {
        let yaml = r#"
params:
  q: { select: single }
data:
  t:
    - { batch: 10, grp: 10, y: 1 }
    - { batch: 30, grp: 30, y: 2 }
vconcat:
  - input: slider
    select: point
    as: $q
    from: t
    column: batch
    field: grp
    step: 10
    value: 20
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: batch
        y: y
"#;
        let (spec, session) = load(yaml);
        let mut slider = first_slider(&spec);
        slider.refresh(&session).expect("refresh");
        assert_eq!(slider.mode, SliderSelectMode::Point);
        assert_eq!(slider.min, 10.0);
        assert_eq!(slider.max, 30.0);
        assert_eq!(slider.step, Some(10.0));
        assert_eq!(slider.value, 20.0);
        assert_eq!(
            slider.action_for(20.0),
            Some(InputAction::Select {
                name: "q".to_string(),
                contributor: slider.contributor.clone(),
                predicate: Predicate::Point {
                    column: "\"grp\"".to_string(),
                    values: vec![ScalarValue::Float(20.0)],
                    meta: None,
                },
            })
        );
    }

    #[test]
    fn slider_range_honours_filter_by() {
        let yaml = r#"
params:
  cat: { select: intersect }
  q: { select: single }
data:
  t:
    - { kind: a, v: 10 }
    - { kind: a, v: 50 }
    - { kind: b, v: 200 }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: v
    filterBy: $cat
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: v
        y: v
"#;
        let (spec, mut session) = load(yaml);
        let mut slider = first_slider(&spec);
        slider.refresh(&session).expect("unfiltered");
        assert_eq!((slider.min, slider.max), (10.0, 200.0));

        session.set_selection_state(
            "cat",
            ComponentPath("other".to_string()),
            Predicate::Point {
                column: "\"kind\"".to_string(),
                values: vec![ScalarValue::Text("a".to_string())],
                meta: None,
            },
        );
        slider.refresh(&session).expect("filtered");
        assert_eq!((slider.min, slider.max), (10.0, 50.0));
    }

    #[test]
    fn param_slider_with_static_value_prefers_live_session_param() {
        let yaml = r#"
params:
  threshold: 5
data:
  t:
    - { x: 1, y: 1 }
vconcat:
  - input: slider
    as: $threshold
    min: 0
    max: 10
    value: 5
  - plot:
      - mark: dot
        data: { from: t }
        x: x
        y: y
"#;
        let (spec, mut session) = load(yaml);
        session.propagate_param("threshold", SpecValue::Float(8.0));
        let mut slider = first_slider(&spec);
        slider.refresh(&session).expect("refresh");
        assert_eq!(
            slider.value, 8.0,
            "live session param must take precedence over static YAML value:"
        );
    }

    #[test]
    fn filter_by_slider_reconciles_stale_selection_clause_when_range_shifts() {
        let yaml = r#"
params:
  cat: { select: intersect }
  q: { select: intersect }
data:
  t:
    - { kind: a, v: 10 }
    - { kind: a, v: 50 }
    - { kind: b, v: 100 }
    - { kind: b, v: 200 }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: v
    filterBy: $cat
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: v
        y: v
"#;
        let (spec, mut session) = load(yaml);
        let mut slider = first_slider(&spec);
        // Restrict to kind = b -> range [100, 200], then drag slider to 120.
        session.set_selection_state(
            "cat",
            ComponentPath("other".to_string()),
            Predicate::Point {
                column: "\"kind\"".to_string(),
                values: vec![ScalarValue::Text("b".to_string())],
                meta: None,
            },
        );
        assert_eq!(slider.refresh(&session).expect("cat=b"), None);
        assert_eq!((slider.min, slider.max), (100.0, 200.0));
        slider.value = 120.0;
        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = slider.action_for(120.0)
        else {
            panic!("expected Select");
        };
        session.set_selection_state(&name, contributor.clone(), predicate);

        // Switch upstream category to kind = a -> range [10, 50]; 120 is out
        // of bounds, so refresh resets to 50 and returns ClearSelect.
        session.set_selection_state(
            "cat",
            ComponentPath("other".to_string()),
            Predicate::Point {
                column: "\"kind\"".to_string(),
                values: vec![ScalarValue::Text("a".to_string())],
                meta: None,
            },
        );
        let clear = slider.refresh(&session).expect("cat=a");
        assert_eq!((slider.min, slider.max, slider.value), (10.0, 50.0, 50.0));
        assert_eq!(
            clear,
            Some(InputAction::ClearSelect {
                name: "q".to_string(),
                contributor: slider.contributor.clone(),
            })
        );
    }
}
