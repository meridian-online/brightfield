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

use std::collections::BTreeSet;

use brightfield_engine::ColumnProfile;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{
    AggregateFunc, Component, Mark, MarkData, PlotNode, Spec, SpecValue, ValueOrParamRef,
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

/// A Protocol step an outcome adds to reshape the chart's data before the
/// chart's own edits are applied. Nothing is written to the Protocol's folder
/// before Save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingOperation {
    /// The operation's long name in arc's catalogue (`unpivot-table`,
    /// `derive-column`, `filter-rows`).
    pub long_name: String,
    /// The Protocol table the operation reads (`--on`).
    pub on: String,
    /// The step's name (and the table it produces).
    pub step_name: String,
    /// The operation's typed arguments, passed to both `arc::spec::operation_model`
    /// and `arc operation record`.
    pub args: Vec<(String, serde_json::Value)>,
    /// Plain-English note shown under the outcome's label in the Change section.
    pub note: String,
    /// Short summary shown on the spine's dashed pending row and Step back.
    pub spine_summary: String,
}

impl PendingOperation {
    /// Build arc's SQL model for this step in-process, writing nothing to disk.
    ///
    /// # Errors
    ///
    /// Returns arc's refusal if the operation name or arguments are invalid.
    pub fn operation_model(&self) -> Result<arc::spec::OperationModel, String> {
        let mut arguments = serde_json::Map::new();
        for (k, v) in &self.args {
            arguments.insert(k.clone(), v.clone());
        }
        let reads = serde_json::Map::new();
        arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: &self.long_name,
            on: Some(&self.on),
            reads: &reads,
            name: &self.step_name,
            arguments: &arguments,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
            connection: None,
        })
        .map_err(|e| e.to_string())
    }

    /// Convert into the [`crate::operation::StepRequest`] recorded through
    /// `arc operation record` on Save.
    #[must_use]
    pub fn step_request(&self) -> crate::operation::StepRequest {
        let args = self
            .args
            .iter()
            .map(|(k, v)| {
                let text = match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                (k.clone(), text)
            })
            .collect();
        crate::operation::StepRequest {
            long_name: self.long_name.clone(),
            on: Some(self.on.clone()),
            reads: Vec::new(),
            args,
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
    /// A Protocol step that reshapes the chart's rows, paired with the chart
    /// edits that read its output table. Nothing is written before Save.
    WithStep {
        /// The waiting step to preview and record on Save.
        step: PendingOperation,
        /// The chart edits that point the chart at `step.step_name`.
        edits: Vec<ChartEdit>,
    },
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

    /// Plain-English note naming the step this outcome adds, or `None` when
    /// the outcome makes chart edits without adding a step.
    #[must_use]
    pub fn step_note(&self) -> Option<&str> {
        match self.change() {
            Some(Change::WithStep { step, .. }) => Some(step.note.as_str()),
            _ => None,
        }
    }

    /// Whether picking this outcome adds a waiting Protocol step.
    #[must_use]
    pub fn adds_step(&self) -> bool {
        self.step_note().is_some()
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
    /// The Protocol's own table name when the layer's marks read the generated
    /// dashboard's [`crate::data_file::SOURCE`] (`"opened"`), so a waiting
    /// step records `--on` against the Protocol table.
    pub protocol_table: Option<&'a str>,
    /// Step and table names already taken in the Protocol (saved, kept, or
    /// waiting), used to pick a fresh waiting-step name.
    pub taken_steps: &'a BTreeSet<String>,
    /// Tables produced by the Protocol (saved, kept, or waiting) when the
    /// chart sits inside a Protocol. When `Some`, step-backed outcomes require
    /// a non-query source in this set so `arc operation record --on` matches
    /// preview (`chart_local_query_source_offers_no_step_outcomes`).
    pub protocol_tables: Option<&'a BTreeSet<String>>,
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

    /// The single table name marks in the active layer read, paired with the
    /// Protocol table name to pass as `--on` when recording a step.
    ///
    /// When `protocol_tables` is `Some`, rejects chart-local SQL queries (such
    /// as `<table>_derived` or a derived `opened` query) and sources absent
    /// from `protocol_tables` (`chart_local_query_source_offers_no_step_outcomes`).
    fn single_source(&self) -> Option<(&str, String)> {
        let marks = self.marks();
        let first = marks.first()?;
        let Some(MarkData::From { source, .. }) = &first.1.data else {
            return None;
        };
        if !marks
            .iter()
            .all(|(_, m)| matches!(&m.data, Some(MarkData::From { source: s, .. }) if s == source))
        {
            return None;
        }
        if let Some(known) = self.protocol_tables {
            if matches!(
                self.spec.data.get(source).map(|d| &d.kind),
                Some(
                    brightfield_spec::ast::DataSourceKind::Query(_)
                        | brightfield_spec::ast::DataSourceKind::Shorthand(_)
                )
            ) {
                return None;
            }
            let on = if source == crate::data_file::SOURCE {
                self.protocol_table?.to_string()
            } else {
                source.clone()
            };
            if !known.iter().any(|t| t.eq_ignore_ascii_case(&on)) {
                return None;
            }
            return Some((source.as_str(), on));
        }
        let on = if source == crate::data_file::SOURCE {
            self.protocol_table.unwrap_or(source).to_string()
        } else {
            source.clone()
        };
        Some((source.as_str(), on))
    }

    /// A step name based on `base` that collides with neither `taken_steps` nor
    /// `avoid` (ignoring ASCII case).
    fn free_step_name(&self, base: &str, avoid: &str) -> String {
        let slug = brightfield_model::panel_capture::filename_slug(base);
        let slug = if slug.is_empty() {
            "step".to_string()
        } else {
            slug
        };
        let is_taken = |candidate: &str| {
            candidate.eq_ignore_ascii_case(avoid)
                || self
                    .taken_steps
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(candidate))
        };
        if !is_taken(&slug) {
            return slug;
        }
        (2_u32..)
            .map(|n| format!("{slug}_{n}"))
            .find(|candidate| !is_taken(candidate))
            .expect("some suffix is free")
    }

    /// A column name based on `base` not present in `self.table` (ignoring
    /// ASCII case) or `extra_taken`.
    fn free_column_name(&self, base: &str, extra_taken: &[&str]) -> String {
        let is_taken = |candidate: &str| {
            self.table
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(candidate))
                || extra_taken
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(candidate))
        };
        if !is_taken(base) {
            return base.to_string();
        }
        (2_u32..)
            .map(|n| format!("{base}_{n}"))
            .find(|candidate| !is_taken(candidate))
            .expect("some suffix is free")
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
            unpivot_columns(facts, &mut out);
            top_five_other(facts, TopFiveTarget::Band, &mut out);
            zero_outcomes(facts, &mut out);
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

/// The outcomes over a chart's marks that a new chart can start with, each
/// adding a step: what [`outcomes`] gives among the rest, without working the
/// rest out, since the list of new charts asks once for each wide category.
#[must_use]
pub fn starting_outcomes(facts: &Facts<'_>) -> Vec<Outcome> {
    let mut out = Vec::new();
    unpivot_columns(facts, &mut out);
    top_five_other(facts, TopFiveTarget::Band, &mut out);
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

/// Double-quote a SQL identifier, doubling any embedded `"`.
fn quote_sql(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

/// Whether `plot` shares a selection (`as:` or `filterBy:`) with any mark,
/// interactor, legend, or input outside `plot`'s active layer (`layer_ordinals`).
///
/// Step-backed outcomes that introduce new column names or drop source columns
/// (`unpivot-columns`, `top-five-other`, `clear-zeros`) are skipped on such
/// linked plots so crossfilter clauses do not reference columns absent from a
/// sibling plot's table (`linked_crossfilter_plot_skips_schema_changing_step_outcomes`).
fn shares_crossfilter_with_other_marks(
    spec: &Spec,
    plot: &PlotNode,
    layer_ordinals: &[usize],
) -> bool {
    fn opt_param<'a>(
        opts: &'a indexmap::IndexMap<String, ValueOrParamRef<SpecValue>>,
        key: &str,
    ) -> Option<&'a str> {
        match opts.get(key) {
            Some(ValueOrParamRef::Param(p)) => Some(p.0.as_str()),
            Some(ValueOrParamRef::Value(SpecValue::String(s))) => {
                s.strip_prefix('$').or(Some(s.as_str()))
            }
            _ => None,
        }
    }
    let mut plot_sels: BTreeSet<&str> = BTreeSet::new();
    let mut mark_idx = 0_usize;
    for item in &plot.items {
        match item {
            Component::Mark(m) => {
                if layer_ordinals.contains(&mark_idx) {
                    if let Some(MarkData::From {
                        filter_by: Some(p), ..
                    }) = &m.data
                    {
                        plot_sels.insert(p.0.as_str());
                    }
                }
                mark_idx += 1;
            }
            Component::Interactor(i) => {
                if let Some(name) = opt_param(&i.options, "as") {
                    plot_sels.insert(name);
                }
            }
            Component::Legend(l) => {
                if let Some(name) = opt_param(&l.options, "as") {
                    plot_sels.insert(name);
                }
            }
            Component::Input(inp) => {
                if let Some(p) = &inp.as_param {
                    plot_sels.insert(p.0.as_str());
                }
                if let Some(p) = &inp.filter_by {
                    plot_sels.insert(p.0.as_str());
                }
            }
            _ => {}
        }
    }
    if plot_sels.is_empty() {
        return false;
    }

    fn walk(
        comp: &Component,
        target: *const PlotNode,
        layer_ordinals: &[usize],
        sels: &BTreeSet<&str>,
    ) -> bool {
        match comp {
            Component::Plot(node) => {
                let is_target = std::ptr::eq(node, target);
                let mut mark_idx = 0_usize;
                for item in &node.items {
                    match item {
                        Component::Mark(m) => {
                            let outside = !is_target || !layer_ordinals.contains(&mark_idx);
                            if outside {
                                if let Some(MarkData::From {
                                    filter_by: Some(p), ..
                                }) = &m.data
                                {
                                    if sels.contains(p.0.as_str()) {
                                        return true;
                                    }
                                }
                            }
                            mark_idx += 1;
                        }
                        Component::Interactor(i) => {
                            if !is_target
                                && opt_param(&i.options, "as").is_some_and(|n| sels.contains(n))
                            {
                                return true;
                            }
                        }
                        Component::Legend(l) => {
                            if !is_target
                                && opt_param(&l.options, "as").is_some_and(|n| sels.contains(n))
                            {
                                return true;
                            }
                        }
                        Component::Input(inp) => {
                            if !is_target
                                && (inp
                                    .as_param
                                    .as_ref()
                                    .is_some_and(|p| sels.contains(p.0.as_str()))
                                    || inp
                                        .filter_by
                                        .as_ref()
                                        .is_some_and(|p| sels.contains(p.0.as_str())))
                            {
                                return true;
                            }
                        }
                        other => {
                            if walk(other, target, layer_ordinals, sels) {
                                return true;
                            }
                        }
                    }
                }
                false
            }
            Component::HConcat(c) | Component::VConcat(c) => c
                .items
                .iter()
                .any(|child| walk(child, target, layer_ordinals, sels)),
            Component::Mark(m) => matches!(
                &m.data,
                Some(MarkData::From { filter_by: Some(p), .. }) if sels.contains(p.0.as_str())
            ),
            Component::Interactor(i) => {
                opt_param(&i.options, "as").is_some_and(|n| sels.contains(n))
            }
            Component::Legend(l) => opt_param(&l.options, "as").is_some_and(|n| sels.contains(n)),
            Component::Input(inp) => {
                inp.as_param
                    .as_ref()
                    .is_some_and(|p| sels.contains(p.0.as_str()))
                    || inp
                        .filter_by
                        .as_ref()
                        .is_some_and(|p| sels.contains(p.0.as_str()))
            }
            Component::HSpace(_) | Component::VSpace(_) => false,
        }
    }

    spec.root
        .as_ref()
        .is_some_and(|root| walk(root, std::ptr::from_ref(plot), layer_ordinals, &plot_sels))
}

/// Whether `plot` is drawn with a map projection.
fn has_projection(plot: &PlotNode) -> bool {
    plot.attributes.contains_key("projectionType") || plot.attributes.contains_key("projection")
}

/// One line for each numeric measure column (wide-to-long `unpivot-table`).
fn unpivot_columns(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let Some(plot) = facts.plot().filter(|p| !has_projection(p)) else {
        return;
    };
    let Some((_, on)) = facts.single_source() else {
        return;
    };
    let marks = facts.marks();
    if marks.is_empty() {
        return;
    }
    let layer_ordinals: Vec<usize> = marks.iter().map(|(ord, _)| *ord).collect();
    if shares_crossfilter_with_other_marks(facts.spec, plot, &layer_ordinals) {
        return;
    }
    let Binding::Column(x_col) = &facts.channels.x else {
        return;
    };
    if !marks.iter().all(|(_, m)| {
        matches!(
            m.options.get("x"),
            Some(ValueOrParamRef::Value(SpecValue::String(_)))
        )
    }) {
        return;
    }
    let Some(y_col) = facts.channels.y.column() else {
        return;
    };
    if shelf_edit::holds_no_numbers(y_col, facts.table) {
        return;
    }
    // Keep any table column bound on a surviving channel (such as `x`, `fx`,
    // `fy`, `z`) out of the melted measures; channels overwritten or stripped
    // when retyping to `lineY` (`y`, `stroke`, `fill`, `sort`, and options
    // dropped by `shelf_edit::leave_behind`) may be melted freely.
    let mut kept_bound_cols: Vec<String> = vec![x_col.to_string()];
    for (mark_ordinal, mark) in &marks {
        let removed_by_retype: Vec<String> =
            if matches!(mark.kind, MarkKind::LineY | MarkKind::Line) {
                Vec::new()
            } else {
                shelf_edit::leave_behind(facts.path, *mark_ordinal, mark, MarkKind::LineY)
                    .into_iter()
                    .filter_map(|edit| match edit {
                        ChartEdit::RemoveMarkOption { key, .. } => Some(key),
                        _ => None,
                    })
                    .collect()
            };
        for (key, value) in &mark.options {
            if matches!(key.as_str(), "y" | "stroke" | "fill" | "sort")
                || removed_by_retype.iter().any(|k| k == key)
            {
                continue;
            }
            let bound = match value {
                ValueOrParamRef::Value(SpecValue::String(s)) => Some(s.as_str()),
                ValueOrParamRef::Value(SpecValue::Aggregate {
                    column: Some(s), ..
                }) => Some(s.as_str()),
                _ => None,
            };
            if let Some(col) = bound {
                if facts.table.iter().any(|p| p.name.eq_ignore_ascii_case(col))
                    && !kept_bound_cols.iter().any(|c| c.eq_ignore_ascii_case(col))
                {
                    kept_bound_cols.push(col.to_string());
                }
            }
        }
    }
    let measure_cols: Vec<String> = facts
        .offered()
        .filter(|p| {
            !p.is_struct_field()
                && !kept_bound_cols
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&p.name))
                && !shelf_edit::holds_no_numbers(&p.name, facts.table)
        })
        .map(|p| p.name.clone())
        .collect();
    if measure_cols.len() < 2 || !measure_cols.iter().any(|c| c == y_col) {
        return;
    }
    let kept_others: Vec<&str> = facts
        .table
        .iter()
        .filter(|p| !measure_cols.iter().any(|m| m.eq_ignore_ascii_case(&p.name)))
        .map(|p| p.name.as_str())
        .collect();
    let free_against = |base: &str, extra: &[&str]| -> String {
        let taken = |cand: &str| {
            kept_others.iter().any(|c| c.eq_ignore_ascii_case(cand))
                || extra.iter().any(|c| c.eq_ignore_ascii_case(cand))
        };
        if !taken(base) {
            return base.to_string();
        }
        (2_u32..)
            .map(|n| format!("{base}_{n}"))
            .find(|cand| !taken(cand))
            .expect("some suffix is free")
    };
    let name_col = free_against("series", &[]);
    let value_col = free_against("value", &[name_col.as_str()]);
    let step_name = facts.free_step_name(&format!("{on}_unpivoted"), &on);

    let mut edits = Vec::new();
    for (mark_ordinal, mark) in &marks {
        edits.push(ChartEdit::SetMarkSource {
            plot: facts.path.clone(),
            mark_ordinal: *mark_ordinal,
            source: step_name.clone(),
        });
        let mut left_behind_keys: Vec<String> = Vec::new();
        if !matches!(mark.kind, MarkKind::LineY | MarkKind::Line) {
            edits.push(ChartEdit::ChangeMarkType {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                new_kind: MarkKind::LineY,
            });
            for edit in shelf_edit::leave_behind(facts.path, *mark_ordinal, mark, MarkKind::LineY) {
                if let ChartEdit::RemoveMarkOption { ref key, .. } = edit {
                    left_behind_keys.push(key.clone());
                }
                edits.push(edit);
            }
        }
        // Preserve an existing y summary (such as `{ sum: amount }`) over the
        // unpivoted value column (`unpivot_columns_preserves_y_summary_aggregate`).
        match mark.options.get("y") {
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { func, .. })) => {
                edits.push(ChartEdit::SetMarkOption {
                    plot: facts.path.clone(),
                    mark_ordinal: *mark_ordinal,
                    key: "y".to_string(),
                    value: SpecValue::Aggregate {
                        func: *func,
                        column: Some(value_col.clone()),
                    },
                });
            }
            _ => {
                edits.push(ChartEdit::SetChannel {
                    plot: facts.path.clone(),
                    mark_ordinal: *mark_ordinal,
                    channel: "y".to_string(),
                    column: value_col.clone(),
                });
            }
        }
        edits.push(ChartEdit::SetChannel {
            plot: facts.path.clone(),
            mark_ordinal: *mark_ordinal,
            channel: "stroke".to_string(),
            column: name_col.clone(),
        });
        if mark.options.contains_key("fill") && !left_behind_keys.iter().any(|k| k == "fill") {
            edits.push(ChartEdit::RemoveMarkOption {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                key: "fill".to_string(),
            });
        }
        if mark.options.contains_key("sort") && !left_behind_keys.iter().any(|k| k == "sort") {
            edits.push(ChartEdit::RemoveMarkOption {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                key: "sort".to_string(),
            });
        }
    }
    if plot.attributes.contains_key("yDomain") {
        edits.push(shelf_edit::unset_key(facts.spec, facts.path, "yDomain"));
    }
    // Remove a generated `yLabel` or `yTickFormat` belonging to the old `y`
    // column while keeping custom titles or formats the analyst set
    // (`unpivot_columns_clears_generated_y_label_and_keeps_custom`).
    if let Some(SpecValue::String(label)) = plot.attributes.get("yLabel") {
        let generated_unit = label.starts_with(&format!("{y_col} (")) && label.ends_with(')');
        if label == y_col || generated_unit {
            edits.push(shelf_edit::unset_key(facts.spec, facts.path, "yLabel"));
        }
    }
    if let Some(SpecValue::String(fmt)) = plot.attributes.get("yTickFormat") {
        let rule_fmt = facts
            .row(ShelfChannel::Y, crate::shelf::FORMAT_ROW)
            .and_then(|r| r.format.as_ref())
            .and_then(|f| f.rule.as_deref());
        if rule_fmt == Some(fmt.as_str()) {
            edits.push(shelf_edit::unset_key(facts.spec, facts.path, "yTickFormat"));
        }
    }
    if plot.attributes.contains_key("colorScale") {
        edits.push(shelf_edit::unset_key(facts.spec, facts.path, "colorScale"));
    }
    if plot.attributes.contains_key("colorDomain") {
        edits.push(shelf_edit::unset_key(facts.spec, facts.path, "colorDomain"));
    }
    if plot.attributes.contains_key("colorScheme") {
        edits.push(shelf_edit::unset_key(facts.spec, facts.path, "colorScheme"));
    }
    if !edit::colour_legend_covers(facts.spec, &facts.path.0) {
        edits.push(ChartEdit::AddColourLegend {
            plot: facts.path.clone(),
        });
    }
    let step = PendingOperation {
        long_name: "unpivot-table".to_string(),
        on,
        step_name,
        args: vec![
            (
                "columns".to_string(),
                serde_json::Value::Array(
                    measure_cols
                        .into_iter()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            ),
            (
                "name_column".to_string(),
                serde_json::Value::String(name_col),
            ),
            (
                "value_column".to_string(),
                serde_json::Value::String(value_col),
            ),
        ],
        note: "Adds a step: unpivot columns".to_string(),
        spine_summary: "unpivot columns".to_string(),
    };
    out.push(Outcome::writes(
        "unpivot-columns",
        "One line for each column",
        "unpivot melt wide long multiple lines series compare columns each column",
        Change::WithStep { step, edits },
    ));
}

/// Which channel [`top_five_other`] groups into top five plus `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopFiveTarget {
    /// The chart's band category axis (or colour when the chart has no band axis).
    Band,
    /// The chart's legend / colour category column.
    Colour,
}

/// Keep the top five categories by the chart's measure and group the rest as
/// `Other` (`derive-column`).
fn top_five_other(facts: &Facts<'_>, mode: TopFiveTarget, out: &mut Vec<Outcome>) {
    if facts.plot().is_none_or(has_projection) {
        return;
    }
    let Some((_, on)) = facts.single_source() else {
        return;
    };
    let Some(plot) = facts.plot() else {
        return;
    };
    let marks = facts.marks();
    let layer_ordinals: Vec<usize> = marks.iter().map(|(ord, _)| *ord).collect();
    if shares_crossfilter_with_other_marks(facts.spec, plot, &layer_ordinals) {
        return;
    }
    let Some((_, primary)) = marks.first() else {
        return;
    };
    let col_sql = |name: &str| {
        shelf_edit::find_column(facts.table, name)
            .map_or_else(|| quote_sql(name), ColumnProfile::sql_expr)
    };
    let agg_sql = |func: AggregateFunc, col: Option<&str>| -> String {
        match (func, col) {
            (AggregateFunc::Avg, Some(c)) => format!("avg({})", col_sql(c)),
            (AggregateFunc::Min, Some(c)) => format!("min({})", col_sql(c)),
            (AggregateFunc::Max, Some(c)) => format!("max({})", col_sql(c)),
            (AggregateFunc::Sum, Some(c)) => format!("sum({})", col_sql(c)),
            (AggregateFunc::Count, Some(c)) => format!("count({})", col_sql(c)),
            _ => "count(*)".to_string(),
        }
    };
    let rank_from_option = |opt: Option<&ValueOrParamRef<SpecValue>>| -> String {
        match opt {
            Some(ValueOrParamRef::Value(SpecValue::Aggregate { func, column, .. })) => {
                agg_sql(*func, column.as_deref())
            }
            Some(ValueOrParamRef::Value(SpecValue::Object(map))) if map.len() == 1 => {
                let (k, v) = map.iter().next().expect("len == 1");
                let col = match v {
                    SpecValue::String(c) if !c.is_empty() => Some(col_sql(c)),
                    _ => None,
                };
                match (k.as_str(), col) {
                    ("avg", Some(q)) => format!("avg({q})"),
                    ("min", Some(q)) => format!("min({q})"),
                    ("max", Some(q)) => format!("max({q})"),
                    ("sum", Some(q)) => format!("sum({q})"),
                    ("count", Some(q)) => format!("count({q})"),
                    _ => "count(*)".to_string(),
                }
            }
            Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
                if let Some((func, col)) = computed.as_simple_aggregate() {
                    agg_sql(func, col.as_deref())
                } else if let Some((path, _)) = computed.as_struct_field() {
                    let name = path.join(".");
                    if !shelf_edit::holds_no_numbers(&name, facts.table) {
                        format!("sum({})", col_sql(&name))
                    } else {
                        "count(*)".to_string()
                    }
                } else {
                    "count(*)".to_string()
                }
            }
            Some(ValueOrParamRef::Value(SpecValue::String(c)))
                if !shelf_edit::holds_no_numbers(c, facts.table) =>
            {
                format!("sum({})", col_sql(c))
            }
            _ => "count(*)".to_string(),
        }
    };

    let band_target = primary
        .kind
        .band_aggregate_axes()
        .and_then(|(value_key, band_key)| {
            let channel = if band_key == "x" {
                ShelfChannel::X
            } else {
                ShelfChannel::Y
            };
            facts
                .profile(channel)
                .filter(|p| p.distinct > 5 && !p.name.ends_with("_top_5"))
                .map(|p| {
                    let rank = rank_from_option(primary.options.get(value_key));
                    (band_key, p.name.clone(), rank)
                })
        });
    let colour_target = facts
        .profile(ShelfChannel::Colour)
        .filter(|p| {
            p.distinct > 5
                && !p.name.ends_with("_top_5")
                && shelf_edit::holds_no_numbers(&p.name, facts.table)
        })
        .map(|p| {
            let colour_key = ["stroke", "fill"]
                .into_iter()
                .find(|k| {
                    shelf_edit::column_name_of(primary, k).as_deref() == Some(p.name.as_str())
                })
                .unwrap_or("fill");
            let value_key = primary
                .kind
                .band_aggregate_axes()
                .map(|(v, _)| v)
                .unwrap_or(match primary.kind {
                    MarkKind::LineX | MarkKind::AreaX => "x",
                    _ => "y",
                });
            let rank = rank_from_option(primary.options.get(value_key));
            (colour_key, p.name.clone(), rank)
        });

    let (target, separate_colour) = match mode {
        TopFiveTarget::Band => {
            if band_target.is_some() {
                (band_target, false)
            } else {
                let distinct_from_band = primary.kind.band_aggregate_axes().is_some();
                (colour_target, distinct_from_band)
            }
        }
        TopFiveTarget::Colour => {
            let Some(colour) = colour_target else {
                return;
            };
            let same_as_band = band_target
                .as_ref()
                .is_some_and(|(_, band_col, _)| band_col == &colour.1);
            if same_as_band {
                (band_target, false)
            } else {
                let distinct_from_band = primary.kind.band_aggregate_axes().is_some();
                (Some(colour), distinct_from_band)
            }
        }
    };
    let Some((cat_channel, cat_col, rank_expr)) = target else {
        return;
    };
    let step_name = facts.free_step_name(&format!("{on}_top_five"), &on);
    let new_col = facts.free_column_name(&format!("{cat_col}_top_5"), &[]);
    let q_cat = col_sql(&cat_col);
    let q_on = quote_sql(&on);
    let top = format!(
        "SELECT {q_cat} FROM {q_on} WHERE {q_cat} IS NOT NULL GROUP BY 1 ORDER BY {rank_expr} DESC, {q_cat} ASC LIMIT 5"
    );
    // A category of the table's own may be called Other and be one of the five,
    // and the rest folded under its name would be counted in its bar. Of six
    // names one is free, since five are kept.
    let names = ["Other", "Other (the rest)"]
        .into_iter()
        .map(str::to_string)
        .chain((2..=5).map(|n| format!("Other (the rest {n})")))
        .enumerate()
        .map(|(i, name)| format!("({i}, '{name}')"))
        .collect::<Vec<_>>()
        .join(", ");
    let expr = format!(
        "CASE WHEN {q_cat} IS NULL THEN NULL \
         WHEN {q_cat} IN ({top}) THEN CAST({q_cat} AS VARCHAR) \
         ELSE (SELECT free.name FROM (VALUES {names}) AS free(place, name) \
         WHERE free.name NOT IN (SELECT CAST(kept.value AS VARCHAR) FROM ({top}) AS kept(value)) \
         ORDER BY free.place LIMIT 1) END"
    );
    let mut edits = Vec::new();
    let mut colour_moved = matches!(cat_channel, "fill" | "stroke");
    for (mark_ordinal, mark) in &marks {
        edits.push(ChartEdit::SetMarkSource {
            plot: facts.path.clone(),
            mark_ordinal: *mark_ordinal,
            source: step_name.clone(),
        });
        edits.push(ChartEdit::SetChannel {
            plot: facts.path.clone(),
            mark_ordinal: *mark_ordinal,
            channel: cat_channel.to_string(),
            column: new_col.clone(),
        });
        // A bar coloured by the same category follows the grouped column so it
        // does not split the `Other` bar back into the dropped categories.
        for key in ["fill", "stroke"] {
            if key != cat_channel
                && shelf_edit::column_name_of(mark, key).as_deref() == Some(cat_col.as_str())
            {
                colour_moved = true;
                edits.push(ChartEdit::SetChannel {
                    plot: facts.path.clone(),
                    mark_ordinal: *mark_ordinal,
                    channel: key.to_string(),
                    column: new_col.clone(),
                });
            }
        }
    }
    // Clear any listed or pinned domain written for the old category or colour
    // column so the grouped `Other` category has a slot on the axis and legend
    // (`top_five_other_clears_listed_domains_and_draws_other_bar`).
    let band_axis = match cat_channel {
        "x" => Some(brightfield_spec::layout::PlotAxis::X),
        "y" => Some(brightfield_spec::layout::PlotAxis::Y),
        _ => None,
    };
    if let Some(axis) = band_axis {
        let mut scratch = facts.spec.clone();
        if let Ok(domain_edits) = shelf_edit::put_range_to_auto(&mut scratch, facts.path, axis) {
            edits.extend(domain_edits);
        }
    }
    if colour_moved
        && (matches!(
            plot.attributes.get("colorDomain"),
            Some(SpecValue::Array(_))
        ) || matches!(
            plot.attributes.get("colorDomain"),
            Some(SpecValue::String(word)) if word == "Fixed"
        ))
    {
        edits.push(shelf_edit::unset_key(facts.spec, facts.path, "colorDomain"));
    }
    let (id, label) = if separate_colour {
        ("top-five-colours", "Top five colours and the rest as Other")
    } else {
        ("top-five-other", "Top five and the rest as Other")
    };
    let step = PendingOperation {
        long_name: "derive-column".to_string(),
        on,
        step_name,
        args: vec![
            ("column".to_string(), serde_json::Value::String(new_col)),
            ("expression".to_string(), serde_json::Value::String(expr)),
        ],
        note: "Adds a step: group outside the top five as Other".to_string(),
        spine_summary: "top five and Other".to_string(),
    };
    out.push(Outcome::writes(
        id,
        label,
        "top 5 five other lump group rest fewer categories colour legend",
        Change::WithStep { step, edits },
    ));
}

/// The value channel and numeric column whose zeros can be cleared or filtered
/// out, when zero falls inside the column's actual range.
fn zero_value_channel(facts: &Facts<'_>) -> Option<(ShelfChannel, &'static str, String)> {
    let plot = facts.plot().filter(|p| !has_projection(p))?;
    let marks = facts.marks();
    let (_, primary) = marks.first()?;
    let (channel, key) = match primary.kind {
        MarkKind::BarX | MarkKind::LineX | MarkKind::AreaX => (ShelfChannel::X, "x"),
        _ => (ShelfChannel::Y, "y"),
    };
    let binding = match channel {
        ShelfChannel::X => &facts.channels.x,
        _ => &facts.channels.y,
    };
    let col = binding.column()?;
    if shelf_edit::holds_no_numbers(col, facts.table) || col.ends_with("_without_zeros") {
        return None;
    }
    // Check that the mark actually binds this column on `key` (not a bin/count).
    let valid_opt = matches!(
        primary.options.get(key),
        Some(ValueOrParamRef::Value(
            SpecValue::String(_)
                | SpecValue::Aggregate {
                    column: Some(_),
                    ..
                }
        ))
    );
    if !valid_opt {
        return None;
    }
    let profile = facts.table.iter().find(|p| p.name == col)?;
    let min = profile.min.as_deref()?.parse::<f64>().ok()?;
    let max = profile.max.as_deref()?.parse::<f64>().ok()?;
    if min <= 0.0 && max >= 0.0 {
        let _ = plot;
        Some((channel, key, col.to_string()))
    } else {
        None
    }
}

/// Clear zeros (`derive-column` with `NULLIF(col, 0)`) and leave zeros out
/// (`filter-rows` with `col IS DISTINCT FROM 0`).
fn zero_outcomes(facts: &Facts<'_>, out: &mut Vec<Outcome>) {
    let Some((_, on)) = facts.single_source() else {
        return;
    };
    if on.ends_with("_no_zeros") || on.contains("_no_zeros_") {
        return;
    }
    let Some((_, val_key, val_col)) = zero_value_channel(facts) else {
        return;
    };
    let Some(plot) = facts.plot() else {
        return;
    };
    let marks = facts.marks();
    let layer_ordinals: Vec<usize> = marks.iter().map(|(ord, _)| *ord).collect();
    let linked_elsewhere = shares_crossfilter_with_other_marks(facts.spec, plot, &layer_ordinals);
    let q_col = quote_sql(&val_col);

    // 1. Clear zeros -> NULL (keeps rows, leaves a gap in a line). Skipped when
    //    the plot shares a crossfilter selection with sibling marks because
    //    binding `<col>_without_zeros` would publish clauses absent from their
    //    table.
    if !linked_elsewhere {
        let clear_step_name = facts.free_step_name(&format!("{on}_clear_zeros"), &on);
        let clear_col = facts.free_column_name(&format!("{val_col}_without_zeros"), &[]);
        let mut clear_edits = Vec::new();
        for (mark_ordinal, mark) in &marks {
            clear_edits.push(ChartEdit::SetMarkSource {
                plot: facts.path.clone(),
                mark_ordinal: *mark_ordinal,
                source: clear_step_name.clone(),
            });
            match mark.options.get(val_key) {
                Some(ValueOrParamRef::Value(SpecValue::Aggregate { func, .. })) => {
                    clear_edits.push(ChartEdit::SetMarkOption {
                        plot: facts.path.clone(),
                        mark_ordinal: *mark_ordinal,
                        key: val_key.to_string(),
                        value: SpecValue::Aggregate {
                            func: *func,
                            column: Some(clear_col.clone()),
                        },
                    });
                }
                _ => {
                    clear_edits.push(ChartEdit::SetChannel {
                        plot: facts.path.clone(),
                        mark_ordinal: *mark_ordinal,
                        channel: val_key.to_string(),
                        column: clear_col.clone(),
                    });
                }
            }
        }
        let clear_step = PendingOperation {
            long_name: "derive-column".to_string(),
            on: on.clone(),
            step_name: clear_step_name,
            args: vec![
                ("column".to_string(), serde_json::Value::String(clear_col)),
                (
                    "expression".to_string(),
                    serde_json::Value::String(format!("NULLIF({q_col}, 0)")),
                ),
            ],
            note: "Adds a step: clear zeros to empty values".to_string(),
            spine_summary: "clear zeros".to_string(),
        };
        out.push(Outcome::writes(
            "clear-zeros",
            "Clear zeros",
            "zero 0 null missing gap break closed days empty blank",
            Change::WithStep {
                step: clear_step,
                edits: clear_edits,
            },
        ));
    }

    // 2. Leave zeros out -> filter rows where column is distinct from 0, so
    //    empty (NULL) rows stay intact (`leave_zeros_out_keeps_null_rows`).
    let filter_step_name = facts.free_step_name(&format!("{on}_no_zeros"), &on);
    let filter_edits: Vec<ChartEdit> = marks
        .iter()
        .map(|(mark_ordinal, _)| ChartEdit::SetMarkSource {
            plot: facts.path.clone(),
            mark_ordinal: *mark_ordinal,
            source: filter_step_name.clone(),
        })
        .collect();
    let filter_step = PendingOperation {
        long_name: "filter-rows".to_string(),
        on,
        step_name: filter_step_name,
        args: vec![(
            "where".to_string(),
            serde_json::Value::String(format!("{q_col} IS DISTINCT FROM 0")),
        )],
        note: "Adds a step: filter out zero rows".to_string(),
        spine_summary: "leave zeros out".to_string(),
    };
    out.push(Outcome::writes(
        "leave-zeros-out",
        "Leave zeros out",
        "zero 0 filter drop remove exclude closed days hide",
        Change::WithStep {
            step: filter_step,
            edits: filter_edits,
        },
    ));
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
    let marks = facts.marks();
    for p in facts.offered() {
        let on_stroke = marks.iter().any(|(_, m)| {
            shelf_edit::column_name_of(m, "stroke").as_deref() == Some(p.name.as_str())
        });
        if held == Some(p.name.as_str())
            || on_stroke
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
pub(crate) fn mark_words(kind: MarkKind) -> (String, &'static str) {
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
        top_five_other(facts, TopFiveTarget::Band, out);
    }
    if channel == ShelfChannel::Y {
        unpivot_columns(facts, out);
    }
    if zero_value_channel(facts).is_some_and(|(ch, _, _)| ch == channel) {
        zero_outcomes(facts, out);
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
    top_five_other(facts, TopFiveTarget::Colour, out);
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
