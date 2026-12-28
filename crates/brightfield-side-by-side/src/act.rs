//! Do in Brightfield what the capture did in Mosaic, with the same values, and
//! compare the rows each selection keeps and the marks it changes.

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{AxisExtent, NavigationExtent, SqlPredicate};
use brightfield_model::inputs::menu::PageMenuModel;
use brightfield_model::inputs::search::PageSearchModel;
use brightfield_model::inputs::slider::PageSliderModel;
use brightfield_model::inputs::table::PageTableModel;
use brightfield_model::inputs::{resolve_from_source, InputAction};
use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::pick::{as_value, Pick};
use brightfield_shell::pipeline::{AxisBound, Composed, GestureBinding, LiveDashboard, PlotHandle};
use brightfield_spec::analysis::{legend_places, BrushKind, ChannelField, ComponentPath};
use brightfield_spec::ast::{declared_table, MarkData, SpecValue};
use brightfield_spec::layout::collect_input_nodes;
use brightfield_spec::vocab::InputKind;
use brightfield_sql::collect_marks;
use brightfield_sql::ir::ScalarValue;
use serde_json::Value;

use crate::compare::{cells, columns, pairs, Difference};
use crate::encode::{self, Encoded};
use crate::output::{same_value, text, Action, Mark, Output};

/// What Brightfield does for one action.
enum Doing {
    /// The interactions, and the predicate whose rows are counted.
    Apply(Vec<Interaction>, Option<SqlPredicate>),
    /// Nothing, and why.
    Unable(String),
}

/// Take each action in turn, putting the example back between them.
///
/// # Errors
///
/// When the example does not compose again once an action is undone.
pub fn interactions(
    dash: &mut LiveDashboard,
    composed: &Composed,
    mosaic: &Output,
) -> Result<Vec<Difference>, String> {
    let mut out = Vec::new();
    let plots = encode::marks_by_plot(dash.spec());
    let opened = all_marks(dash, composed);
    for action in mosaic.actions.iter().filter(|a| a.left_out.is_none()) {
        let at = place(action, mosaic);
        let doing = match (action.plot, action.interactor, action.legend, action.input) {
            (Some(p), Some(_), _, _) => gesture(
                action,
                composed
                    .plots
                    .iter()
                    .find(|h| Some(&h.path) == plots.get(p).map(|x| &x.0)),
            ),
            (Some(p), _, Some(_), _) => legend(action, dash, plots.get(p).map(|x| x.0.as_str())),
            (_, _, _, Some(_)) => input(action, dash, composed),
            _ => Doing::Unable("no such place".to_string()),
        };
        let (doing, counted) = match doing {
            Doing::Apply(doing, counted) => (doing, counted),
            Doing::Unable(why) => {
                out.push(Difference::new(4, at, took_place(action), why));
                continue;
            }
        };
        if let (Some(predicate), Some(rows)) =
            (&counted, action.selections.first().and_then(|s| s.rows))
        {
            let source = action
                .plot
                .and_then(|p| plots.get(p))
                .and_then(|(_, marks)| table(dash, marks, action.interactor.is_some()))
                .map(|t| quote(&t))
                .or_else(|| {
                    action.input.and_then(|idx| {
                        let nodes = collect_input_nodes(dash.spec());
                        let (_, inp) = nodes.get(idx)?;
                        let from = resolve_from_source(inp)?;
                        Some(dash.session().format_table_source(&from).0)
                    })
                })
                .or_else(|| {
                    plots
                        .first()
                        .and_then(|(_, marks)| table(dash, marks, false))
                        .map(|t| quote(&t))
                });
            match source
                .ok_or_else(|| "no table to count".to_string())
                .and_then(|t| count(dash, &t, predicate))
            {
                Ok(ours) if ours == rows => {}
                Ok(ours) => out.push(Difference::new(
                    4,
                    format!("{at}, rows selected"),
                    rows.to_string(),
                    ours.to_string(),
                )),
                Err(e) => out.push(Difference::new(
                    4,
                    format!("{at}, rows selected"),
                    rows.to_string(),
                    encode::first_line(&e),
                )),
            }
        }
        let undo: Vec<Interaction> = doing.iter().filter_map(|d| undone(dash, d)).collect();
        let mut after = None;
        for step in doing {
            match dash.apply(step) {
                Ok(c) => after = Some(c),
                Err(e) => {
                    after = None;
                    out.push(Difference::new(
                        4,
                        &at,
                        took_place(action),
                        format!("refused: {e}"),
                    ));
                    break;
                }
            }
        }
        if matches!(action.action.as_str(), "pan" | "zoom") {
            if let Some(after) = after {
                let path = action.plot.and_then(|p| plots.get(p)).map(|p| &p.0);
                let plot = after.plots.iter().find(|h| Some(&h.path) == path);
                moved(&at, action, plot, &mut out);
            }
        } else if let Some(after) = after {
            let now = all_marks(dash, &after);
            changes(&at, action, mosaic, &plots, &opened, &now, &mut out);
        }
        for step in undo {
            dash.apply(step)?;
        }
    }
    Ok(out)
}

fn all_marks(dash: &mut LiveDashboard, composed: &Composed) -> Vec<Encoded> {
    let n = collect_marks(dash.spec()).len();
    (0..n).map(|i| encode::mark(dash, composed, i)).collect()
}

/// A pan or a zoom changes no row in Mosaic, which draws them all and clips.
/// Brightfield reads the rows in view, so the axes are what is compared.
fn moved(at: &str, action: &Action, plot: Option<&PlotHandle>, out: &mut Vec<Difference>) {
    let ours = plot.map(encode::scales).unwrap_or_default();
    let ends = action.selections.iter().filter_map(|s| numbers(&s.value));
    for (axis, ends) in ["x", "y"].into_iter().zip(ends) {
        let mine = ours.get(axis).map(|s| s.domain.clone()).unwrap_or_default();
        // A selection's value does not say whether it is an instant; the axis does.
        let time = mine.iter().any(Value::is_i64);
        let ends = ends.map(|v| {
            if time {
                Value::from(v.round() as i64)
            } else {
                Value::from(v)
            }
        });
        let same = mine.len() == 2 && mine.iter().zip(&ends).all(|(a, b)| same_value(a, b));
        if !same {
            out.push(Difference::new(
                4,
                format!("{at}, {axis} in view"),
                ends.iter().map(text).collect::<Vec<_>>().join(" to "),
                mine.iter().map(text).collect::<Vec<_>>().join(" to "),
            ));
        }
    }
}

/// What a mark holds at one value. A pixel grid's `bandwidth` is left out: Mosaic
/// smooths the cells once it has them, and the capture keeps the cells as they
/// were counted.
fn held<'a>(mark: &'a Encoded, theirs: &Mark) -> Vec<(&'a String, &'a Value)> {
    let smoothed = theirs.grid.is_some();
    mark.constants
        .iter()
        .filter(|(key, _)| !(smoothed && key.as_str() == "bandwidth"))
        .collect()
}

/// Each mark Mosaic changed must hold the same new rows, and each it left alone
/// must be as it opened.
fn changes(
    at: &str,
    action: &Action,
    mosaic: &Output,
    plots: &[(String, Vec<usize>)],
    opened: &[Encoded],
    now: &[Encoded],
    out: &mut Vec<Difference>,
) {
    for (p, (theirs, (_, marks))) in mosaic.plots.iter().zip(plots).enumerate() {
        for (m, (opening, index)) in theirs.marks.iter().zip(marks).enumerate() {
            let (was, is) = (&opened[*index], &now[*index]);
            // A mark that never drew is already a difference in the encoding.
            if was.not_drawn.is_some() {
                continue;
            }
            let at = format!("{at}, plot {} mark {} ({})", p + 1, m + 1, was.kind);
            let changed = action.changed.iter().find(|c| c.plot == p && c.mark == m);
            let moved = was.columns != is.columns
                || held(was, opening) != held(is, opening)
                || was.counts != is.counts
                || is.not_drawn.is_some();
            match changed {
                None if moved => out.push(Difference::new(4, at, "as it opened", summed(is))),
                None => {}
                Some(_) if !moved => out.push(Difference::new(4, at, "changed", "as it opened")),
                Some(c) => {
                    let now = Mark {
                        channels: opening.channels.clone(),
                        ..opening.clone()
                    };
                    let mut found = Vec::new();
                    match (&c.grid, &c.data) {
                        (Some(grid), Some(d)) => cells(4, &at, &now, grid, d, is, &mut found),
                        (None, Some(d)) => {
                            found = columns(4, &at, &now, d, is);
                            if found.is_empty() {
                                pairs(4, &at, &now, d, is, &mut found);
                            }
                        }
                        (_, None) => {}
                    }
                    for (name, value) in &c.channels {
                        let mine = is.constants.get(name);
                        if value.column.is_none()
                            && !mine.is_some_and(|v| same_value(v, &value.value))
                        {
                            let mine = mine.map_or_else(|| "not read".to_string(), text);
                            found.push(Difference::new(
                                4,
                                format!("{at}, {name}"),
                                text(&value.value),
                                mine,
                            ));
                        }
                    }
                    out.extend(found);
                }
            }
        }
    }
}

fn summed(e: &Encoded) -> String {
    e.not_drawn
        .clone()
        .unwrap_or_else(|| format!("changed, {} rows", e.rows))
}

/// Where an action happens, in words.
fn place(action: &Action, mosaic: &Output) -> String {
    let n = |i: Option<usize>| i.map_or(0, |i| i + 1);
    if let Some(i) = action.input {
        let kind = mosaic.inputs.get(i).map_or("", |w| w.kind.as_str());
        return format!("input {} ({kind}), {}", i + 1, action.action);
    }
    let part = if action.legend.is_some() {
        "legend"
    } else {
        "interactor"
    };
    format!(
        "plot {}, {part} {}, {}",
        n(action.plot),
        n(action.legend.or(action.interactor)),
        action.action
    )
}

/// What the action did in Mosaic.
fn took_place(action: &Action) -> String {
    let set: Vec<String> = action
        .selections
        .iter()
        .map(|s| {
            format!(
                "${} is {}",
                s.name.as_deref().unwrap_or("selection"),
                text(&s.value)
            )
        })
        .collect();
    if set.is_empty() {
        action.action.clone()
    } else {
        set.join(", ")
    }
}

fn numbers(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
}

/// A bound in the units an axis's column holds.
fn bound(scale: Option<&Scale>, kind: AxisBound, v: f64) -> ScalarValue {
    match (kind, scale) {
        (AxisBound::Time { zoned: true }, _) => {
            ScalarValue::TimestampTzMicros((v * 1000.0).round() as i64)
        }
        (AxisBound::Time { zoned: false }, _) | (_, Some(Scale::Time { .. })) => {
            ScalarValue::TimestampMicros((v * 1000.0).round() as i64)
        }
        _ => ScalarValue::Float(v),
    }
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn interval(
    plot: &PlotHandle,
    field: Option<&ChannelField>,
    kind: AxisBound,
    axis: Channel,
    ends: [f64; 2],
) -> Option<SqlPredicate> {
    let scale = plot.scales.get(axis);
    Some(SqlPredicate::Interval {
        column: field?.clause(quote),
        lo: bound(scale, kind, ends[0].min(ends[1])),
        hi: bound(scale, kind, ends[0].max(ends[1])),
        meta: None,
    })
}

/// A brush, click, hover, region or pan on a plot, through the binding the
/// window acts on.
fn gesture(action: &Action, plot: Option<&PlotHandle>) -> Doing {
    let Some(plot) = plot else {
        return Doing::Unable("its plot is not drawn".to_string());
    };
    if matches!(action.action.as_str(), "pan" | "zoom") {
        return navigate(action, plot);
    }
    let answers = |binding: &&GestureBinding| match action.action.as_str() {
        "click" => matches!(
            binding.kind,
            BrushKind::Point | BrushKind::PointX | BrushKind::PointY | BrushKind::Shape
        ),
        "point at" => matches!(binding.kind, BrushKind::Nearest(_)),
        "sweep over" => binding.kind == BrushKind::Region,
        _ => matches!(
            binding.kind,
            BrushKind::IntervalX | BrushKind::IntervalY | BrushKind::IntervalXY
        ),
    };
    let mut answering = plot.gestures.iter().filter(answers).peekable();
    let Some(first) = answering.peek().copied() else {
        return Doing::Unable("no gesture on the plot".to_string());
    };
    let Some(selection) = action.selections.first() else {
        return Doing::Unable("nothing selected".to_string());
    };
    let Some(binding) = answering.find(|b| selection.name.as_deref() == Some(b.selection.as_str()))
    else {
        return Doing::Unable(format!("the plot's gesture writes ${}", first.selection));
    };
    if let Some(pick) = &binding.pick {
        return picked(binding, pick, &selection.value);
    }
    let (needs_x, needs_y) = match binding.kind {
        BrushKind::IntervalX => (true, false),
        BrushKind::IntervalY => (false, true),
        BrushKind::IntervalXY => (true, true),
        _ => (false, false),
    };
    if (needs_x && binding.x_field.is_none()) || (needs_y && binding.y_field.is_none()) {
        return Doing::Unable("the gesture has no column to filter by".to_string());
    }
    match predicate(binding, plot, &selection.value) {
        Some(p) => select(&binding.selection, &binding.contributor, p),
        None => Doing::Unable(format!("a {:?} gesture takes no such value", binding.kind)),
    }
}

/// A click, a hover or a region that picks the element Mosaic picked: the row
/// its mark drew that holds the same values.
fn picked(binding: &GestureBinding, pick: &Pick, value: &Value) -> Doing {
    // A selection holds a list of rows, and the capture picked one. A plain
    // value is held bare.
    let row = value.get(0).unwrap_or(value);
    let wanted: Vec<&Value> = match row.as_array() {
        Some(values) => values.iter().collect(),
        None => vec![row],
    };
    // Read from the mark's own columns, which hold a date as the capture does,
    // where the picked value is the text DuckDB compares with one.
    let columns: Option<Vec<Vec<Value>>> = pick.mark.as_ref().and_then(|mark| {
        let column = |name: &str| mark.rows.column_by_name(name).map(encode::values);
        let fields = pick.source.fields.iter();
        fields.map(|field| column(&field.column)).collect()
    });
    let Some(columns) = columns.filter(|c| c.len() == wanted.len()) else {
        return Doing::Unable("its mark drew no such column".to_string());
    };
    let rows = columns.first().map_or(0, Vec::len);
    let same = |row: &usize| {
        let ours = columns.iter().map(|column| &column[*row]);
        ours.zip(&wanted).all(|(a, b)| same_value(a, b))
    };
    let Some(tuple) = (0..rows).find(same).and_then(|row| pick.row(row)) else {
        return Doing::Unable("no row its mark drew holds the value".to_string());
    };
    if pick.source.to_value {
        let set = Interaction::SetParam {
            name: binding.selection.clone(),
            value: as_value(&tuple),
        };
        return Doing::Apply(vec![set], None);
    }
    select(
        &binding.selection,
        &binding.contributor,
        pick.clause(vec![tuple]),
    )
}

fn select(name: &str, contributor: &ComponentPath, predicate: SqlPredicate) -> Doing {
    let step = Interaction::Select {
        name: name.to_string(),
        contributor: contributor.clone(),
        predicate: predicate.clone(),
    };
    Doing::Apply(vec![step], Some(predicate))
}

fn predicate(binding: &GestureBinding, plot: &PlotHandle, value: &Value) -> Option<SqlPredicate> {
    match binding.kind {
        BrushKind::IntervalX => interval(
            plot,
            binding.x_field.as_ref(),
            binding.x_bound,
            Channel::X,
            numbers(value)?,
        ),
        BrushKind::IntervalY => interval(
            plot,
            binding.y_field.as_ref(),
            binding.y_bound,
            Channel::Y,
            numbers(value)?,
        ),
        BrushKind::IntervalXY => Some(SqlPredicate::And(vec![
            interval(
                plot,
                binding.x_field.as_ref(),
                binding.x_bound,
                Channel::X,
                numbers(value.get(0)?)?,
            )?,
            interval(
                plot,
                binding.y_field.as_ref(),
                binding.y_bound,
                Channel::Y,
                numbers(value.get(1)?)?,
            )?,
        ])),
        _ => None,
    }
}

/// The name a click on a legend chose, which the capture holds inside its
/// row, as the text the legend's row is labelled with.
fn name(value: &Value) -> Option<String> {
    let mut v = value;
    while let Some(inner) = v.get(0) {
        v = inner;
    }
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A pan or a zoom, as the frame it leaves in view.
fn navigate(action: &Action, plot: &PlotHandle) -> Doing {
    if !plot.pan_zoom.is_empty() {
        let mut steps = Vec::new();
        let mut counted = None;
        for selection in &action.selections {
            let Some(name) = selection.name.as_deref() else {
                continue;
            };
            let Some(ends) = numbers(&selection.value) else {
                continue;
            };
            for pz in &plot.pan_zoom {
                if pz.x_selection.as_deref() == Some(name) {
                    if let Some(pred) =
                        interval(plot, pz.x_field.as_ref(), pz.x_bound, Channel::X, ends)
                    {
                        if counted.is_none() {
                            counted = Some(pred.clone());
                        }
                        steps.push(Interaction::Select {
                            name: name.to_string(),
                            contributor: pz.contributor.clone(),
                            predicate: pred,
                        });
                    }
                }
                if pz.y_selection.as_deref() == Some(name) {
                    if let Some(pred) =
                        interval(plot, pz.y_field.as_ref(), pz.y_bound, Channel::Y, ends)
                    {
                        if counted.is_none() {
                            counted = Some(pred.clone());
                        }
                        steps.push(Interaction::Select {
                            name: name.to_string(),
                            contributor: pz.contributor.clone(),
                            predicate: pred,
                        });
                    }
                }
            }
        }
        if !steps.is_empty() {
            return Doing::Apply(steps, counted);
        }
    }
    let mut ends = action.selections.iter().filter_map(|s| numbers(&s.value));
    let axis = |channel: Channel, column: Option<&String>, ends: Option<[f64; 2]>| {
        // The capture holds a time in milliseconds, and an axis in microseconds.
        let [a, b] = ends?.map(|v| match plot.scales.get(channel) {
            Some(Scale::Time { .. }) => v * 1000.0,
            _ => v,
        });
        Some(AxisExtent::new(column?, a.min(b), a.max(b)))
    };
    let x = axis(Channel::X, plot.x_column.as_ref(), ends.next());
    let y = axis(Channel::Y, plot.y_column.as_ref(), ends.next());
    if x.is_none() && y.is_none() {
        return Doing::Unable("the plot does not pan or zoom".to_string());
    }
    let extent = NavigationExtent { x, y };
    Doing::Apply(
        vec![Interaction::Navigate {
            plot: ComponentPath(plot.path.clone()),
            extent,
        }],
        None,
    )
}

/// A click on a row of a legend, or a brush along its ramp, as the window
/// publishes it: under the legend's own name, which spares nothing, so its
/// plot is filtered with the rest.
///
/// The legend is the one the action names: of the legends that read the plot,
/// in the order Mosaic lists them ([`legend_places`]), the one at the action's
/// index, which must show the action's channel.
fn legend(action: &Action, dash: &LiveDashboard, plot: Option<&str>) -> Doing {
    let of_plot: Vec<_> = legend_places(dash.spec())
        .into_iter()
        .filter(|place| plot.is_some() && place.plot_path.as_deref() == plot)
        .collect();
    let Some(place) = action.legend.and_then(|index| of_plot.get(index)) else {
        return Doing::Unable("the plot has no such legend".to_string());
    };
    if let Some(channel) = action.channel.as_deref() {
        if place.channel.wire_name() != channel {
            return Doing::Unable(format!(
                "the legend there shows {}",
                place.channel.wire_name()
            ));
        }
    }
    let acts = dash.legend_acts();
    let Some(act) = acts
        .iter()
        .find(|act| act.binding.legend_path.0 == place.legend_path)
    else {
        return Doing::Unable("the legend selects nothing".to_string());
    };
    let Some(selection) = action.selections.first() else {
        return Doing::Unable("nothing selected".to_string());
    };
    if selection.name.as_deref() != Some(act.binding.selection.as_str()) {
        return Doing::Unable(format!("the legend writes ${}", act.binding.selection));
    }
    let predicate = match action.action.as_str() {
        "click" => name(&selection.value).map(|name| {
            // A time Mosaic holds as milliseconds is the row the window labels
            // with its microseconds. Any other name is published as it reads.
            let value = match (act.bound, name.parse::<i64>()) {
                (AxisBound::Time { .. }, Ok(ms)) => act.name_value(&(ms * 1000).to_string()),
                _ => ScalarValue::Text(name),
            };
            act.names_clause(vec![value])
        }),
        // Mosaic holds a time in milliseconds, and a legend over a column of
        // times is drawn here in microseconds.
        "brush" => numbers(&selection.value).map(|[lo, hi]| {
            let unit = match act.bound {
                AxisBound::Time { .. } => 1000.0,
                AxisBound::Number => 1.0,
            };
            act.span_clause(lo * unit, hi * unit)
        }),
        other => return Doing::Unable(format!("a legend takes no {other}")),
    };
    match predicate {
        Some(p) => select(&act.binding.selection, &act.binding.contributor, p),
        None => Doing::Unable("nothing selected".to_string()),
    }
}

/// A widget, driven through the same `brightfield_model::inputs` models the
/// window draws on the page.
fn input(action: &Action, dash: &LiveDashboard, composed: &Composed) -> Doing {
    let Some(selection) = action.selections.first() else {
        return Doing::Unable("nothing selected".to_string());
    };
    let nodes = collect_input_nodes(dash.spec());
    if let Some((path, inp)) = action.input.and_then(|i| nodes.get(i)) {
        match inp.kind {
            InputKind::Menu => {
                if let Some(mut model) = PageMenuModel::from_input(dash.spec(), path, inp) {
                    if let Err(err) = model.refresh(dash.session()) {
                        return Doing::Unable(format!("menu refresh failed: {err}"));
                    }
                    let sv = json_to_spec_value(&selection.value);
                    let Some(act) = model.choose_value(&sv) else {
                        return Doing::Unable(format!("menu option not found: {sv:?}"));
                    };
                    return input_action_to_doing(act);
                }
            }
            InputKind::Slider => {
                if let Some(mut model) = PageSliderModel::from_input(dash.spec(), path, inp) {
                    if let Err(err) = model.refresh(dash.session()) {
                        return Doing::Unable(format!("slider refresh failed: {err}"));
                    }
                    let value = numbers(&selection.value)
                        .map(|[_, hi]| hi)
                        .or_else(|| selection.value.as_f64());
                    let Some(v) = value else {
                        return Doing::Unable("the slider takes a number".to_string());
                    };
                    if let Some(act) = model.action_for(v) {
                        return input_action_to_doing(act);
                    }
                }
            }
            InputKind::Search => {
                if let Some(model) = PageSearchModel::from_input(dash.spec(), path, inp) {
                    let text = match &selection.value {
                        Value::String(s) => s.clone(),
                        other => text(other),
                    };
                    if let Some(act) = model.action_for_text(&text) {
                        return input_action_to_doing(act);
                    }
                }
            }
            InputKind::Table => {
                if let Some(mut model) = PageTableModel::from_input(dash.spec(), path, inp) {
                    if let Err(err) = model.refresh(dash.session()) {
                        return Doing::Unable(format!("table refresh failed: {err}"));
                    }
                    let Some(act) = model.action_for_row(0) else {
                        return Doing::Unable("table has no row 0 to hover".to_string());
                    };
                    return input_action_to_doing(act);
                }
            }
        }
    }
    let name = selection.name.clone().unwrap_or_default();
    if composed.params.iter().any(|c| c.name == name) {
        let Some(v) = selection.value.as_f64() else {
            return Doing::Unable("the slider takes a number".to_string());
        };
        let set = Interaction::SetParam {
            name,
            value: SpecValue::Float(v),
        };
        return Doing::Apply(vec![set], None);
    }
    if let Some(control) = composed.intervals.iter().find(|c| c.selection == name) {
        let value = numbers(&selection.value)
            .map(|[_, hi]| hi)
            .or_else(|| selection.value.as_f64());
        if let Some(v) = value {
            return Doing::Apply(vec![control.interaction(v)], None);
        }
    }
    Doing::Unable("no control drawn".to_string())
}

fn input_action_to_doing(action: InputAction) -> Doing {
    match action {
        InputAction::SetParam { name, value } => {
            Doing::Apply(vec![Interaction::SetParam { name, value }], None)
        }
        InputAction::Select {
            name,
            contributor,
            predicate,
        } => Doing::Apply(
            vec![Interaction::Select {
                name,
                contributor,
                predicate: predicate.clone(),
            }],
            Some(predicate),
        ),
        InputAction::ClearSelect { name, contributor } => {
            Doing::Apply(vec![Interaction::ClearSelect { name, contributor }], None)
        }
    }
}

fn json_to_spec_value(v: &Value) -> SpecValue {
    match v {
        Value::Null => SpecValue::Null,
        Value::Bool(b) => SpecValue::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SpecValue::Integer(i)
            } else {
                SpecValue::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => SpecValue::String(s.clone()),
        Value::Array(items) => SpecValue::Array(items.iter().map(json_to_spec_value).collect()),
        Value::Object(map) => SpecValue::Object(
            map.iter()
                .map(|(k, val)| (k.clone(), json_to_spec_value(val)))
                .collect(),
        ),
    }
}

/// What puts an interaction back.
fn undone(dash: &LiveDashboard, step: &Interaction) -> Option<Interaction> {
    Some(match step {
        Interaction::Select {
            name, contributor, ..
        } => Interaction::ClearSelect {
            name: name.clone(),
            contributor: contributor.clone(),
        },
        Interaction::SetParam { name, .. } => match dash.spec().params.get(name)? {
            brightfield_spec::ast::ParamNode::Value(value) => Interaction::SetParam {
                name: name.clone(),
                value: value.clone(),
            },
            brightfield_spec::ast::ParamNode::Selection(_) => return None,
        },
        Interaction::Navigate { plot, .. } => Interaction::Navigate {
            plot: plot.clone(),
            extent: NavigationExtent::default(),
        },
        Interaction::ClearSelect { .. } => return None,
    })
}

/// The table one of these marks draws from: the last that reads one for an
/// interactor, which acts on the mark written before it, and else the first. A
/// map's earthquakes are drawn over its land, and a region picks earthquakes.
fn table(dash: &LiveDashboard, marks: &[usize], by_interactor: bool) -> Option<String> {
    let all = collect_marks(dash.spec());
    let mut tables = marks.iter().filter_map(|i| match &all[*i].data {
        Some(MarkData::From { source, .. }) => {
            Some(declared_table(source, &dash.spec().params).to_string())
        }
        _ => None,
    });
    if by_interactor {
        tables.next_back()
    } else {
        tables.next()
    }
}

fn count(dash: &LiveDashboard, table_sql: &str, predicate: &SqlPredicate) -> Result<u64, String> {
    let sql = format!("SELECT count(*) AS n FROM {table_sql} WHERE {predicate}");
    let batches = dash
        .region_reader()?
        .query(&sql)
        .map_err(|e| e.to_string())?;
    let n = batches
        .first()
        .and_then(|b| b.columns().first())
        .map(encode::values);
    n.and_then(|v| v.first().and_then(Value::as_f64))
        .map(|n| n as u64)
        .ok_or_else(|| "no count".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clause the action `action` publishes over `dash`, as SQL, or why it
    /// could not be taken.
    fn published(dash: &LiveDashboard, action: serde_json::Value) -> Result<String, String> {
        let action: Action = serde_json::from_value(action).expect("an action");
        let plots = encode::marks_by_plot(dash.spec());
        let plot = action.plot.and_then(|p| plots.get(p)).map(|x| x.0.as_str());
        match legend(&action, dash, plot) {
            Doing::Apply(steps, _) => match steps.as_slice() {
                [Interaction::Select {
                    name,
                    contributor,
                    predicate,
                }] => Ok(format!("{name} {} {predicate}", contributor.0)),
                other => Err(format!("{other:?}")),
            },
            Doing::Unable(why) => Err(why),
        }
    }

    /// A legend action reaches the legend it names: the plot's, at the index
    /// counted over the legends in the plot's own list and then those that
    /// stand alone, including one that names no selection. A click publishes
    /// the name and a brush the range, each under that legend's own name, and
    /// an action whose channel or selection is another legend's is not taken.
    #[test]
    fn a_legend_action_publishes_for_the_legend_it_names() {
        let yaml = r"
params:
  domain: [foo, bar]
data:
  t:
  - { value: foo, n: 10 }
  - { value: bar, n: 60 }
vconcat:
- plot:
  - { legend: color }
  - { legend: color, as: $names }
  name: first
  colorDomain: $domain
- legend: color
  for: first
  as: $others
- plot:
  - { mark: dot, data: { from: t }, x: n, y: n, opacity: n }
  - { legend: opacity, as: $span }
- plot:
  - { mark: dot, data: { from: t, filterBy: $names }, x: n, y: n }
";
        let mut dash = LiveDashboard::load_str(yaml, None).expect("spec loads");
        dash.present().expect("presents");
        let click = |plot: usize, legend: usize, name: &str| {
            serde_json::json!({
                "plot": plot, "legend": legend, "channel": "color", "action": "click",
                "selections": [{ "name": name, "value": [["foo"]] }],
            })
        };
        assert_eq!(
            published(&dash, click(0, 1, "names")).as_deref(),
            Ok("names root/vconcat[0]/plot[1]#spares=nothing \"value\" = 'foo'")
        );
        assert_eq!(
            published(&dash, click(0, 2, "others")).as_deref(),
            Ok("others root/vconcat[1]#spares=nothing \"value\" = 'foo'")
        );
        // The first legend of the plot names no selection, the third writes
        // another, and the plot has no fourth.
        assert!(published(&dash, click(0, 0, "names")).is_err());
        assert!(published(&dash, click(0, 2, "names")).is_err());
        assert!(published(&dash, click(0, 3, "names")).is_err());
        assert!(published(&dash, click(1, 1, "names")).is_err());

        let brush = |channel: &str| {
            serde_json::json!({
                "plot": 1, "legend": 0, "channel": channel, "action": "brush",
                "selections": [{ "name": "span", "value": [25, 75] }],
            })
        };
        assert_eq!(
            published(&dash, brush("opacity")).as_deref(),
            Ok("span root/vconcat[2]/plot[1]#spares=nothing (\"n\" >= 25 AND \"n\" <= 75)")
        );
        assert!(published(&dash, brush("color")).is_err());
    }

    /// Mosaic smooths a grid after the capture has read its cells, so a slider
    /// on `bandwidth` changes nothing the capture can show. On any other mark a
    /// changed option is a change.
    #[test]
    fn a_grids_smoothing_is_no_change_to_its_cells() {
        let holding = |key: &str, value: i64| {
            let mut mark = Encoded::default();
            mark.constants.insert(key.to_string(), value.into());
            mark
        };
        let grid: Mark =
            serde_json::from_str(r#"{"type":"image","channels":{},"grid":{"bins":[4,4]}}"#)
                .expect("a grid reads");
        let plain: Mark =
            serde_json::from_str(r#"{"type":"dot","channels":{}}"#).expect("a mark reads");
        let same = |key: &str, theirs: &Mark| {
            held(&holding(key, 0), theirs) == held(&holding(key, 5), theirs)
        };
        assert!(same("bandwidth", &grid));
        assert!(!same("pixelSize", &grid));
        assert!(!same("bandwidth", &plain));
    }

    #[test]
    fn interval_action_over_timestamptz_writes_utc_bounds_under_another_zone() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    query: SELECT make_timestamp(1704067200000000 + i * 3600000000) AT TIME ZONE 'UTC' AS at, i AS v FROM range(48) r(i)
hconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: at, y: v }
      - { select: intervalX, as: $brush }
  - plot:
      - { mark: dot, data: { from: t, filterBy: $brush }, x: at, y: v }
"#;
        let mut dash = LiveDashboard::load_str(yaml, None).expect("spec loads");
        dash.coordinator()
            .session_mut()
            .set_time_zone("Australia/Sydney")
            .expect("set Sydney time zone");
        let composed = dash.present().expect("presents");
        let plot0 = &composed.plots[0];
        let binding = &plot0.gestures[0];
        assert_eq!(binding.x_bound, AxisBound::Time { zoned: true });

        let hour_ms = |h: i64| (1_704_067_200_000_i64 + h * 3_600_000) as f64;
        let value = serde_json::json!([hour_ms(10), hour_ms(14)]);
        let pred = predicate(binding, plot0, &value).expect("predicate built");
        assert!(
            matches!(
                pred,
                SqlPredicate::Interval {
                    lo: ScalarValue::TimestampTzMicros(_),
                    hi: ScalarValue::TimestampTzMicros(_),
                    ..
                }
            ),
            "expected TimestampTzMicros, got {pred:?}"
        );

        dash.apply(Interaction::Select {
            name: binding.selection.clone(),
            contributor: binding.contributor.clone(),
            predicate: pred,
        })
        .expect("apply brush");
        let batches = dash
            .coordinator()
            .session_mut()
            .execute_mark(1)
            .expect("filtered mark runs");
        let mut hours: Vec<i64> = batches
            .iter()
            .flat_map(|b| {
                b.column_by_name("v")
                    .unwrap()
                    .as_any()
                    .downcast_ref::<arrow::array::Int64Array>()
                    .unwrap()
                    .values()
                    .iter()
                    .copied()
            })
            .collect();
        hours.sort_unstable();
        assert_eq!(hours, vec![10, 11, 12, 13, 14]);
    }
}
