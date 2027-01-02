//! What a legend that names a selection publishes, and what it reads back.
//!
//! A legend of names is a toggle: a click on a row chooses its name, Shift
//! adds or takes away, and a click on the one name chosen clears
//! ([`entry_click`]). A ramp takes a brush: a drag along it publishes the
//! range of values between the drag's two ends ([`ramp_brush`]), and a click
//! on the ramp off the range clears it ([`ramp_click`]). A stepped legend
//! takes neither.
//!
//! Which names are chosen and which range is brushed are not kept here. They
//! are read from the clause the selection holds ([`LegendHeld::of`]) each time
//! a page is composed, so whatever clears the clause, from the legend or from
//! elsewhere, also undims the legend's rows and takes the brushed range off
//! its ramp.

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_render::scale::RampCurve;
use brightfield_spec::analysis::LegendBinding;
use brightfield_sql::ir::ScalarValue;

use super::LegendSpec;
use crate::chart_item::{snap_to_pixel, Toward};
use crate::pipeline::AxisBound;

/// The opacity a row is drawn at while its legend's selection holds names and
/// the row's is not among them.
pub const UNCHOSEN_OPACITY: f32 = 0.2;

/// How far a press may travel, in points, and still be a click: the slop a
/// click on a mark is given.
pub const CLICK_SLOP: f32 = 3.0;

/// What a legend's selection holds of the legend's own column.
#[derive(Clone, Debug, PartialEq)]
pub enum LegendHeld {
    /// The names chosen, as the clause holds them.
    Names(Vec<ScalarValue>),
    /// The range brushed, low end first.
    Span(f64, f64),
}

impl LegendHeld {
    /// What `clause` holds of `column`, the legend's column as a clause spells
    /// it: the names of a membership test on that column, or the two ends of
    /// a range on it. `None` for a clause on another column or of another
    /// shape, which is not one a legend's rows can be read from.
    #[must_use]
    pub fn of(column: &str, clause: &SqlPredicate) -> Option<Self> {
        match clause {
            SqlPredicate::Point {
                column: on, values, ..
            } if on == column && !values.is_empty() => Some(Self::Names(values.clone())),
            SqlPredicate::Interval {
                column: on, lo, hi, ..
            } if on == column => Some(Self::Span(number(lo)?, number(hi)?)),
            _ => None,
        }
    }

    /// Whether the row labelled `label` is chosen. A brushed range chooses no
    /// row by name.
    #[must_use]
    pub fn holds(&self, label: &str) -> bool {
        match self {
            Self::Names(values) => values.iter().any(|value| value_text(value) == label),
            Self::Span(..) => false,
        }
    }
}

/// Which of the rows labelled `labels` are drawn dimmed under `held`: those
/// not chosen, while names are held. None is dimmed with nothing held, or with
/// a brushed range held.
#[must_use]
pub fn dimmed(labels: &[&str], held: Option<&LegendHeld>) -> Vec<bool> {
    labels
        .iter()
        .map(|label| matches!(held, Some(names @ LegendHeld::Names(_)) if !names.holds(label)))
        .collect()
}

/// A number a clause holds, as a number.
fn number(value: &ScalarValue) -> Option<f64> {
    match value {
        ScalarValue::Float(f) => Some(*f),
        ScalarValue::Int(i) => Some(*i as f64),
        ScalarValue::RawNumber(text) => text.parse().ok(),
        // A time's microseconds, the unit a ramp over a column of times is
        // drawn in.
        ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us) => Some(*us as f64),
        _ => None,
    }
}

/// A value a clause holds, as the text a legend's row is labelled with.
#[must_use]
pub fn value_text(value: &ScalarValue) -> String {
    match value {
        ScalarValue::Text(text) | ScalarValue::RawNumber(text) => text.clone(),
        ScalarValue::Float(f) => f.to_string(),
        ScalarValue::Int(i) => i.to_string(),
        ScalarValue::Bool(b) => b.to_string(),
        ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us) => us.to_string(),
    }
}

/// A legend that publishes: its binding to a selection, and what that
/// selection holds of the legend's column on the page it was composed with.
#[derive(Clone, Debug, PartialEq)]
pub struct LegendAct {
    /// The binding.
    pub binding: LegendBinding,
    /// What the selection holds of the legend's column: the legend's own
    /// clause, or under a selection that keeps one clause whichever stands.
    pub held: Option<LegendHeld>,
    /// How the legend's column writes a value: as a number, or as a time
    /// whose legend is drawn in microseconds.
    pub bound: AxisBound,
}

impl LegendAct {
    /// The act of `binding`, with `standing` the clause its clicks add to or
    /// take from and `bound` how its column writes a value.
    #[must_use]
    pub fn new(binding: LegendBinding, standing: Option<&SqlPredicate>, bound: AxisBound) -> Self {
        let column = crate::sql_ident::quote(&binding.column);
        Self {
            held: standing.and_then(|clause| LegendHeld::of(&column, clause)),
            binding,
            bound,
        }
    }

    /// `v`, a value a ramp reads, as the legend's column holds it: a number,
    /// or the time that many microseconds stand for.
    fn bound_value(&self, v: f64) -> ScalarValue {
        match self.bound {
            AxisBound::Number => ScalarValue::Float(v),
            AxisBound::Time { zoned: false } => ScalarValue::TimestampMicros(v.round() as i64),
            AxisBound::Time { zoned: true } => ScalarValue::TimestampTzMicros(v.round() as i64),
        }
    }

    /// The row labelled `label` as the legend's column holds it. A column of
    /// times labels a row with its microseconds, which are published as that
    /// time. Any other label is published as text, which DuckDB reads as the
    /// column's own type.
    #[must_use]
    pub fn name_value(&self, label: &str) -> ScalarValue {
        match (self.bound, label.parse::<i64>()) {
            (AxisBound::Time { zoned: false }, Ok(us)) => ScalarValue::TimestampMicros(us),
            (AxisBound::Time { zoned: true }, Ok(us)) => ScalarValue::TimestampTzMicros(us),
            _ => ScalarValue::Text(label.to_string()),
        }
    }

    /// The legend's column as a clause spells it.
    #[must_use]
    pub fn column(&self) -> String {
        crate::sql_ident::quote(&self.binding.column)
    }

    fn select(&self, predicate: SqlPredicate) -> Interaction {
        Interaction::Select {
            name: self.binding.selection.clone(),
            contributor: self.binding.contributor.clone(),
            predicate,
        }
    }

    fn clear(&self) -> Interaction {
        Interaction::ClearSelect {
            name: self.binding.selection.clone(),
            contributor: self.binding.contributor.clone(),
        }
    }

    /// The clause that keeps the rows whose column is one of `values`.
    #[must_use]
    pub fn names_clause(&self, values: Vec<ScalarValue>) -> SqlPredicate {
        SqlPredicate::Point {
            column: self.column(),
            values,
            meta: None,
        }
    }

    /// The clause that keeps the rows whose column is from `lo` to `hi`.
    #[must_use]
    pub fn span_clause(&self, lo: f64, hi: f64) -> SqlPredicate {
        SqlPredicate::Interval {
            column: self.column(),
            lo: self.bound_value(lo.min(hi)),
            hi: self.bound_value(lo.max(hi)),
            meta: None,
        }
    }

    /// What publishing the names `values` is, under the legend's own name.
    #[must_use]
    pub fn choose(&self, values: Vec<ScalarValue>) -> Interaction {
        self.select(self.names_clause(values))
    }

    /// What publishing the range from `lo` to `hi` is, under the legend's own
    /// name.
    #[must_use]
    pub fn brush(&self, lo: f64, hi: f64) -> Interaction {
        self.select(self.span_clause(lo, hi))
    }
}

/// What a click on the row labelled `label` publishes. `adding` is whether
/// Shift or Command was held. The names left chosen are
/// [`brightfield_model::toggle::after_click`]'s, and a click that leaves no
/// name chosen clears the clause that stands
/// (`a_click_chooses_one_name_shift_adds_and_a_click_on_the_only_one_clears`).
///
/// The name is compared as text. DuckDB reads quoted text as the column's own
/// type, so a column of numbers is matched by the label its row wears. A name
/// already held keeps the value the clause holds it as.
#[must_use]
pub fn entry_click(act: &LegendAct, label: &str, adding: bool) -> Option<Interaction> {
    let chosen = match &act.held {
        Some(LegendHeld::Names(values)) => values.clone(),
        _ => Vec::new(),
    };
    let hit = chosen
        .iter()
        .find(|value| value_text(value) == label)
        .cloned()
        .unwrap_or_else(|| act.name_value(label));
    match brightfield_model::toggle::after_click(&chosen, Some(&hit), adding) {
        Some(values) => Some(act.choose(values)),
        None => act.held.is_some().then(|| act.clear()),
    }
}

/// How a ramp's length stands for its values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RampScale {
    /// Evenly, from the low end to the high.
    Linear {
        /// The low end.
        min: f64,
        /// The high end.
        max: f64,
    },
    /// Evenly along the logarithm.
    Log {
        /// The low end, above zero.
        min: f64,
        /// The high end.
        max: f64,
    },
    /// Evenly from the low end to the pivot at the ramp's middle, and evenly
    /// from there to the high end.
    Diverging {
        /// The low end.
        min: f64,
        /// The value at the ramp's middle.
        pivot: f64,
        /// The high end.
        max: f64,
    },
    /// As the plot's own settings bend it.
    Curved(RampCurve),
}

impl RampScale {
    /// The scale of the ramp `legend` draws, or `None` for a legend that is a
    /// list or steps, which no brush reads.
    #[must_use]
    pub fn of(legend: &LegendSpec) -> Option<Self> {
        match legend {
            LegendSpec::Sequential { min, max, .. } => Some(Self::Linear {
                min: *min,
                max: *max,
            }),
            LegendSpec::Log { min, max, .. } if *min > 0.0 && *max > 0.0 => Some(Self::Log {
                min: *min,
                max: *max,
            }),
            LegendSpec::Diverging {
                min, max, pivot, ..
            } => Some(Self::Diverging {
                min: *min,
                pivot: *pivot,
                max: *max,
            }),
            LegendSpec::Curved { curve, .. } => Some(Self::Curved(*curve)),
            LegendSpec::Log { .. }
            | LegendSpec::Categorical { .. }
            | LegendSpec::Symbols { .. }
            | LegendSpec::Steps { .. } => None,
        }
    }

    /// The value `fraction` of the way along the ramp from its low end. At
    /// either end it is that end as the scale holds it, and not the sum that
    /// reaches it, which can round a hair short.
    #[must_use]
    pub fn value_at(&self, fraction: f64) -> f64 {
        let t = fraction.clamp(0.0, 1.0);
        let (Self::Linear { min, max }
        | Self::Log { min, max }
        | Self::Diverging { min, max, .. }
        | Self::Curved(RampCurve { min, max, .. })) = *self;
        if t <= 0.0 {
            return min;
        }
        if t >= 1.0 {
            return max;
        }
        match *self {
            Self::Curved(curve) => curve.value_at(t),
            Self::Linear { min, max } => min + t * (max - min),
            Self::Log { min, max } => (min.ln() + t * (max.ln() - min.ln())).exp(),
            Self::Diverging { min, pivot, max } => {
                if t < 0.5 {
                    min + 2.0 * t * (pivot - min)
                } else {
                    pivot + (2.0 * t - 1.0) * (max - pivot)
                }
            }
        }
    }

    /// How far along the ramp from its low end `value` stands, from 0 to 1.
    #[must_use]
    pub fn fraction_of(&self, value: f64) -> f64 {
        let part = |v: f64, lo: f64, hi: f64| {
            if (hi - lo).abs() > f64::EPSILON {
                (v - lo) / (hi - lo)
            } else {
                0.0
            }
        };
        let t = match *self {
            Self::Curved(curve) => curve.fraction(value),
            Self::Linear { min, max } => part(value, min, max),
            Self::Log { min, max } if value > 0.0 => part(value.ln(), min.ln(), max.ln()),
            Self::Log { .. } => 0.0,
            Self::Diverging { min, pivot, max } => {
                if value < pivot {
                    0.5 * part(value, min, pivot)
                } else {
                    0.5 + 0.5 * part(value, pivot, max)
                }
            }
        };
        t.clamp(0.0, 1.0)
    }
}

/// How far along `ramp` from its low end `at` stands, from 0 to 1: left to
/// right on a ramp that runs along the page, and foot to top on one that
/// stands. A point past either end is at that end.
#[must_use]
pub fn ramp_fraction(ramp: egui::Rect, horizontal: bool, at: egui::Pos2) -> f64 {
    let t = if horizontal {
        (at.x - ramp.left()) / ramp.width().max(f32::EPSILON)
    } else {
        (ramp.bottom() - at.y) / ramp.height().max(f32::EPSILON)
    };
    f64::from(t.clamp(0.0, 1.0))
}

/// The part of `ramp` between the fractions `from` and `to` of its length.
#[must_use]
pub fn ramp_span(ramp: egui::Rect, horizontal: bool, from: f64, to: f64) -> egui::Rect {
    let (lo, hi) = (from.min(to) as f32, from.max(to) as f32);
    if horizontal {
        egui::Rect::from_min_max(
            egui::pos2(ramp.left() + lo * ramp.width(), ramp.top()),
            egui::pos2(ramp.left() + hi * ramp.width(), ramp.bottom()),
        )
    } else {
        egui::Rect::from_min_max(
            egui::pos2(ramp.left(), ramp.bottom() - hi * ramp.height()),
            egui::pos2(ramp.right(), ramp.bottom() - lo * ramp.height()),
        )
    }
}

/// A ramp as it was drawn: where it is, which way it runs, and its scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RampDrawn {
    /// The whole ramp's rect, whatever part of it a pane shows.
    pub rect: egui::Rect,
    /// Whether it runs along the page.
    pub horizontal: bool,
    /// How its length stands for its values.
    pub scale: RampScale,
}

impl RampDrawn {
    /// The length of the ramp, in points.
    fn length(&self) -> f32 {
        if self.horizontal {
            self.rect.width()
        } else {
            self.rect.height()
        }
    }

    /// The value at the fraction `t` of the ramp's length, cut to the digits
    /// a point of the ramp can tell apart, so the clause reads as the hand
    /// placed it. `toward` is which way the cut goes.
    fn value_at(&self, t: f64, toward: Toward) -> f64 {
        let step = 1.0 / f64::from(self.length().max(1.0));
        let value = self.scale.value_at(t);
        let (before, after) = (
            self.scale.value_at((t - step / 2.0).max(0.0)),
            self.scale.value_at((t + step / 2.0).min(1.0)),
        );
        snap_to_pixel(value, (after - before).abs(), toward)
    }

    /// The part of the ramp the range from `lo` to `hi` covers.
    #[must_use]
    pub fn span_rect(&self, lo: f64, hi: f64) -> egui::Rect {
        ramp_span(
            self.rect,
            self.horizontal,
            self.scale.fraction_of(lo),
            self.scale.fraction_of(hi),
        )
    }
}

/// What a drag along a ramp from `from` to `to` publishes: the range between
/// the values under its two ends. Each end is cut outward, the low one down
/// and the high one up, and an end of the range at an end of the ramp is no
/// tighter than the ramp's own end, so a drag over the whole ramp keeps the
/// rows at the ramp's two ends
/// (`a_drag_over_the_whole_ramp_keeps_the_values_at_its_ends`). `None` for a
/// drag whose two ends are at one place along the ramp, which covers no range.
#[must_use]
pub fn ramp_brush(
    act: &LegendAct,
    ramp: &RampDrawn,
    from: egui::Pos2,
    to: egui::Pos2,
) -> Option<Interaction> {
    let (a, b) = (
        ramp_fraction(ramp.rect, ramp.horizontal, from),
        ramp_fraction(ramp.rect, ramp.horizontal, to),
    );
    if a == b {
        return None;
    }
    let (low, high) = (a.min(b), a.max(b));
    let mut lo = ramp.value_at(low, Toward::Down);
    let mut hi = ramp.value_at(high, Toward::Up);
    // The cut keeps a value a hair off a digit on that digit, which at the
    // ramp's own end could leave the end's row out.
    if low <= 0.0 {
        lo = lo.min(ramp.scale.value_at(0.0));
    }
    if high >= 1.0 {
        hi = hi.max(ramp.scale.value_at(1.0));
    }
    (lo.is_finite() && hi.is_finite() && lo < hi).then(|| act.brush(lo, hi))
}

/// What a click on a ramp at `at` publishes: a click off the brushed range
/// clears it. A click on the range, and one on a ramp with no range, publish
/// nothing.
#[must_use]
pub fn ramp_click(act: &LegendAct, ramp: &RampDrawn, at: egui::Pos2) -> Option<Interaction> {
    let Some(LegendHeld::Span(lo, hi)) = act.held else {
        return None;
    };
    let span = ramp.span_rect(lo, hi);
    let on_span = if ramp.horizontal {
        (span.left()..=span.right()).contains(&at.x)
    } else {
        (span.top()..=span.bottom()).contains(&at.y)
    };
    (!on_span).then(|| act.clear())
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::analysis::ComponentPath;
    use brightfield_spec::vocab::LegendChannel;

    fn act(column: &str, standing: Option<&SqlPredicate>) -> LegendAct {
        LegendAct::new(
            LegendBinding {
                legend_path: ComponentPath("root/plot[1]".to_string()),
                plot_path: ComponentPath("root".to_string()),
                channel: LegendChannel::Color,
                selection: "pick".to_string(),
                column: column.to_string(),
                contributor: ComponentPath("root/plot[1]#all".to_string()),
            },
            standing,
            AxisBound::Number,
        )
    }

    fn text(name: &str) -> ScalarValue {
        ScalarValue::Text(name.to_string())
    }

    fn published(interaction: Option<Interaction>) -> Option<String> {
        match interaction? {
            Interaction::Select { predicate, .. } => Some(predicate.to_string()),
            Interaction::ClearSelect { .. } => Some("clear".to_string()),
            _ => None,
        }
    }

    #[test]
    fn the_rows_not_chosen_dim_while_names_are_held_and_none_otherwise() {
        let labels = ["a", "b", "c"];
        assert_eq!(dimmed(&labels, None), [false, false, false]);
        let held = LegendHeld::Names(vec![text("b"), ScalarValue::Int(7)]);
        assert_eq!(dimmed(&labels, Some(&held)), [true, false, true]);
        // A number a clause holds is the row its text labels.
        assert_eq!(dimmed(&["7", "8"], Some(&held)), [false, true]);
        // A brushed range dims no row.
        assert_eq!(
            dimmed(&labels, Some(&LegendHeld::Span(1.0, 2.0))),
            [false, false, false]
        );
    }

    #[test]
    fn what_is_held_is_read_from_a_clause_on_the_legends_own_column() {
        let names = SqlPredicate::Point {
            column: "\"kind\"".to_string(),
            values: vec![text("a")],
            meta: None,
        };
        assert_eq!(
            LegendHeld::of("\"kind\"", &names),
            Some(LegendHeld::Names(vec![text("a")]))
        );
        assert_eq!(LegendHeld::of("\"other\"", &names), None);
        let span = SqlPredicate::Interval {
            column: "\"v\"".to_string(),
            lo: ScalarValue::Float(2.5),
            hi: ScalarValue::Int(9),
            meta: None,
        };
        assert_eq!(
            LegendHeld::of("\"v\"", &span),
            Some(LegendHeld::Span(2.5, 9.0))
        );
        assert_eq!(LegendHeld::of("\"kind\"", &span), None);
        assert_eq!(
            LegendHeld::of("\"kind\"", &SqlPredicate::Expr("x".into())),
            None
        );
    }

    #[test]
    fn a_click_chooses_one_name_shift_adds_and_a_click_on_the_only_one_clears() {
        let none = act("kind", None);
        assert_eq!(
            published(entry_click(&none, "a", false)).as_deref(),
            Some("\"kind\" = 'a'")
        );
        let a = none.names_clause(vec![text("a")]);
        let held = act("kind", Some(&a));
        assert_eq!(
            published(entry_click(&held, "b", true)).as_deref(),
            Some("(\"kind\" = 'a' OR \"kind\" = 'b')")
        );
        assert_eq!(
            published(entry_click(&held, "b", false)).as_deref(),
            Some("\"kind\" = 'b'")
        );
        assert_eq!(
            published(entry_click(&held, "a", false)).as_deref(),
            Some("clear")
        );
        assert_eq!(
            published(entry_click(&held, "a", true)).as_deref(),
            Some("clear")
        );
        // A name another interaction chose as a number is taken away as that
        // number, and not added again as text.
        let seven = SqlPredicate::Point {
            column: "\"kind\"".to_string(),
            values: vec![ScalarValue::Int(7), ScalarValue::Int(8)],
            meta: None,
        };
        assert_eq!(
            published(entry_click(&act("kind", Some(&seven)), "7", true)).as_deref(),
            Some("\"kind\" = 8")
        );
    }

    #[test]
    fn a_ramp_inverts_a_fraction_of_its_length_linear_log_and_about_a_pivot() {
        let linear = RampScale::Linear {
            min: 0.0,
            max: 100.0,
        };
        assert_eq!(linear.value_at(0.25), 25.0);
        assert_eq!(linear.fraction_of(75.0), 0.75);
        let log = RampScale::Log {
            min: 1.0,
            max: 100.0,
        };
        assert!((log.value_at(0.5) - 10.0).abs() < 1e-9);
        assert!((log.value_at(0.25) - 10f64.sqrt()).abs() < 1e-9);
        assert!((log.fraction_of(10.0) - 0.5).abs() < 1e-12);
        assert_eq!(log.fraction_of(-1.0), 0.0);
        // The pivot is at the middle whatever the two ends are.
        let diverging = RampScale::Diverging {
            min: -100.0,
            pivot: 20.0,
            max: 60.0,
        };
        assert_eq!(diverging.value_at(0.5), 20.0);
        assert_eq!(diverging.value_at(0.25), -40.0);
        assert_eq!(diverging.value_at(0.75), 40.0);
        assert_eq!(diverging.fraction_of(-40.0), 0.25);
        assert_eq!(diverging.fraction_of(40.0), 0.75);
        // Past an end is that end.
        assert_eq!(linear.value_at(1.5), 100.0);
        assert_eq!(linear.fraction_of(-5.0), 0.0);
    }

    #[test]
    fn a_ramp_reads_left_to_right_along_the_page_and_foot_to_top_standing() {
        let along = egui::Rect::from_min_size(egui::pos2(10.0, 50.0), egui::vec2(200.0, 12.0));
        assert_eq!(ramp_fraction(along, true, egui::pos2(60.0, 55.0)), 0.25);
        assert_eq!(ramp_fraction(along, true, egui::pos2(0.0, 55.0)), 0.0);
        let standing = egui::Rect::from_min_size(egui::pos2(10.0, 50.0), egui::vec2(12.0, 100.0));
        assert_eq!(
            ramp_fraction(standing, false, egui::pos2(15.0, 125.0)),
            0.25
        );
        assert_eq!(ramp_fraction(standing, false, egui::pos2(15.0, 20.0)), 1.0);
        assert_eq!(
            ramp_span(standing, false, 0.25, 0.75),
            egui::Rect::from_min_max(egui::pos2(10.0, 75.0), egui::pos2(22.0, 125.0))
        );
        assert_eq!(
            ramp_span(along, true, 0.75, 0.25),
            egui::Rect::from_min_max(egui::pos2(60.0, 50.0), egui::pos2(160.0, 62.0))
        );
    }

    #[test]
    fn a_drag_along_a_ramp_publishes_the_range_and_a_click_off_it_clears() {
        let ramp = RampDrawn {
            rect: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 12.0)),
            horizontal: true,
            scale: RampScale::Linear {
                min: 0.0,
                max: 100.0,
            },
        };
        let none = act("v", None);
        // Right to left is the same range.
        let drag = ramp_brush(&none, &ramp, egui::pos2(150.0, 5.0), egui::pos2(50.0, 5.0));
        assert_eq!(
            published(drag).as_deref(),
            Some("(\"v\" >= 25 AND \"v\" <= 75)")
        );
        assert_eq!(
            ramp_brush(&none, &ramp, egui::pos2(50.0, 5.0), egui::pos2(50.0, 9.0)),
            None
        );
        // No range, no clear.
        assert_eq!(ramp_click(&none, &ramp, egui::pos2(10.0, 5.0)), None);
        let span = none.span_clause(25.0, 75.0);
        let held = act("v", Some(&span));
        assert_eq!(ramp_click(&held, &ramp, egui::pos2(100.0, 5.0)), None);
        assert_eq!(
            published(ramp_click(&held, &ramp, egui::pos2(10.0, 5.0))).as_deref(),
            Some("clear")
        );
        // A log ramp's range is between the values under the drag's ends.
        let log = RampDrawn {
            scale: RampScale::Log {
                min: 1.0,
                max: 100.0,
            },
            ..ramp
        };
        let Some(Interaction::Select {
            predicate: SqlPredicate::Interval { lo, hi, .. },
            ..
        }) = ramp_brush(&none, &log, egui::pos2(50.0, 5.0), egui::pos2(150.0, 5.0))
        else {
            panic!("a range");
        };
        let (lo, hi) = (number(&lo).unwrap(), number(&hi).unwrap());
        assert!(
            (lo - 3.16).abs() < 0.05 && (hi - 31.6).abs() < 0.5,
            "{lo} {hi}"
        );
    }

    /// Each end of a brushed range is cut away from the range, so a drag from
    /// one end of the ramp to the other, or past both, keeps the lowest value
    /// and the highest the ramp was drawn over.
    #[test]
    fn a_drag_over_the_whole_ramp_keeps_the_values_at_its_ends() {
        let ramp = RampDrawn {
            rect: egui::Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(120.0, 12.0)),
            horizontal: true,
            scale: RampScale::Linear {
                min: 2.117,
                max: 7.834,
            },
        };
        for (from, to) in [(10.0, 130.0), (130.0, 10.0), (-40.0, 400.0)] {
            let Some(Interaction::Select {
                predicate: SqlPredicate::Interval { lo, hi, .. },
                ..
            }) = ramp_brush(
                &act("v", None),
                &ramp,
                egui::pos2(from, 5.0),
                egui::pos2(to, 5.0),
            )
            else {
                panic!("a range");
            };
            let (lo, hi) = (number(&lo).unwrap(), number(&hi).unwrap());
            assert!(lo <= 2.117 && hi >= 7.834, "{lo} {hi}");
            // By less than a point of the ramp.
            assert!(2.117 - lo < 0.05 && hi - 7.834 < 0.05, "{lo} {hi}");
        }
        // An end a hair off a digit is kept as it is, and not cut to the digit.
        let sum = RampDrawn {
            scale: RampScale::Linear {
                min: 0.0,
                max: 0.1 + 0.2,
            },
            ..ramp
        };
        let Some(Interaction::Select {
            predicate: SqlPredicate::Interval { hi, .. },
            ..
        }) = ramp_brush(
            &act("v", None),
            &sum,
            egui::pos2(10.0, 5.0),
            egui::pos2(130.0, 5.0),
        )
        else {
            panic!("a range");
        };
        assert!(number(&hi).unwrap() >= 0.1 + 0.2, "{hi:?}");
        // An end one step of the float past a digit, on each kind of ramp.
        let past_one = 1.0 + f64::EPSILON;
        for scale in [
            RampScale::Linear {
                min: -1.0,
                max: past_one,
            },
            RampScale::Diverging {
                min: -1.0,
                pivot: 0.25,
                max: past_one,
            },
            RampScale::Log {
                min: 0.001,
                max: past_one,
            },
        ] {
            assert_eq!(scale.value_at(1.0), past_one, "{scale:?}");
            let ends = RampDrawn { scale, ..ramp };
            let Some(Interaction::Select {
                predicate: SqlPredicate::Interval { lo, hi, .. },
                ..
            }) = ramp_brush(
                &act("v", None),
                &ends,
                egui::pos2(0.0, 5.0),
                egui::pos2(200.0, 5.0),
            )
            else {
                panic!("a range");
            };
            assert!(number(&hi).unwrap() >= past_one, "{scale:?} {hi:?}");
            assert!(
                number(&lo).unwrap() <= scale.value_at(0.0),
                "{scale:?} {lo:?}"
            );
        }
        // A drag whose two ends are at one place covers no range, on a digit
        // or off one.
        for x in [10.0, 61.0, 130.0, 400.0] {
            let drag = ramp_brush(
                &act("v", None),
                &ramp,
                egui::pos2(x, 2.0),
                egui::pos2(x, 9.0),
            );
            assert_eq!(drag, None, "{x}");
        }
        let past = ramp_brush(
            &act("v", None),
            &ramp,
            egui::pos2(130.0, 5.0),
            egui::pos2(300.0, 5.0),
        );
        assert_eq!(past, None);
    }

    /// A legend over a column of times is drawn in microseconds, and what it
    /// publishes is a time: a range's two ends, and a row's label. The range
    /// is read back from the clause as the microseconds it was drawn in.
    #[test]
    fn a_legend_over_a_column_of_times_publishes_times() {
        let instant = |zoned: bool, micros: i64| {
            let naive = format!("make_timestamp({micros})");
            if zoned {
                format!("CAST({naive}::VARCHAR || '+00' AS TIMESTAMPTZ)")
            } else {
                naive
            }
        };
        for zoned in [false, true] {
            let mut on = act("day", None);
            on.bound = AxisBound::Time { zoned };
            let span = on.span_clause(1_000_000.0, 2_000_000.4);
            let text = span.to_string();
            assert_eq!(
                text,
                format!(
                    "(\"day\" >= {} AND \"day\" <= {})",
                    instant(zoned, 1_000_000),
                    instant(zoned, 2_000_000)
                )
            );
            assert_eq!(
                LegendHeld::of("\"day\"", &span),
                Some(LegendHeld::Span(1_000_000.0, 2_000_000.0))
            );
            // A row labelled with its microseconds is that time, chosen and
            // then found again as chosen.
            let chosen = entry_click(&on, "1000000", false);
            let Some(Interaction::Select { predicate, .. }) = &chosen else {
                panic!("a choice");
            };
            assert!(
                predicate.to_string().contains("make_timestamp(1000000)"),
                "{predicate}"
            );
            let mut held = act("day", Some(predicate));
            held.bound = AxisBound::Time { zoned };
            assert_eq!(
                dimmed(&["1000000", "2000000"], held.held.as_ref()),
                [false, true]
            );
            assert_eq!(
                published(entry_click(&held, "1000000", false)).as_deref(),
                Some("clear")
            );
            // A label that is no count of microseconds is published as text.
            assert_eq!(on.name_value("north"), text_value("north"));
        }
        // A column of numbers publishes a row's label as text, digits or not.
        assert_eq!(act("year", None).name_value("2024"), text_value("2024"));
    }

    fn text_value(name: &str) -> ScalarValue {
        ScalarValue::Text(name.to_string())
    }
}
