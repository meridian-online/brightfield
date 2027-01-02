//! Small multiples: the values a plot is split by, and where its panels sit.
//!
//! A plot whose marks name `fx` or `fy` is drawn as a grid of panels, one per
//! value, that share one x scale and one y scale. The scales are inferred over
//! every panel's rows and place the FIRST panel; every other panel is that
//! picture moved by a whole number of steps, so two panels cannot disagree
//! about where a value is. `crate::scene` draws the grid this describes.

mod names;
mod spacing;

use std::collections::BTreeMap;

use arrow::array::{Array, UInt32Array};
use arrow::compute::take_record_batch;
use arrow::record_batch::RecordBatch;
use brightfield_spec::layout::{
    AxesSettings, AxisSettings, FacetSettings, FacetSideSettings, FacetValue, FixedDomains,
    FrameEdge, MarkFacets, TickCounts,
};
use kurbo::{Rect, Vec2};

use crate::layout::{ChartLayout, Margins};
use crate::mark::format_band_tick_label;

pub(crate) use names::{as_drawn, name_room, NameLine, NamePlaces};
pub use spacing::Refused;

/// The least width and height a panel is drawn at, in pixels. Below it a panel
/// has no room for two tick labels or a mark's shape, so the panels past the
/// ones that fit are left out and counted ([`FacetGrid::left_out`]).
const MIN_PANEL: (f64, f64) = (40.0, 30.0);

/// The gap between two panels, as a share of a panel's slot, and the pixels it
/// is held between.
const GAP_SHARE: f64 = 0.1;
const GAP_BOUNDS: (f64, f64) = (8.0, 24.0);

/// The top margin a row of panel names needs, and the clearance between a name
/// and the panels it names.
const NAME_ROW: f64 = 18.0;
pub(crate) const NAME_GAP: f64 = 6.0;

/// The most of a plot's width the names beside its rows take. A longer name is
/// cut short with an ellipsis.
const NAME_COLUMN_SHARE: f64 = 0.25;

/// The pixels one tick label is given along each axis of a panel, which is
/// what bounds how many ticks a small panel asks for.
const TICK_ROOM: (f64, f64) = (45.0, 24.0);

/// One value a plot is split by: what orders it and what names it.
///
/// Numbers come first, by value, then everything else by its label, then the
/// rows with no value: Observable Plot's order for an ordinal axis.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum FacetKey {
    /// A number, as bits that order as the number does.
    Number(i64),
    /// Text, a day or a true/false, by its label.
    Label(String),
    /// No value.
    Missing,
}

impl FacetKey {
    fn number(value: f64) -> Self {
        // The total order of IEEE 754: flip the magnitude of a negative.
        let bits = (if value == 0.0 { 0.0 } else { value }).to_bits() as i64;
        Self::Number(bits ^ ((((bits >> 63) as u64) >> 1) as i64))
    }
}

/// The values on one side of the split, in the order their panels are drawn.
type FacetSide = Vec<(FacetKey, String)>;

/// The value among `side` that is spelt `name`, for one written in a file: a
/// number written for a column of text, or text for one of numbers.
fn spelt<'a>(
    side: impl IntoIterator<Item = (&'a FacetKey, &'a String)>,
    name: &str,
) -> Option<&'a FacetKey> {
    side.into_iter()
        .find(|(key, held)| **key != FacetKey::Missing && *held == name)
        .map(|(key, _)| key)
}

/// Each row's value of `column`, or `None` for a batch with no such column.
fn row_keys(batch: &RecordBatch, column: &str) -> Option<Vec<(FacetKey, String)>> {
    let col = batch.column(batch.schema().index_of(column).ok()?);
    let missing = || (FacetKey::Missing, "(no value)".to_string());
    if let Some(numbers) = crate::mark::number_labels(col.as_ref()) {
        let values = crate::mark::array_as_f64(col.as_ref())?;
        return Some(
            values
                .into_iter()
                .zip(numbers)
                .map(|(value, label)| match (value, label) {
                    (Some(value), Some(label)) if value.is_finite() => {
                        (FacetKey::number(value), label)
                    }
                    _ => missing(),
                })
                .collect(),
        );
    }
    let labels = crate::mark::column_as_labels(batch, column).unwrap_or_else(|| {
        // A type the marks print no label for, such as a timestamp.
        (0..col.len())
            .map(|i| {
                (!col.is_null(i))
                    .then(|| arrow::util::display::array_value_to_string(col, i).ok())
                    .flatten()
            })
            .collect()
    });
    Some(
        labels
            .into_iter()
            .map(|label| match label {
                Some(label) if label.is_empty() => (FacetKey::Label(label), "(empty)".to_string()),
                Some(label) => (FacetKey::Label(label.clone()), label),
                None => missing(),
            })
            .collect(),
    )
}

/// Each row's value of `column` as the panels it splits a plot into are named,
/// or `None` for a batch with no such column.
pub(crate) fn row_names(batch: &RecordBatch, column: &str) -> Option<Vec<String>> {
    let keys = row_keys(batch, column)?;
    Some(keys.into_iter().map(|(_, name)| name).collect())
}

/// Which panel each of `batch`'s rows is in, as a number the rows of one panel
/// share. A column the batch does not have tells no rows apart.
pub(crate) fn row_panels(batch: &RecordBatch, facets: &MarkFacets) -> Vec<usize> {
    let sides: Vec<Vec<(FacetKey, String)>> = facets
        .columns()
        .into_iter()
        .filter_map(|column| row_keys(batch, column))
        .collect();
    let mut seen: BTreeMap<Vec<&FacetKey>, usize> = BTreeMap::new();
    (0..batch.num_rows())
        .map(|row| {
            let panel = sides.iter().map(|side| &side[row].0).collect();
            let next = seen.len();
            *seen.entry(panel).or_insert(next)
        })
        .collect()
}

/// The first of `facets`' columns that `batch` does not have, with the key that
/// names it. Such a layer has no panel to go in and is not drawn, so nothing
/// that reads a layer under the pointer may read it either.
#[must_use]
pub fn missing_split_column<'a>(
    batch: &RecordBatch,
    facets: &'a MarkFacets,
) -> Option<(&'static str, &'a str)> {
    let schema = batch.schema();
    [("fx", &facets.fx), ("fy", &facets.fy)]
        .into_iter()
        .filter_map(|(key, column)| Some((key, column.as_deref()?)))
        .find(|(_, column)| schema.index_of(column).is_err())
}

/// The values a plot is split by, measured over the whole table by a plot
/// drawn from a sample: a value every one of whose rows the sample left out
/// still has a panel. Each batch is one column of the values in the type the
/// rows hold them in, so both are named by `row_keys` and spelt alike.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeasuredFacets {
    /// The `fx` columns' values.
    pub fx: Vec<RecordBatch>,
    /// The `fy` columns' values.
    pub fy: Vec<RecordBatch>,
}

/// The panels a plot had when it was first drawn, for a plot whose `fxDomain` or
/// `fyDomain` is `Fixed`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeldPanels {
    fx: Option<FacetSide>,
    fy: Option<FacetSide>,
}

impl HeldPanels {
    /// Hold the panels `values` drew, on each side `fixed` asks for, unless that
    /// side holds some already.
    pub fn capture(&mut self, values: &FacetValues, fixed: FixedDomains) {
        let measured = &values.measured;
        for (asked, slot, side) in [
            (fixed.fx, &mut self.fx, &measured.fx),
            (fixed.fy, &mut self.fy, &measured.fy),
        ] {
            if asked && slot.is_none() {
                slot.clone_from(side);
            }
        }
    }
}

/// The values a plot is split by: `fx` across, `fy` down.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FacetValues {
    fx: Option<FacetSide>,
    fy: Option<FacetSide>,
    /// The sides before the plot's settings ordered them, which is what a fixed
    /// domain holds.
    measured: HeldPanels,
    settings: FacetSettings,
    places: NamePlaces,
}

impl FacetValues {
    /// The values the layers' rows hold, with the ones a sample left out put
    /// back from `measured`. `None` for a plot no layer splits.
    #[must_use]
    pub fn of<'a>(
        layers: impl IntoIterator<Item = (&'a RecordBatch, &'a MarkFacets)>,
        measured: &MeasuredFacets,
    ) -> Option<Self> {
        Self::settled(
            layers,
            measured,
            FacetSettings::default(),
            &HeldPanels::default(),
        )
    }

    /// [`Self::of`] with the panels `settings` ask for, in the order they ask:
    /// the ones listed, or the ones `held` since the plot was first drawn. A side
    /// that lists or holds its panels has them when no row is left in any.
    #[must_use]
    pub fn settled<'a>(
        layers: impl IntoIterator<Item = (&'a RecordBatch, &'a MarkFacets)>,
        measured: &MeasuredFacets,
        settings: FacetSettings,
        held: &HeldPanels,
    ) -> Option<Self> {
        let (mut fx, mut fy) = (None, None);
        let mut written = Vec::new();
        for (batch, facets) in layers {
            if facets.are_written() {
                written.push((batch, facets));
                continue;
            }
            for (column, side) in [(&facets.fx, &mut fx), (&facets.fy, &mut fy)] {
                let Some(keys) = column.as_deref().and_then(|c| row_keys(batch, c)) else {
                    continue;
                };
                let side = side.get_or_insert_with(BTreeMap::new);
                for (key, label) in keys {
                    side.entry(key).or_insert(label);
                }
            }
        }
        for (side, measured) in [(&mut fx, &measured.fx), (&mut fy, &measured.fy)] {
            let Some(side) = side else { continue };
            for batch in measured {
                let schema = batch.schema();
                let Some(column) = schema.fields().first() else {
                    continue;
                };
                for (key, label) in row_keys(batch, column.name()).unwrap_or_default() {
                    side.entry(key).or_insert(label);
                }
            }
        }
        // A frame's value is the one of that name the rows hold, or a panel of
        // its own where none does.
        for (batch, facets) in written {
            for (column, side) in [(&facets.fx, &mut fx), (&facets.fy, &mut fy)] {
                let Some(keys) = column.as_deref().and_then(|c| row_keys(batch, c)) else {
                    continue;
                };
                let side = side.get_or_insert_with(BTreeMap::new);
                for (key, label) in keys {
                    if !side.contains_key(&key) && spelt(&*side, &label).is_none() {
                        side.insert(key, label);
                    }
                }
            }
        }
        // A side with no value at all (every layer's batch is empty) splits
        // nothing, unless its panels are listed or held.
        let settle = |rows: Option<BTreeMap<FacetKey, String>>,
                      held: &Option<FacetSide>,
                      settings: &FacetSideSettings| {
            let rows: FacetSide = rows?.into_iter().collect();
            let measured = held.clone().unwrap_or(rows);
            let mut drawn = match &settings.panels {
                Some(listed) => listed_side(listed, &measured),
                None => measured.clone(),
            };
            // A range written from right to left turns the panels round too.
            if settings.reverse != settings.range.is_some_and(|(from, to)| from > to) {
                drawn.reverse();
            }
            (!drawn.is_empty()).then_some((measured, drawn))
        };
        let (held_fx, fx) = settle(fx, &held.fx, &settings.x).unzip();
        let (held_fy, fy) = settle(fy, &held.fy, &settings.y).unzip();
        (fx.is_some() || fy.is_some()).then_some(Self {
            fx,
            fy,
            measured: HeldPanels {
                fx: held_fx,
                fy: held_fy,
            },
            settings,
            places: NamePlaces::default(),
        })
    }

    /// These values where `axisFx` and `axisFy` marks draw the names `marked`
    /// says they do: a side that writes no `Axis` of its own leaves them to the
    /// mark, with the mark's own settings.
    #[must_use]
    pub fn beside_marks(mut self, marked: (bool, bool)) -> Self {
        for (side, marked) in [
            (&mut self.settings.x, marked.0),
            (&mut self.settings.y, marked.1),
        ] {
            if marked && side.axis.side.is_none() {
                side.axis = AxisSettings {
                    side: None,
                    grid: side.axis.grid,
                    // The gridlines follow the plot's own ticks.
                    ticks: side.axis.ticks.clone(),
                    tick_spacing: side.axis.tick_spacing,
                    ..AxisSettings::default()
                };
            }
        }
        self
    }

    /// These values with their names on the side the plot's axes leave them, or
    /// the side the plot writes. Observable Plot puts them opposite an axis that
    /// is above the panels or at their right, and beyond one that is on both
    /// sides. `drawn` says whether the x axis is drawn, and the y
    /// ([`crate::scene::axes_drawn`]).
    #[must_use]
    pub fn beside_axes(mut self, axes: &AxesSettings, drawn: (bool, bool)) -> Self {
        self.places = NamePlaces::beside((&self.settings.x, &self.settings.y), axes, drawn);
        self
    }

    /// `margins` with room for the panels' names: a row for `fx` and a column for
    /// `fy`, on the sides they stand ([`Self::beside_axes`]), and no less than
    /// the plot's `facetMargin` settings. A wider margin the file declared is
    /// kept.
    #[must_use]
    pub fn grow_margins(&self, margins: Margins, width: f64) -> Margins {
        let least = self.settings.margins;
        let beside = |edge| self.down_depth(edge, width);
        Margins {
            top: margins.top.max(self.names_height()).max(least.top),
            right: margins.right.max(beside(FrameEdge::Right)).max(least.right),
            bottom: margins.bottom.max(self.names_below()).max(least.bottom),
            left: margins.left.max(beside(FrameEdge::Left)).max(least.left),
        }
    }

    /// The width the `fy` names take at `edge`, on a chart `width` pixels wide.
    fn down_depth(&self, edge: FrameEdge, width: f64) -> f64 {
        let Some(side) = &self.fy else { return 0.0 };
        let line = self.places.down.iter().find(|line| line.edge == edge);
        line.map_or(0.0, |line| {
            line.depth(&self.settings.y, &labels(side, &self.settings.y), width)
        })
    }

    /// The height the `fx` names take at `edge`. A chart's height is not known
    /// where the margins are worked out, so a turned name is cut to a share of
    /// the height the plot declares.
    fn across_depth(&self, edge: FrameEdge) -> f64 {
        let Some(side) = &self.fx else { return 0.0 };
        let line = self.places.across.iter().find(|line| line.edge == edge);
        line.map_or(0.0, |line| {
            let names = labels(side, &self.settings.x);
            line.depth(&self.settings.x, &names, self.settings.declared.1)
        })
    }

    /// The height the `fx` names take above the panels; 0 for a plot split only
    /// down the page, and for one whose names stand below or are not drawn.
    #[must_use]
    pub fn names_height(&self) -> f64 {
        self.across_depth(FrameEdge::Top)
    }

    /// The height the `fx` names take below the panels, where an axis above them
    /// leaves theirs there or the plot puts them there; 0 for other plots.
    #[must_use]
    pub fn names_below(&self) -> f64 {
        self.across_depth(FrameEdge::Bottom)
    }

    /// How many panels the plot is split into, across and down.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let count = |side: &Option<FacetSide>| side.as_ref().map_or(1, Vec::len);
        (count(&self.fx), count(&self.fy))
    }
}

/// Where a split plot's panels sit: a grid of equal panels inside the plot
/// area of the plot's own layout, or where its settings put them.
#[derive(Debug, Clone)]
pub struct FacetGrid {
    values: FacetValues,
    outer: ChartLayout,
    /// The top left corner of the first panel.
    start: kurbo::Point,
    drawn: (usize, usize),
    size: (f64, f64),
    gap: (f64, f64),
    refused: (Refused, Refused),
}

impl FacetGrid {
    /// Lay `values`' panels out inside `outer`'s plot area. When they do not
    /// all fit, the first that do are laid out.
    #[must_use]
    pub fn new(mut values: FacetValues, outer: ChartLayout) -> Self {
        let (across, down) = values.counts();
        // A side the plot is not split along has one panel, the whole plot area.
        let (one_across, one_down) = (values.fx.is_none(), values.fy.is_none());
        let whole = FacetSideSettings::default();
        let side = |settings, one: bool| if one { &whole } else { settings };
        let x = spacing::line(
            side(&values.settings.x, one_across),
            across,
            (outer.plot_x_start(), outer.plot_x_end()),
            outer.width,
            MIN_PANEL.0,
        );
        let y = spacing::line(
            side(&values.settings.y, one_down),
            down,
            (outer.plot_y_start(), outer.plot_y_end()),
            outer.height,
            MIN_PANEL.1,
        );
        // A range not used turns no panels round.
        let backwards = |side: &FacetSideSettings| side.range.is_some_and(|(a, b)| a > b);
        if let Some(fx) = values.fx.as_mut().filter(|_| x.refused.ends) {
            if backwards(&values.settings.x) {
                fx.reverse();
            }
        }
        if let Some(fy) = values.fy.as_mut().filter(|_| y.refused.ends) {
            if backwards(&values.settings.y) {
                fy.reverse();
            }
        }
        Self {
            values,
            outer,
            start: kurbo::Point::new(x.start, y.start),
            drawn: (x.drawn, y.drawn),
            size: (x.size, y.size),
            gap: (x.gap, y.gap),
            refused: (x.refused, y.refused),
        }
    }

    /// The whole plot's layout, whose margins hold the titles and the names.
    #[must_use]
    pub fn outer(&self) -> &ChartLayout {
        &self.outer
    }

    /// Which side of the panels their names stand.
    pub(crate) fn name_places(&self) -> &NamePlaces {
        &self.values.places
    }

    /// What the plot writes for its small charts.
    pub(crate) fn settings(&self) -> &FacetSettings {
        &self.values.settings
    }

    /// How many panels are drawn, across and down.
    #[must_use]
    pub fn drawn(&self) -> (usize, usize) {
        self.drawn
    }

    /// `(drawn, asked for)` when some panels did not fit.
    #[must_use]
    pub fn left_out(&self) -> Option<(usize, usize)> {
        let (across, down) = self.values.counts();
        let (total, drawn) = (across * down, self.drawn.0 * self.drawn.1);
        (drawn < total).then_some((drawn, total))
    }

    /// The settings the columns and the rows were placed without.
    #[must_use]
    pub fn refused(&self) -> (Refused, Refused) {
        self.refused
    }

    /// The gap between two panels, across and down.
    pub(crate) fn gap(&self) -> (f64, f64) {
        self.gap
    }

    /// How far the panel at `column`, `row` is from the first.
    #[must_use]
    pub fn offset(&self, column: usize, row: usize) -> Vec2 {
        Vec2::new(
            column as f64 * (self.size.0 + self.gap.0),
            row as f64 * (self.size.1 + self.gap.1),
        )
    }

    /// The panel at `column`, `row`, in the plot's own pixels.
    #[must_use]
    pub fn panel_rect(&self, column: usize, row: usize) -> Rect {
        let origin = self.start + self.offset(column, row);
        Rect::from_origin_size(origin, self.size)
    }

    /// The layout whose plot area is the panel at `column`, `row`.
    #[must_use]
    pub fn panel_layout(&self, column: usize, row: usize) -> ChartLayout {
        let rect = self.panel_rect(column, row);
        ChartLayout::with_margins_and_insets(
            self.outer.width,
            self.outer.height,
            Margins {
                top: rect.y0,
                right: self.outer.width - rect.x1,
                bottom: self.outer.height - rect.y1,
                left: rect.x0,
            },
            self.outer.insets.fit_in(rect.width(), rect.height()),
        )
    }

    /// The tick counts a panel has room for, no more than the plot asked for.
    #[must_use]
    pub fn tick_counts(&self, asked: TickCounts) -> TickCounts {
        let fit =
            |len: f64, room: f64, asked: usize| Some(asked.min(((len / room) as usize).max(2)));
        TickCounts {
            x: fit(self.size.0, TICK_ROOM.0, asked.x_target()),
            y: fit(self.size.1, TICK_ROOM.1, asked.y_target()),
        }
    }

    /// The names drawn above the columns, left to right; empty when the plot
    /// is not split across.
    #[must_use]
    pub fn column_names(&self) -> Vec<&str> {
        names(self.values.fx.as_ref(), self.drawn.0)
    }

    /// The names drawn beside the rows, top to bottom; empty when the plot is
    /// not split down.
    #[must_use]
    pub fn row_names(&self) -> Vec<&str> {
        names(self.values.fy.as_ref(), self.drawn.1)
    }

    /// `batch`'s rows by the panel they are drawn in: each panel's column and
    /// row in the grid, the rows, and their places in `batch`. A layer split
    /// one way only is in every panel of its column or row.
    pub(crate) fn split(&self, batch: &RecordBatch, facets: &MarkFacets) -> Vec<PanelRows> {
        let places = |column: &Option<String>, side: &Option<FacetSide>, drawn: usize| {
            let keys = row_keys(batch, column.as_deref()?)?;
            let at: BTreeMap<&FacetKey, usize> = side
                .as_ref()?
                .iter()
                .map(|(key, _)| key)
                .zip(0..drawn)
                .collect();
            let held = |key: &FacetKey, name: &str| {
                if !facets.are_written() || side.iter().flatten().any(|(k, _)| k == key) {
                    return at.get(key).copied();
                }
                let side = side.iter().flatten().map(|(key, name)| (key, name));
                at.get(spelt(side, name)?).copied()
            };
            let of_rows = keys.iter().map(|(key, name)| held(key, name));
            Some(of_rows.collect::<Vec<_>>())
        };
        let xs = places(&facets.fx, &self.values.fx, self.drawn.0);
        let ys = places(&facets.fy, &self.values.fy, self.drawn.1);
        let mut rows: BTreeMap<(usize, usize), Vec<u32>> = BTreeMap::new();
        for i in 0..batch.num_rows() {
            // `None`: the layer names no column here. `Some(None)`: its value's
            // panel did not fit.
            let (x, y) = (xs.as_ref().map(|v| v[i]), ys.as_ref().map(|v| v[i]));
            if x == Some(None) || y == Some(None) {
                continue;
            }
            let at = (x.flatten().unwrap_or(0), y.flatten().unwrap_or(0));
            rows.entry(at).or_default().push(i as u32);
        }
        rows.into_iter()
            .filter_map(|((column, row), rows)| {
                let rows = UInt32Array::from(rows);
                Some(PanelRows {
                    column: xs.is_some().then_some(column),
                    row: ys.is_some().then_some(row),
                    batch: take_record_batch(batch, &rows).ok()?,
                    rows: rows.values().iter().map(|&r| r as usize).collect(),
                })
            })
            .collect()
    }
}

/// One panel's share of a layer's rows ([`FacetGrid::split`]).
pub(crate) struct PanelRows {
    /// The grid column the rows are drawn in; `None` when they are not split across.
    pub column: Option<usize>,
    /// The grid row the rows are drawn in; `None` when they are not split down.
    pub row: Option<usize>,
    /// The rows.
    pub batch: RecordBatch,
    /// Where each was in the layer's own batch.
    pub rows: Vec<usize>,
}

impl PanelRows {
    /// Whether these rows are drawn in the panel at `column`, `row`.
    pub fn drawn_at(&self, column: usize, row: usize) -> bool {
        self.column.is_none_or(|c| c == column) && self.row.is_none_or(|r| r == row)
    }
}

fn names(side: Option<&FacetSide>, drawn: usize) -> Vec<&str> {
    side.map(|side| {
        side.iter()
            .take(drawn)
            .map(|(_, name)| name.as_str())
            .collect()
    })
    .unwrap_or_default()
}

/// A side's names as they are printed.
fn labels(side: &FacetSide, settings: &FacetSideSettings) -> Vec<String> {
    side.iter()
        .map(|(_, name)| format_band_tick_label(name, &settings.axis))
        .collect()
}

/// The panels `listed` ask for, in its order, each named as the rows of
/// `measured` name it. One no row holds has a panel with nothing in it, and one
/// listed twice has one panel.
fn listed_side(listed: &[FacetValue], measured: &FacetSide) -> FacetSide {
    let at: BTreeMap<&FacetKey, &str> = measured
        .iter()
        .map(|(k, name)| (k, name.as_str()))
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    listed
        .iter()
        .map(|value| {
            let (key, name) = match value {
                FacetValue::Number(n) => (FacetKey::number(*n), n.to_string()),
                FacetValue::Text(text) if text.is_empty() => {
                    (FacetKey::Label(String::new()), "(empty)".to_string())
                }
                FacetValue::Text(text) => (FacetKey::Label(text.clone()), text.clone()),
                FacetValue::Missing => (FacetKey::Missing, "(no value)".to_string()),
            };
            if let Some(name) = at.get(&key) {
                return (key, (*name).to_string());
            }
            let rows = measured.iter().map(|(key, name)| (key, name));
            match spelt(rows, &name) {
                Some(held) if key != FacetKey::Missing => (held.clone(), name),
                _ => (key, name),
            }
        })
        .filter(|(key, _)| seen.insert(key.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{Float64Array, Int64Array, StringArray, TimestampMicrosecondArray};
    use arrow::datatypes::{Field, Schema};

    use super::*;
    use crate::text::{measure_width, LABEL_SIZE};

    fn batch(name: &str, col: Arc<dyn Array>) -> RecordBatch {
        let field = Field::new(name, col.data_type().clone(), true);
        RecordBatch::try_new(Arc::new(Schema::new(vec![field])), vec![col]).expect("a batch")
    }

    fn across(column: &str) -> MarkFacets {
        MarkFacets {
            fx: Some(column.to_string()),
            fy: None,
        }
    }

    fn values(drawn: &RecordBatch, measured: Option<Arc<dyn Array>>) -> FacetValues {
        let measured = MeasuredFacets {
            fx: measured
                .map(|col| batch("measured", col))
                .into_iter()
                .collect(),
            fy: Vec::new(),
        };
        FacetValues::of([(drawn, &across("k"))], &measured).expect("a split")
    }

    fn layout() -> ChartLayout {
        ChartLayout::new(640.0, 480.0)
    }

    #[test]
    fn numbers_order_by_value_and_rows_with_no_value_come_last() {
        let b = batch(
            "k",
            Arc::new(Int64Array::from(vec![
                Some(10),
                None,
                Some(-3),
                Some(2),
                Some(10),
            ])),
        );
        let grid = FacetGrid::new(values(&b, None), layout());
        assert_eq!(grid.column_names(), ["-3", "2", "10", "(no value)"]);
        assert!(grid.row_names().is_empty());
        let floats = batch("k", Arc::new(Float64Array::from(vec![0.5, -1.5, -0.5])));
        let grid = FacetGrid::new(values(&floats, None), layout());
        assert_eq!(grid.column_names(), ["-1.5", "-0.5", "0.5"]);
    }

    /// A sample can drop every row of a rare value. Its panel comes back, and
    /// a value both hold has one panel whatever its type: a time was once spelt
    /// one way by the rows and another by the measured list.
    #[test]
    fn a_value_the_sample_left_out_still_has_a_panel() {
        let names = |drawn: Arc<dyn Array>, whole: Arc<dyn Array>| {
            let held = values(&batch("k", drawn), Some(whole));
            let grid = FacetGrid::new(held, layout());
            grid.column_names()
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let text = |v: Vec<&str>| Arc::new(StringArray::from(v));
        assert_eq!(
            names(text(vec!["b", "a"]), text(vec!["a", "b", "c"])),
            ["a", "b", "c"]
        );
        let numbers = |v: Vec<f64>| Arc::new(Float64Array::from(v));
        assert_eq!(
            names(numbers(vec![2.0]), numbers(vec![7.0, 2.0])),
            ["2", "7"]
        );
        let day = 86_400_000_000;
        let times = |v: Vec<i64>| Arc::new(TimestampMicrosecondArray::from(v));
        assert_eq!(names(times(vec![0]), times(vec![day, 0])).len(), 2);
        let zoned = |v: Vec<i64>| Arc::new(TimestampMicrosecondArray::from(v).with_timezone("UTC"));
        assert_eq!(names(zoned(vec![0]), zoned(vec![day, 0])).len(), 2);
    }

    #[test]
    fn each_row_lands_in_its_own_panel_and_no_other() {
        let b = batch("k", Arc::new(StringArray::from(vec!["b", "a", "b", "c"])));
        let grid = FacetGrid::new(values(&b, None), layout());
        let panels: Vec<(Option<usize>, Vec<usize>)> = grid
            .split(&b, &across("k"))
            .into_iter()
            .map(|p| {
                assert_eq!(p.batch.num_rows(), p.rows.len());
                assert_eq!(p.row, None, "not split down, so in every row");
                (p.column, p.rows)
            })
            .collect();
        assert_eq!(
            panels,
            [
                (Some(0), vec![1]),
                (Some(1), vec![0, 2]),
                (Some(2), vec![3])
            ]
        );
    }

    #[test]
    fn panels_are_equal_and_fill_the_plot_area() {
        let b = batch("k", Arc::new(StringArray::from(vec!["a", "b", "c"])));
        let outer = layout();
        let grid = FacetGrid::new(values(&b, None), outer);
        let rects: Vec<Rect> = (0..3).map(|c| grid.panel_rect(c, 0)).collect();
        assert!((rects[0].x0 - outer.plot_x_start()).abs() < 1e-9);
        assert!((rects[2].x1 - outer.plot_x_end()).abs() < 1e-9);
        for pair in rects.windows(2) {
            assert!((pair[0].width() - pair[1].width()).abs() < 1e-9);
            assert!(pair[1].x0 - pair[0].x1 >= GAP_BOUNDS.0 - 1e-9, "{pair:?}");
        }
        let panel = grid.panel_layout(1, 0);
        assert!((panel.plot_x_start() - rects[1].x0).abs() < 1e-9);
        assert!((panel.plot_x_end() - rects[1].x1).abs() < 1e-9);
        assert_eq!(grid.left_out(), None);
    }

    #[test]
    fn panels_that_do_not_fit_are_counted() {
        let many: Vec<String> = (0..200).map(|i| format!("v{i:03}")).collect();
        let b = batch("k", Arc::new(StringArray::from(many)));
        let grid = FacetGrid::new(values(&b, None), layout());
        let (drawn, total) = grid.left_out().expect("200 do not fit");
        assert_eq!((drawn, total), (grid.drawn().0, 200));
        assert!(grid.panel_rect(0, 0).width() >= MIN_PANEL.0);
        assert!(grid.panel_rect(drawn - 1, 0).x1 <= layout().plot_x_end() + 1e-9);
        let shown: usize = grid
            .split(&b, &across("k"))
            .iter()
            .map(|p| p.rows.len())
            .sum();
        assert_eq!(
            shown, drawn,
            "the rows of the panels left out are not drawn"
        );
    }

    #[test]
    fn names_take_a_margin_and_leave_a_wider_one_alone() {
        let b = batch("k", Arc::new(StringArray::from(vec!["Chinstrap"])));
        let down = MarkFacets {
            fx: None,
            fy: Some("k".to_string()),
        };
        let v = FacetValues::of([(&b, &down)], &MeasuredFacets::default()).expect("a split");
        let grown = v.grow_margins(Margins::default(), 640.0);
        assert!(grown.right >= measure_width("Chinstrap", LABEL_SIZE) + NAME_GAP);
        let wide = Margins {
            right: 200.0,
            ..Margins::default()
        };
        assert!((v.grow_margins(wide, 640.0).right - 200.0).abs() < 1e-9);
    }
}
