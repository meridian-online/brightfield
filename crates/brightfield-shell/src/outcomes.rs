//! **What a part of a chart could become**: the list the Inspector's Change
//! section draws for the part that was clicked, as data.
//!
//! An [`Outcome`] is one thing the analyst may want, in their words: `Biggest
//! first`, `Start at zero`, `Put the legend below`. It says what it writes as a
//! [`Change`], and most changes are the shelf's own: a settings row, a mark or
//! a column. So there is one way to write each edit, and what is offered here
//! follows the reasons the shelf's rows already carry. Three have no row on the
//! shelf and are written here: the order of the bars, turning them on their
//! side, and a target line.
//!
//! [`outcomes`] reads the spec, the profile of the chart's table and the shelf's
//! rows, which the window already holds, so opening the section waits on no
//! query.

use brightfield_engine::ColumnProfile;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{
    Component, Mark, MarkData, PlotNode, Spec, SpecValue, ValueOrParamRef,
};
use brightfield_spec::edit::{self, plot_at_path, ChartEdit};
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::channel::ShelfChannel;

use crate::shelf::{
    Binding, ChannelSettings, Ends, Number, RowEdit, SettingRow, SettingValue, ShelfChannels,
    FORMAT_ROW, GRID_ROW, LEGEND_ROW, OFF, OPACITY_ROW, RANGE_ROW, REVERSE_ROW, SCALE_ROW,
    SCHEME_ROW, SIZE_ROW, SUMMARY_ROW, TICKS_ROW, TITLE_ROW, ZERO_ROW,
};
use crate::shelf_edit::{self, ShelfRefusal};

/// A part of a chart that can be clicked and changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// The bars, dots or lines.
    Marks,
    /// The x axis: its title, labels and line.
    X,
    /// The y axis: its title, labels and line.
    Y,
    /// The colour legend.
    Legend,
    /// The chart's title.
    Title,
    /// The space no mark is drawn in.
    Space,
}

impl Part {
    /// Each part, in the order a key steps through them.
    pub const ALL: [Self; 6] = [
        Self::Marks,
        Self::X,
        Self::Y,
        Self::Legend,
        Self::Title,
        Self::Space,
    ];

    /// What the section calls the part.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Marks => "The marks",
            Self::X => "The x axis",
            Self::Y => "The y axis",
            Self::Legend => "The legend",
            Self::Title => "The title",
            Self::Space => "The whole chart",
        }
    }
}

/// What an outcome writes.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A settings row of the shelf.
    Row(RowEdit),
    /// Another mark for the layer.
    Mark(MarkKind),
    /// A column on a channel.
    Column {
        /// The channel.
        channel: ShelfChannel,
        /// The column.
        column: String,
    },
    /// Edits no row of the shelf writes, in the order they are applied.
    Edits(Vec<ChartEdit>),
}

/// What an outcome needs typed before it can be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Words, such as a title.
    Words,
    /// One number.
    Number,
    /// The two ends of an axis, as `0 to 100`.
    Ends,
}

impl Ask {
    /// The hint an empty field shows.
    #[must_use]
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Words => "Type a title",
            Self::Number => "Type a number",
            Self::Ends => "0 to 100",
        }
    }
}

/// Where a typed value goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Typed {
    AxisTitle(ShelfChannel),
    AxisEnds(ShelfChannel),
    ChartTitle,
    Target(ShelfChannel),
}

/// What an outcome does once it is picked.
#[derive(Clone, Debug, PartialEq)]
enum Does {
    Writes(Change),
    Asks(Ask, Typed),
}

/// One thing a part of the chart could become.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    /// A name that stays the same from frame to frame: `sort-biggest`.
    pub id: String,
    /// What it does, in the analyst's words.
    pub label: String,
    /// Other words someone may search for, Mosaic's own names among them.
    pub words: String,
    does: Does,
}

impl Outcome {
    fn writes(id: &str, label: &str, words: &str, change: Change) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            words: words.to_string(),
            does: Does::Writes(change),
        }
    }

    fn asks(id: &str, label: &str, words: &str, ask: Ask, typed: Typed) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            words: words.to_string(),
            does: Does::Asks(ask, typed),
        }
    }

    /// What must be typed before this can be written, if anything.
    #[must_use]
    pub const fn ask(&self) -> Option<Ask> {
        match &self.does {
            Does::Writes(_) => None,
            Does::Asks(ask, _) => Some(*ask),
        }
    }

    /// The change this writes as it stands, or `None` for one that needs a
    /// value first ([`Self::answered`]).
    #[must_use]
    pub const fn change(&self) -> Option<&Change> {
        match &self.does {
            Does::Writes(change) => Some(change),
            Does::Asks(..) => None,
        }
    }

    /// The change `text` makes of an outcome that asks for a value.
    ///
    /// # Errors
    ///
    /// A sentence saying what to type, for text that is not the kind asked for.
    pub fn answered(&self, facts: &Facts<'_>, text: &str) -> Result<Change, String> {
        let Does::Asks(_, typed) = &self.does else {
            return Err("This needs no value.".to_string());
        };
        let text = text.trim();
        match *typed {
            Typed::AxisTitle(channel) => Ok(row(
                channel,
                TITLE_ROW,
                SettingValue::Text(needed_words(text)?),
            )),
            Typed::ChartTitle => Ok(Change::Edits(vec![ChartEdit::SetPlotAttribute {
                plot: facts.path.clone(),
                key: "title".to_string(),
                value: SpecValue::String(needed_words(text)?),
            }])),
            Typed::AxisEnds(channel) => {
                let ends = ends_of(text)?;
                let log = facts
                    .row(channel, RANGE_ROW)
                    .and_then(|r| r.range.as_ref())
                    .is_some_and(|range| range.log);
                if log && brightfield_render::scale::log_ends_refused(ends.lo) {
                    return Err(crate::shelf::log_refusal(ends.lo));
                }
                Ok(row(channel, RANGE_ROW, SettingValue::Ends(ends)))
            }
            Typed::Target(channel) => {
                let at = number_of(text)?;
                let log = facts
                    .row(channel, RANGE_ROW)
                    .and_then(|r| r.range.as_ref())
                    .is_some_and(|range| range.log);
                if log && brightfield_render::scale::log_ends_refused(at) {
                    return Err(crate::shelf::log_refusal(at));
                }
                facts
                    .target_line(channel, at)
                    .map(|edit| Change::Edits(vec![edit]))
                    .ok_or_else(|| "This chart has no table to draw a line over.".to_string())
            }
        }
    }

    /// Whether every word of `query` is in this outcome's label or its other
    /// words. An empty query matches.
    #[must_use]
    pub fn matches(&self, query: &str) -> bool {
        let held = format!("{} {}", self.label, self.words).to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| held.contains(word))
    }
}

fn needed_words(text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Err(crate::shelf::TITLE_NEEDS_TEXT.to_string());
    }
    Ok(text.to_string())
}

fn number_of(text: &str) -> Result<f64, String> {
    crate::shelf::end_number(text).map_err(|_| "Type a number, such as 4.".to_string())
}

fn ends_of(text: &str) -> Result<Ends, String> {
    let (lo, hi) = text
        .split_once(" to ")
        .ok_or_else(|| "Type two numbers, such as 0 to 100.".to_string())?;
    let end = crate::shelf::end_number;
    Ends::new(end(lo)?, end(hi)?)
        .ok_or_else(|| "The first number must be below the second.".to_string())
}

fn row(channel: ShelfChannel, row: &'static str, value: SettingValue) -> Change {
    Change::Row(RowEdit {
        channel,
        row,
        value,
    })
}

/// What the outcomes are read from: the chart as it is kept, not as a preview
/// draws it.
pub struct Facts<'a> {
    /// The chart's spec.
    pub spec: &'a Spec,
    /// Where the plot stands in it.
    pub path: &'a ComponentPath,
    /// The layer of the plot the shelf is on.
    pub layer: usize,
    /// What the layer's marks take on each channel.
    pub channels: &'a ShelfChannels,
    /// The shelf's settings rows, with the reason on each that does not apply.
    pub settings: &'a ChannelSettings,
    /// The profile of the table the layer reads.
    pub table: &'a [ColumnProfile],
}

impl Facts<'_> {
    /// The table's columns a chart is offered, which are those the shelf lists:
    /// where a staged row came from is not among them.
    fn offered(&self) -> impl Iterator<Item = &ColumnProfile> {
        self.table
            .iter()
            .flat_map(|p| {
                if p.struct_fields.is_empty() {
                    std::slice::from_ref(p).iter()
                } else {
                    p.struct_fields.iter()
                }
            })
            .filter(|p| {
                !brightfield_ossie::LINEAGE
                    .iter()
                    .any(|lineage| lineage.eq_ignore_ascii_case(&p.name))
            })
    }

    fn plot(&self) -> Option<&PlotNode> {
        plot_at_path(self.spec, &self.path.0)
    }

    /// The layer's marks and where each stands among the plot's.
    fn marks(&self) -> Vec<(usize, &Mark)> {
        let Some(plot) = self.plot() else {
            return Vec::new();
        };
        let marks = shelf_edit::marks_of(plot);
        shelf_edit::mark_cell_marks(plot, self.layer)
            .map(|(_, ordinals)| ordinals)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|i| marks.get(i).map(|m| (i, *m)))
            .collect()
    }

    /// The row of `channel` named `name`, where it applies to the chart.
    fn row(&self, channel: ShelfChannel, name: &str) -> Option<&SettingRow> {
        self.settings
            .rows(channel)
            .iter()
            .find(|r| r.name == name && r.reason.is_none())
    }

    fn profile(&self, channel: ShelfChannel) -> Option<&ColumnProfile> {
        let binding = match channel {
            ShelfChannel::X => &self.channels.x,
            ShelfChannel::Y => &self.channels.y,
            ShelfChannel::Colour => &self.channels.colour,
            ShelfChannel::Mark | ShelfChannel::Label | ShelfChannel::Size => return None,
        };
        let name = binding.column()?;
        shelf_edit::find_column(self.table, name)
    }

    /// Whether a number can be read off `channel`'s axis, so a line can stand
    /// at one: a summary draws numbers whatever it summarises.
    fn measures(&self, channel: ShelfChannel) -> bool {
        let binding = match channel {
            ShelfChannel::X => &self.channels.x,
            ShelfChannel::Y => &self.channels.y,
            ShelfChannel::Mark
            | ShelfChannel::Colour
            | ShelfChannel::Label
            | ShelfChannel::Size => return false,
        };
        match binding {
            Binding::Column(name) => {
                self.profile(channel).is_some() && !shelf_edit::holds_no_numbers(name, self.table)
            }
            Binding::Unset | Binding::Expression => false,
            Binding::Summary { .. } => true,
        }
    }

    /// A line across the chart at `at` on `channel`'s axis, drawn after the
    /// marks so it lies over them.
    fn target_line(&self, channel: ShelfChannel, at: f64) -> Option<ChartEdit> {
        let plot = self.plot()?;
        let marks = shelf_edit::marks_of(plot);
        let source = marks.iter().find_map(|m| match &m.data {
            Some(MarkData::From { source, .. }) => Some(source.clone()),
            _ => None,
        })?;
        let (kind, key) = match channel {
            ShelfChannel::X => (MarkKind::RuleX, "x"),
            _ => (MarkKind::RuleY, "y"),
        };
        let options = [(
            key.to_string(),
            ValueOrParamRef::Value(shelf_edit::number_value(at)),
        )];
        Some(ChartEdit::InsertMark {
            plot: self.path.clone(),
            mark_ordinal: marks.len(),
            mark: Box::new(Mark {
                kind,
                status: kind.status(),
                data: Some(MarkData::From {
                    source,
                    filter_by: None,
                    extras: Default::default(),
                }),
                options: options.into_iter().collect(),
            }),
        })
    }
}

/// **What `part` of the chart could become**, the likeliest first.
///
/// An outcome that would change nothing is left out, as is one the shelf's own
/// row gives a reason against.
#[must_use]
pub fn outcomes(facts: &Facts<'_>, part: Part) -> Vec<Outcome> {
    let mut out = Vec::new();
    match part {
        Part::Marks => {
            order(facts, &mut out);
            on_its_side(facts, &mut out);
            colour_by(facts, &mut out);
            looks(facts, &mut out);
            other_marks(facts, &mut out);
        }
        Part::X => axis(facts, ShelfChannel::X, &mut out),
        Part::Y => axis(facts, ShelfChannel::Y, &mut out),
        Part::Legend => legend(facts, &mut out),
        Part::Title => title(facts, &mut out),
        Part::Space => {
            targets(facts, &mut out);
            for channel in [ShelfChannel::X, ShelfChannel::Y] {
                grid(facts, channel, &mut out);
            }
            title(facts, &mut out);
            legend(facts, &mut out);
        }
    }
    out
}

/// **Everything that can be done to the chart**, each once: what the search box
/// looks through whichever part is open.
#[must_use]
pub fn every_outcome(facts: &Facts<'_>) -> Vec<Outcome> {
    let mut out: Vec<Outcome> = Vec::new();
    for part in Part::ALL {
        for outcome in outcomes(facts, part) {
            if !out.iter().any(|held| held.id == outcome.id) {
                out.push(outcome);
            }
        }
    }
    out
}

/// The order of a bar's categories.
fn order(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let marks = facts.marks();
    let Some((value, band)) = marks
        .first()
        .and_then(|(_, m)| m.kind.band_aggregate_axes())
    else {
        return;
    };
    // An order reads the value's own figure, so it needs a summary to rank by.
    if !marks.iter().all(|(_, m)| {
        matches!(
            m.options.get(value),
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. }))
        ) || matches!(
            m.options.get(value),
            Some(ValueOrParamRef::Value(SpecValue::Transform(c)))
                if c.as_simple_aggregate().is_some()
        )
    }) {
        return;
    }
    let held = marks.first().and_then(|(_, m)| m.options.get("sort"));
    let categories = facts
        .profile(if band == "x" {
            ShelfChannel::X
        } else {
            ShelfChannel::Y
        })
        .map(|p| p.distinct);
    let mut sorted = |id: &str, label: &str, words: &str, descending: bool, limit: Option<u64>| {
        let sort = SpecValue::Sort {
            channel: band.to_string(),
            by: value.to_string(),
            descending,
            limit,
        };
        if matches!(held, Some(ValueOrParamRef::Value(now)) if *now == sort) {
            return;
        }
        let edits = marks
            .iter()
            .map(|(mark_ordinal, _)| ChartEdit::SetMarkOption {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                key: "sort".to_string(),
                value: sort.clone(),
            })
            .collect();
        out.push(Outcome::writes(id, label, words, Change::Edits(edits)));
    };
    sorted(
        "sort-biggest",
        "Biggest first",
        "sort order rank largest highest most descending",
        true,
        None,
    );
    if categories.is_some_and(|n| n > 10) {
        sorted(
            "sort-top-ten",
            "Only the ten biggest",
            "top 10 limit most sort rank fewer",
            true,
            Some(10),
        );
    }
    sorted(
        "sort-smallest",
        "Smallest first",
        "sort order rank lowest least ascending",
        false,
        None,
    );
    if held.is_some() {
        let edits = marks
            .iter()
            .filter(|(_, m)| m.options.contains_key("sort"))
            .map(|(mark_ordinal, _)| ChartEdit::RemoveMarkOption {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                key: "sort".to_string(),
            })
            .collect();
        out.push(Outcome::writes(
            "sort-name",
            "In order of name",
            "sort alphabetical a to z category unsorted",
            Change::Edits(edits),
        ));
    }
}

/// The plot attributes that belong to one axis, as the part of the name after
/// `x` or `y`: `Label` of `xLabel`.
fn axis_attribute(key: &str) -> Option<(char, &str)> {
    let first = key.chars().next().filter(|c| matches!(c, 'x' | 'y'))?;
    let rest = &key[1..];
    rest.chars()
        .next()
        .is_some_and(char::is_uppercase)
        .then_some((first, rest))
}

/// The attribute of the other axis that an attribute of `axis` becomes when
/// bars are turned. The start of one axis is the start of the other, so an
/// inset at the left becomes one at the bottom.
fn on_the_other_axis(axis: char, rest: &str) -> String {
    let rest = match rest {
        "InsetLeft" => "InsetBottom",
        "InsetRight" => "InsetTop",
        "InsetBottom" => "InsetLeft",
        "InsetTop" => "InsetRight",
        same => same,
    };
    format!("{}{rest}", if axis == 'x' { 'y' } else { 'x' })
}

/// `value` of an attribute that names a side of the plot, with the side it is
/// on once bars are turned: an axis at the bottom goes to the left.
fn turned_side(rest: &str, value: &SpecValue) -> SpecValue {
    let SpecValue::String(side) = value else {
        return value.clone();
    };
    let turned = match (rest, side.as_str()) {
        ("Axis" | "LabelAnchor", "bottom") => "left",
        ("Axis" | "LabelAnchor", "top") => "right",
        ("Axis" | "LabelAnchor", "left") => "bottom",
        ("Axis" | "LabelAnchor", "right") => "top",
        _ => return value.clone(),
    };
    SpecValue::String(turned.to_string())
}

/// What `axis` has where the chart does not write it: the title `binding` gives
/// it, or the side it is drawn on. A null in its place would hide it.
fn own_value(axis: char, rest: &str, binding: &Binding) -> Option<SpecValue> {
    let own = match rest {
        "Label" => binding.derived_title()?,
        "Axis" if axis == 'x' => "bottom",
        "Axis" => "left",
        _ => return None,
    };
    Some(SpecValue::String(own.to_string()))
}

/// Bars turned on their side: the two channels change places, with the settings
/// of the two axes, so a title or a format follows its axis, and a click on a
/// bar still selects its category.
fn on_its_side(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let Some(plot) = facts.plot() else {
        return;
    };
    let marks = facts.marks();
    // Another layer's marks would be left lying the old way.
    let alone = shelf_edit::marks_of(plot).len() == marks.len();
    let Some(turned) = marks.first().and_then(|(_, m)| match m.kind {
        MarkKind::BarY => Some(MarkKind::BarX),
        MarkKind::BarX => Some(MarkKind::BarY),
        _ => None,
    }) else {
        return;
    };
    if !alone {
        return;
    }
    let mut edits = Vec::new();
    for (mark_ordinal, mark) in &marks {
        let set = |key: &str, value: &ValueOrParamRef<SpecValue>| match value {
            ValueOrParamRef::Value(SpecValue::String(column)) if key == "x" || key == "y" => {
                Some(ChartEdit::SetChannel {
                    plot: facts.path.clone(),
                    mark_ordinal: *mark_ordinal,
                    channel: key.to_string(),
                    column: column.clone(),
                })
            }
            ValueOrParamRef::Value(value) => Some(ChartEdit::SetMarkOption {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                key: key.to_string(),
                value: value.clone(),
            }),
            ValueOrParamRef::Param(_) => None,
        };
        let (Some(x), Some(y)) = (mark.options.get("x"), mark.options.get("y")) else {
            return;
        };
        // A sort names the two channels it reads, so it comes out before they
        // change places and goes back in after, each time as a file that reads.
        let sort = match mark.options.get("sort") {
            None => None,
            Some(ValueOrParamRef::Value(SpecValue::Sort {
                descending, limit, ..
            })) => Some((*descending, *limit)),
            Some(_) => return,
        };
        if sort.is_some() {
            edits.push(ChartEdit::RemoveMarkOption {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                key: "sort".to_string(),
            });
        }
        edits.push(ChartEdit::ChangeMarkType {
            plot: facts.path.clone(),
            mark_ordinal: *mark_ordinal,
            new_kind: turned,
        });
        let (Some(set_x), Some(set_y)) = (set("x", y), set("y", x)) else {
            return;
        };
        edits.extend([set_x, set_y]);
        if let (Some((descending, limit)), Some((value, band))) =
            (sort, turned.band_aggregate_axes())
        {
            edits.push(ChartEdit::SetMarkOption {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                key: "sort".to_string(),
                value: SpecValue::Sort {
                    channel: band.to_string(),
                    by: value.to_string(),
                    descending,
                    limit,
                },
            });
        }
    }
    for (key, value) in &plot.attributes {
        let Some((axis, rest)) = axis_attribute(key) else {
            continue;
        };
        let other = on_the_other_axis(axis, rest);
        let defaults = &facts.spec.plot_defaults.0;
        let (here, coming) = if axis == 'x' {
            (&facts.channels.x, &facts.channels.y)
        } else {
            (&facts.channels.y, &facts.channels.x)
        };
        // What an earlier turn wrote to stand over a shared default goes, and
        // is not carried across. That turn put the default on the other axis,
        // and wrote what this axis has of its own. Any other null title or side
        // is the author's, and stays hidden.
        let written = own_value(axis, rest, here).unwrap_or(SpecValue::Null);
        let stands_over = *value == written;
        let moved = defaults
            .get(key)
            .is_some_and(|held| plot.attributes.get(&other) == Some(&turned_side(rest, held)));
        if stands_over && moved && !defaults.contains_key(&other) {
            edits.push(shelf_edit::unset_key(facts.spec, facts.path, &other));
            continue;
        }
        edits.push(ChartEdit::SetPlotAttribute {
            plot: facts.path.clone(),
            key: other.clone(),
            value: turned_side(rest, value),
        });
        if !plot.attributes.contains_key(&other) {
            // The channel coming to this axis had the title it gives itself, on
            // the side an axis is drawn on. A null would hide either, so where
            // a shared one has to be stood over it is written out.
            let own = defaults
                .contains_key(key)
                .then(|| own_value(axis, rest, coming))
                .flatten();
            edits.push(match own {
                Some(value) => ChartEdit::SetPlotAttribute {
                    plot: facts.path.clone(),
                    key: key.clone(),
                    value,
                },
                None => shelf_edit::unset_key(facts.spec, facts.path, key),
            });
        }
    }
    if plot
        .items
        .iter()
        .any(|item| matches!(item, Component::Interactor(i) if i.turned().is_some()))
    {
        edits.push(ChartEdit::TurnSelections {
            plot: facts.path.clone(),
        });
    }
    let (label, words) = if turned == MarkKind::BarX {
        (
            "Turn the bars on their side",
            "horizontal flip rotate swap axes barX room for long names labels overlap crowded",
        )
    } else {
        (
            "Stand the bars up",
            "vertical columns flip rotate swap axes barY",
        )
    };
    out.push(Outcome::writes("turn", label, words, Change::Edits(edits)));
}

/// A column on the marks' colour, where the marks can be coloured by it: bars
/// that draw one figure for each group are not split by another column.
fn colour_by(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let Some(plot) = facts.plot() else {
        return;
    };
    let held = facts.channels.colour.column();
    for p in facts.offered() {
        if held == Some(p.name.as_str())
            || !shelf_edit::takes_colour(plot, facts.layer, &p.name, facts.table)
        {
            continue;
        }
        out.push(Outcome::writes(
            &format!("colour-{}", p.name),
            &format!("Colour by {}", p.name),
            "color fill group split series legend",
            Change::Column {
                channel: ShelfChannel::Colour,
                column: p.name.clone(),
            },
        ));
    }
}

/// The marks' size and how solid they are.
fn looks(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let mut number = |name: &'static str, id: &str, label: &str, words: &str, to: f64| {
        let Some(held) = facts.row(ShelfChannel::Mark, name) else {
            return;
        };
        let Some(to) = Number::new(to) else {
            return;
        };
        if held.value != crate::shelf::end_text(to.get()) {
            out.push(Outcome::writes(
                id,
                label,
                words,
                row(ShelfChannel::Mark, name, SettingValue::Number(to)),
            ));
        }
    };
    number(
        SIZE_ROW,
        "size-bigger",
        "Bigger dots",
        "size radius r large",
        5.0,
    );
    number(
        SIZE_ROW,
        "size-smaller",
        "Smaller dots",
        "size radius r small tiny",
        1.5,
    );
    number(
        OPACITY_ROW,
        "see-through",
        "See through them",
        "opacity transparent faint overlap lighter",
        0.4,
    );
    if facts
        .row(ShelfChannel::Mark, OPACITY_ROW)
        .is_some_and(|r| r.set)
    {
        out.push(Outcome::writes(
            "solid",
            "Make them solid",
            "opacity opaque",
            row(ShelfChannel::Mark, OPACITY_ROW, SettingValue::Auto),
        ));
    }
}

/// How a mark is asked for, in plain words, with what else it may be called.
fn mark_words(kind: MarkKind) -> (String, &'static str) {
    let (name, words) = match kind {
        MarkKind::Dot => ("dots", "scatter scatterplot points bubble"),
        MarkKind::Line | MarkKind::LineY => ("a line", "trend time series"),
        MarkKind::LineX => ("a line down the page", "vertical trend"),
        MarkKind::AreaY => ("a filled area", "area under line"),
        MarkKind::AreaX => ("a filled area down the page", "vertical area"),
        MarkKind::BarY => ("upright bars", "bar column chart"),
        MarkKind::BarX => ("bars on their side", "horizontal bar chart"),
        MarkKind::Cell => ("a grid of coloured cells", "heatmap matrix table"),
        MarkKind::Hexbin => ("hexagons", "hexbin density crowded overlap"),
        MarkKind::Heatmap => ("a heat map", "density smooth"),
        MarkKind::Raster => ("a grid of counts", "raster pixels density"),
        MarkKind::Contour => ("contour lines", "density topographic"),
        MarkKind::Density => ("density dots", "smooth spread"),
        MarkKind::DensityX | MarkKind::DensityY => ("a smooth hump", "density distribution kde"),
        MarkKind::RectY | MarkKind::RectX => ("a histogram", "distribution bins spread"),
        MarkKind::Rect => ("binned squares", "2d histogram heatmap"),
        MarkKind::RegressionY | MarkKind::RegressionX => {
            ("a line of best fit", "trend line regression linear")
        }
        MarkKind::RuleX => ("upright lines", "rule vertical line"),
        MarkKind::RuleY => ("level lines", "rule horizontal line"),
        MarkKind::Text => ("words", "text labels names"),
        MarkKind::Geo => ("map shapes", "geography choropleth"),
        MarkKind::Hexgrid => ("an empty hexagon grid", "hexgrid background"),
        other => return (other.wire_name().to_string(), ""),
    };
    (name.to_string(), words)
}

/// The other marks the layer can be drawn as now.
fn other_marks(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let Some(plot) = facts.plot() else {
        return;
    };
    let held = facts.marks().first().map(|(_, m)| m.kind);
    for offered in shelf_edit::offer_marks_for_layer(plot, facts.layer, facts.table) {
        // Turning a bar on its side is an outcome of its own, with its axes.
        let turns = matches!(
            (held, offered.kind),
            (Some(MarkKind::BarY), MarkKind::BarX) | (Some(MarkKind::BarX), MarkKind::BarY)
        );
        if !offered.available() || Some(offered.kind) == held || turns {
            continue;
        }
        let (name, words) = mark_words(offered.kind);
        let wire = offered.kind.wire_name();
        let mut label = format!("Show as {name}");
        // Two of Mosaic's marks may share a plain name.
        if out.iter().any(|o| o.label == label) {
            label = format!("{label} ({wire})");
        }
        out.push(Outcome::writes(
            &format!("mark-{wire}"),
            &label,
            &format!("chart type mark {wire} {words}"),
            Change::Mark(offered.kind),
        ));
    }
}

const fn axis_id(channel: ShelfChannel) -> &'static str {
    match channel {
        ShelfChannel::X => "x",
        _ => "y",
    }
}

fn axis(facts: &Facts<'_>, channel: ShelfChannel, out: &mut Vec<Outcome>) {
    let a = axis_id(channel);
    let mut push = |name: &str, label: String, words: &str, edit: Change| {
        out.push(Outcome::writes(&format!("{a}-{name}"), &label, words, edit));
    };
    if let Some(r) = facts.row(channel, SUMMARY_ROW) {
        for (word, func) in shelf_edit::SUMMARY_STEPS {
            if r.value == word {
                continue;
            }
            let label = match (word, func) {
                (_, None) => "Show each value, not a summary".to_string(),
                ("count", _) => "Show how many rows".to_string(),
                _ => format!("Show the {word}"),
            };
            push(
                &format!("summary-{word}"),
                label,
                "summarise aggregate sum mean avg min max count total per group",
                row(channel, SUMMARY_ROW, SettingValue::Word(word.to_string())),
            );
        }
    }
    if facts.row(channel, ZERO_ROW).is_some_and(|r| r.value == OFF) {
        push(
            "zero",
            format!("Start {a} at zero"),
            "baseline zero origin truncated scale",
            row(channel, ZERO_ROW, SettingValue::Switch(true)),
        );
    }
    if facts.row(channel, ZERO_ROW).is_some_and(|r| r.set)
        || facts.row(channel, RANGE_ROW).is_some_and(|r| r.set)
    {
        let edit = if facts.row(channel, RANGE_ROW).is_some_and(|r| r.set) {
            row(channel, RANGE_ROW, SettingValue::Auto)
        } else {
            row(channel, ZERO_ROW, SettingValue::Auto)
        };
        push(
            "fit",
            format!("Fit {a} to the data"),
            "zoom range domain scale automatic auto",
            edit,
        );
    }
    if let Some(r) = facts.row(channel, SCALE_ROW) {
        if r.value == "linear" && !r.linear_only_scale && facts.measures(channel) {
            push(
                "log",
                format!("Spread out small values on {a} (log)"),
                "logarithmic scale log10 skewed wide range",
                row(channel, SCALE_ROW, SettingValue::Word("log".to_string())),
            );
        }
        if matches!(r.value.as_str(), "log" | "symlog") {
            push(
                "linear",
                format!("Even steps on {a}"),
                "linear scale not log",
                row(channel, SCALE_ROW, SettingValue::Word("linear".to_string())),
            );
        }
    }
    if facts.measures(channel) {
        if let Some(r) = facts.row(channel, FORMAT_ROW) {
            for (preset, label, words) in [
                ("percent", "Show percentages", "percent % share format"),
                ("currency", "Show money", "currency dollar $ price format"),
                (
                    "short",
                    "Shorten the numbers",
                    "1k 1m thousands millions si format",
                ),
                (
                    "number",
                    "Write numbers in full",
                    "commas thousands separator format",
                ),
            ] {
                let writes = crate::shelf::FORMAT_PRESETS
                    .iter()
                    .find(|(name, _)| *name == preset)
                    .and_then(|(_, writes)| *writes);
                // A format the column's own type gives reads as auto, and the
                // chart has it all the same.
                let held = r.format.as_ref().and_then(|f| f.specifier.as_deref());
                if let Some(writes) = writes.filter(|w| r.value != preset && held != Some(*w)) {
                    push(
                        &format!("format-{preset}"),
                        format!("{label} on {a}"),
                        words,
                        row(channel, FORMAT_ROW, SettingValue::Text(writes.to_string())),
                    );
                }
            }
        }
    }
    if let Some(r) = facts.row(channel, TICKS_ROW) {
        for (id, label, n) in [("fewer", "Fewer labels", 3), ("more", "More labels", 10)] {
            if r.value != n.to_string() {
                push(
                    &format!("ticks-{id}"),
                    format!("{label} on {a}"),
                    "ticks crowded overlap sparse axis labels",
                    row(channel, TICKS_ROW, SettingValue::Count(n)),
                );
            }
        }
    }
    if let Some(r) = facts.row(channel, REVERSE_ROW) {
        push(
            "reverse",
            format!("Run {a} the other way"),
            "reverse invert flip direction descending",
            row(channel, REVERSE_ROW, SettingValue::Switch(r.value == OFF)),
        );
    }
    grid(facts, channel, out);
    out.push(Outcome::asks(
        &format!("{a}-title"),
        &format!("Reword the {a} title"),
        "label name rename axis caption",
        Ask::Words,
        Typed::AxisTitle(channel),
    ));
    if facts.measures(channel) && facts.row(channel, RANGE_ROW).is_some() {
        out.push(Outcome::asks(
            &format!("{a}-ends"),
            &format!("Set where {a} starts and ends"),
            "range domain limits min max zoom",
            Ask::Ends,
            Typed::AxisEnds(channel),
        ));
    }
    target(facts, channel, out);
    // A band's order is asked for on its names as well as on its bars.
    let band = facts
        .marks()
        .first()
        .and_then(|(_, m)| m.kind.band_aggregate_axes())
        .map(|(_, band)| band);
    if band == Some(a) {
        order(facts, out);
        on_its_side(facts, out);
    }
    let held = match channel {
        ShelfChannel::X => facts.channels.x.column(),
        _ => facts.channels.y.column(),
    };
    for p in facts.offered() {
        if held == Some(p.name.as_str()) {
            continue;
        }
        out.push(Outcome::writes(
            &format!("{a}-column-{}", p.name),
            &format!("Show {} on {a}", p.name),
            "column field variable swap change",
            Change::Column {
                channel,
                column: p.name.clone(),
            },
        ));
    }
}

fn grid(facts: &Facts<'_>, channel: ShelfChannel, out: &mut Vec<Outcome>) {
    let Some(r) = facts.row(channel, GRID_ROW) else {
        return;
    };
    let a = axis_id(channel);
    let on = r.value == OFF;
    let label = if on {
        format!("Draw {a} grid lines")
    } else {
        format!("Hide {a} grid lines")
    };
    out.push(Outcome::writes(
        &format!("{a}-grid"),
        &label,
        "gridlines background rules clean",
        row(channel, GRID_ROW, SettingValue::Switch(on)),
    ));
}

/// A line at a number, on an axis that runs over numbers: a map's place has no
/// axis to stand it on, and a band of whole numbers has names and not a run.
fn target(facts: &Facts<'_>, channel: ShelfChannel, out: &mut Vec<Outcome>) {
    if !facts.measures(channel)
        || facts.row(channel, RANGE_ROW).is_none()
        || facts.target_line(channel, 0.0).is_none()
    {
        return;
    }
    let a = axis_id(channel);
    out.push(Outcome::asks(
        &format!("{a}-target"),
        &format!("Draw a target line on {a}"),
        "goal reference threshold average benchmark rule limit",
        Ask::Number,
        Typed::Target(channel),
    ));
}

fn targets(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    target(facts, ShelfChannel::Y, out);
    target(facts, ShelfChannel::X, out);
}

fn legend(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    if let Some(r) = facts.row(ShelfChannel::Colour, LEGEND_ROW) {
        for (at, label, words) in [
            ("right", "Put the legend at the right", "show key side"),
            ("below", "Put the legend below", "show key under bottom"),
            ("none", "Hide the legend", "remove key"),
        ] {
            if r.value != at {
                out.push(Outcome::writes(
                    &format!("legend-{at}"),
                    label,
                    words,
                    row(
                        ShelfChannel::Colour,
                        LEGEND_ROW,
                        SettingValue::Word(at.to_string()),
                    ),
                ));
            }
        }
    }
    if let Some(r) = facts.row(ShelfChannel::Colour, SCHEME_ROW) {
        // A diverging scale runs through two hues, so it has schemes of its own.
        let names: Vec<&str> = if r.colour.as_ref().is_some_and(|c| c.diverging) {
            crate::shelf::diverging_strip().to_vec()
        } else {
            crate::shelf::scheme_strip()
                .iter()
                .map(|scheme| scheme.wire_name())
                .collect()
        };
        for name in names {
            if r.value != name {
                // Brightfield's own pair is what the scale draws by itself.
                let value = if name == crate::shelf::OWN_PAIR {
                    SettingValue::Auto
                } else {
                    SettingValue::Word(name.to_string())
                };
                out.push(Outcome::writes(
                    &format!("scheme-{name}"),
                    &format!("Use the {name} colours"),
                    "color palette scheme ramp",
                    row(ShelfChannel::Colour, SCHEME_ROW, value),
                ));
            }
        }
    }
    if let Some(r) = facts.row(ShelfChannel::Colour, REVERSE_ROW) {
        out.push(Outcome::writes(
            "colour-reverse",
            "Swap light and dark",
            "color reverse invert palette",
            row(
                ShelfChannel::Colour,
                REVERSE_ROW,
                SettingValue::Switch(r.value == OFF),
            ),
        ));
    }
    colour_by(facts, out);
}

fn title(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let Some(plot) = facts.plot() else {
        return;
    };
    let titled = shelf_edit::names_key(plot, "title")
        && plot.attributes.get("title") != Some(&SpecValue::String(String::new()));
    out.push(Outcome::asks(
        "title",
        if titled {
            "Reword the title"
        } else {
            "Give the chart a title"
        },
        "heading name caption label",
        Ask::Words,
        Typed::ChartTitle,
    ));
    if titled {
        out.push(Outcome::writes(
            "title-none",
            "Take the title off",
            "remove hide heading",
            Change::Edits(vec![shelf_edit::unset_key(facts.spec, facts.path, "title")]),
        ));
    }
}

/// `edits` applied to a copy of `spec`, as a fresh load applies them, or `None`
/// where they leave it equal.
///
/// # Errors
///
/// [`ShelfRefusal::Edit`] when an edit has no target.
pub fn apply_edits(spec: &Spec, edits: &[ChartEdit]) -> Result<Option<Spec>, ShelfRefusal> {
    let mut edited = spec.clone();
    for e in edits {
        edit::apply_for_fresh_load(&mut edited, e).map_err(ShelfRefusal::Edit)?;
    }
    Ok((edited != *spec).then_some(edited))
}

#[cfg(test)]
mod tests;
