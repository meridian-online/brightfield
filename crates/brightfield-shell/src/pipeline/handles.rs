//! Composed plot handles, axis hit targets, hover layers, and map shape layers.

use arrow::record_batch::RecordBatch;
use brightfield_render::axis::{tick_format_as_drawn, AxisTargets, PlotAxes};
use brightfield_render::canvas_host::SurfaceRect;
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::layout::ChartLayout;
use brightfield_render::past_ends::PastEnds;
use brightfield_render::sample_notice::SampleFact;
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_spec::analysis::BrushKind;
use brightfield_spec::ast::{MarkData, SpecValue};
use brightfield_spec::layout::{Rect, StackOffset};
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::ParseWarning;

use super::{GestureBinding, PanZoomBinding};
use crate::navigation::AxisLock;

/// One placed plot of the composed dashboard, carried beside the scene so the
/// shell can act on the chart rather than merely picture it: the margin
/// legend reads the *displayed* scales, and a gesture inverts its pixels
/// through the same set — which is the only way the predicate a brush pushes
/// can mean the rectangle the user drew.
///
/// Everything here is a by-product of the composition that already happened;
/// nothing is recomputed, so a handle cannot disagree with the scene beside it.
pub struct PlotHandle {
    /// The plot node's component path (`root`, `root/hconcat[0]`, …) — the
    /// same join key `collect_plot_groups` and the brushable bindings use.
    pub path: String,
    /// The placed rect on the dashboard plane, in logical pixels.
    pub rect: Rect,
    /// The scale set this plot was drawn against. Pixel↔data inversion for
    /// gestures, and the series the margin legend is accurate to.
    pub scales: ScaleSet,
    /// The layout (margins + insets) the scales' pixel ranges live in.
    pub layout: ChartLayout,
    /// The mark kinds drawn on this plot, in declaration order. The first is
    /// the plot's presenting kind — the parameter the chart item reads.
    pub marks: Vec<MarkKind>,
    /// The brushes and clicks the plot's spec declares, in file order. One
    /// release of the button is put to each of them, so a plot with a brush and
    /// a click on a bar answers both.
    pub gestures: Vec<GestureBinding>,
    /// The pan and pan-and-zoom interactors the plot's spec declares, in file
    /// order. Empty when the plot declares none (it then keeps Brightfield's
    /// default view navigation).
    pub pan_zoom: Vec<PanZoomBinding>,
    /// **This plot's own committed selection, as its raster-local pixel
    /// rectangle** — the same box `ink_committed_selections` washes,
    /// resolved through the *displayed* scales at compose time rather than
    /// recomputed later, on the same standing as the rest of the fields here.
    ///
    /// `None` for a plot holding no selection, one whose constraint cannot be
    /// placed as a rectangle (a category pick), or a one-shot composition
    /// with no session behind it — `ink_committed_selections` writes it
    /// alone, from [`LiveDashboard::present`](super::LiveDashboard::present). The shell's move gesture is
    /// the one reader: a press inside this rect moves it instead of starting
    /// a fresh sweep.
    pub committed_rect: Option<SurfaceRect>,
    /// The x channel's column on this plot's first mark — the column a
    /// navigation extent over its x axis names. Carried here rather than
    /// re-derived at gesture time because a plot with no brush interactor is
    /// still navigable, so `gestures` cannot be the only place columns live.
    pub x_column: Option<String>,
    /// The y channel's column on this plot's first mark. See
    /// [`PlotHandle::x_column`].
    pub y_column: Option<String>,
    /// **The column this plot's bins are split by**, when one of its marks is
    /// a binned rect with a channel that splits its bars, `fill` first — the fact
    /// that decides whether a normalise control is offered here at all, and the
    /// column that control names in its hover text. A computed channel's column
    /// is named there by its label.
    ///
    /// Read off the drawn mark's channel map
    /// ([`ChannelMap::stacked_group`](brightfield_render::channel::ChannelMap::stacked_group)),
    /// so it is the group the picture was actually composed with. A plot whose
    /// marks carry no stack has none, as a histogram hero of one column does:
    /// `a_histogram_hero_with_no_colour_group_draws_no_normalise_control`
    /// reads that hero's group as `None`.
    pub group_column: Option<String>,
    /// **What this plot's stacks were measured against** when it was composed
    /// — its resolved `stackOffset`. The state the normalise control shows,
    /// on the same standing as [`PlotHandle::scales`]: read off the
    /// composition that ran rather than off the spec a later edit may have
    /// moved.
    pub stack_offset: StackOffset,
    /// `Some` when this plot drew a pushed-down sample — the mirror of
    /// [`ChartData::sample`](brightfield_render::scene::ChartData::sample), so a
    /// surface reading plot handles (chrome, a future export caption) can tell
    /// a sampled plot from a complete one without re-deriving it.
    pub sample: Option<SampleFact>,
    /// **How many rows lie past each end of an axis the file fixed**, as the
    /// count drawn at that end reads: counted over the plot's dots whose plan
    /// returns rows, on the axes the draw held at the file's two numbers. Zero
    /// at every end of a plot with no fixed ends, of an axis the reader has
    /// panned or zoomed, and of a plot whose marks draw no rows to count.
    pub rows_past: PastEnds,
    /// **The layer a pointer resting on this plot reads**, when one of its
    /// marks can be read that way — see [`HoverLayer`].
    ///
    /// Covers row-level marks whose positional channels bind plain columns on
    /// linear scales, and binned rects (`rectY` / `rectX` / `rect` with
    /// `{ bin: ... }`) on continuous numeric scales. `None` for other
    /// summarising marks (such as category bars) and for plots whose axes
    /// cannot be inverted.
    pub hover: Option<HoverLayer>,
    /// The marks with rows that were left undrawn because their `fx` or `fy`
    /// names a column their data does not have. Neither a hover nor the named
    /// regions read one.
    pub undrawn_splits: Vec<usize>,
    /// **The shapes this plot's `geo` layer drew**, when it has one — what a
    /// click on a shape and its tip read. See [`ShapeLayer`].
    pub shapes: Option<ShapeLayer>,
    /// **This plot's navigated extent has no data beneath it** — its data
    /// (non-backdrop) marks queried clean and drew zero rows apiece, and it
    /// stayed placed (see the empty-under-navigation fallback in
    /// `compose_from_results`) rather than being dropped. A point map's
    /// countries backdrop (`geo` over the bundled countries source) may still
    /// be drawn underneath. `false` for the overwhelming common case: a plot
    /// whose data marks drew real rows, whether navigated or not.
    ///
    /// A fact about the composition rather than an instruction to any
    /// reader: the plot's axes still say where the navigated extent is, and
    /// this says that no data rows sit inside it.
    pub navigated_empty: bool,
    /// **The column on this plot's fill channel**, from the first mark drawn
    /// that names one. Read off the drawn mark's channel map, on the same
    /// standing as [`Self::x_column`], so it is the column the fill scale was
    /// built from. A fill that is a column of the author's gives the name the
    /// legend carries over its ramp or its swatches. A fill the transform
    /// produced is the reserved count column (`fill: { count: }`), and a raster
    /// or a heatmap sets a fill channel of neither kind. [`crate::legend::legend_name`]
    /// names those legends. When no mark of the plot fills by a column but one
    /// colours a `stroke` column, a line per category, the stroke column is
    /// given instead. A plot whose
    /// fill is a colour literal or is not set holds `None`.
    pub fill_column: Option<String>,
    /// What each computed channel's column is called where a person reads it,
    /// as `(column, label)`; see [`Self::column_label`].
    pub column_labels: Vec<(String, String)>,
    /// **The file puts a colour legend on this plot** — its own `legend: color`
    /// item, a standalone one that names it by `for:`, or a standalone one with
    /// no `for:` when this is the one plot of the file whose scales call for a
    /// legend. A fact about the spec this composition read, and the one thing
    /// about a plot's legend the scales cannot say: whether the page draws a
    /// legend is this, and what it draws is [`Self::scales`]. Set by the
    /// crate-private `legend::declare_legends` after the plots are placed,
    /// because the no-`for:` case counts the plots beside this one; `false`
    /// until then.
    pub legend_declared: bool,
    /// **What the plot's `legend: color` `label:` or plot-level `colorLabel`
    /// declared**, when either declared one (an explicit `legend: color`
    /// `label:` wins over `colorLabel`): `Override` uses that text as the
    /// legend heading, `Suppress` (`null` or `""`) omits the heading, and
    /// `Derive` falls back to the encoded column or transform name. Set by
    /// `legend::declare_legends`; `Derive` until then.
    pub legend_label: brightfield_spec::layout::AxisTitle,
    /// **The band under this plot that its legend is drawn in**, on the same
    /// plane as [`Self::rect`], when the file puts the legend there: a `vconcat`
    /// holding this plot and a standalone colour legend `for` it
    /// ([`brightfield_spec::layout::below_legends`]). `None` for a plot whose
    /// legend is drawn at its right, and for one with no legend. The layout
    /// reserved the band, so this plot was laid out in the height above it; the
    /// pane draws the legend into the rect and reserves nothing beside the plot.
    /// Set by the crate-private `legend::declare_legends`, `None` until then.
    pub legend_below: Option<Rect>,
    /// **The band at this plot's right that its legend is drawn in**, on the
    /// same plane as [`Self::rect`], when the file puts the legend there and
    /// the plot's scales call for one. The plot gave the band up out of its own
    /// box ([`crate::legend::carve_right`]), so [`Self::rect`] is that box less
    /// the band and the gap before it, and the plots beside it keep the boxes
    /// the layout gave them. A titled plot's band starts under its title row
    /// ([`crate::legend::below_title`]), so the legend does not cover a long
    /// title. `None` for a plot with no legend and for one whose legend is
    /// under it ([`Self::legend_below`]).
    pub legend_right: Option<Rect>,
    /// **What else the plot's legends hold**: the legend of the file that
    /// governs its colour legend, with that legend's options, the opacity and
    /// symbol legends it draws in [`Self::legend_right`] under the colour
    /// legend, and what its rows say of those two channels. The rows' facts are
    /// set by the composition and the rest by the crate-private
    /// `legend::declare_legends`.
    pub legends: crate::legend::PlotLegends,
    /// **Where each part of this plot's axes is drawn** — the title, the tick
    /// labels and the axis line of x and of y, as the render crate reports them
    /// from the axes it drew. In the plot's own scene, the tile's top-left corner
    /// at the origin, so [`Self::rect`] places them on the page; nothing in the
    /// shell works an axis's layout out for itself. A plot that draws no axis
    /// carries none. Read by [`Self::axis_part_at`].
    pub axes: PlotAxes,
    /// **The bounding box of this plot's heading** in plot-local scene
    /// coordinates from `(0, 0)`, computed from the same layout pass that paints
    /// the heading ([`brightfield_render::axis::plot_title_box`]). `None` when
    /// the plot carries no plot title. Read by tile head chrome so controls
    /// drop below a long or wrapped title instead of painting over it.
    pub title_box: Option<kurbo::Rect>,
    /// **Each drawn y-axis tick label and its plot-local bounding box**, planned
    /// through [`brightfield_render::axis::plan_y_axis_labels`] so layout checks
    /// see the exact glyphs and boxes rendered.
    pub y_tick_label_boxes: Vec<(String, kurbo::Rect)>,
    /// **Each drawn horizontal (`barX`) count or fraction label and its
    /// plot-local bounding box**, planned through
    /// [`brightfield_render::mark::plan_bar_x_labels`] so layout checks see the
    /// exact glyphs and boxes rendered.
    pub bar_label_boxes: Vec<(String, kurbo::Rect)>,
}

/// One of the three parts of an axis a pointer can land on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisPart {
    /// The axis's title.
    Title,
    /// The axis's tick labels.
    Labels,
    /// The axis line with its tick marks, and the reach it has into the data area.
    Line,
}

/// The axis part under a point, and whether the point is inside the data area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisHit {
    /// The channel whose axis it is: [`Channel::X`] or [`Channel::Y`].
    pub channel: Channel,
    /// Which part of that axis.
    pub part: AxisPart,
    /// Whether the point is inside [`PlotHandle::data_area`]. The axis line's
    /// strip reaches into it, and a mark may be under the pointer there; a mark
    /// is the click's before an axis is.
    pub in_data_area: bool,
}

impl PlotHandle {
    /// What a person calls `column`: a computed channel's label, or the name of
    /// a column of the author's.
    #[must_use]
    pub fn column_label<'a>(&'a self, column: &'a str) -> &'a str {
        self.column_labels
            .iter()
            .find(|(computed, _)| computed == column)
            .map_or(column, |(_, label)| label)
    }

    /// Which axes this plot's declared pan/zoom interactors allow panning, or
    /// `None` when the plot declares no pan/zoom interactor.
    #[must_use]
    pub fn declared_pan_lock(&self) -> Option<AxisLock> {
        let x = self.pan_zoom.iter().any(|p| p.axes.moves_x());
        let y = self.pan_zoom.iter().any(|p| p.axes.moves_y());
        match (x, y) {
            (true, true) => Some(AxisLock::Both),
            (true, false) => Some(AxisLock::XOnly),
            (false, true) => Some(AxisLock::YOnly),
            (false, false) => None,
        }
    }

    /// Which axes this plot's declared pan/zoom interactors allow wheel zooming,
    /// or `None` when zoom is disabled (such as `pan`, `panX`, `panY`).
    #[must_use]
    pub fn declared_zoom_lock(&self) -> Option<AxisLock> {
        let x = self.pan_zoom.iter().any(|p| p.zoom && p.axes.moves_x());
        let y = self.pan_zoom.iter().any(|p| p.zoom && p.axes.moves_y());
        match (x, y) {
            (true, true) => Some(AxisLock::Both),
            (true, false) => Some(AxisLock::XOnly),
            (false, true) => Some(AxisLock::YOnly),
            (false, false) => None,
        }
    }

    /// Whether the composition drew this plot. A plot it skipped
    /// ([`crate::pipeline::PlotPlacement::Skip`]) stands in at no size, its
    /// marks still listed.
    #[must_use]
    pub fn is_drawn(&self) -> bool {
        self.rect.width > 0.0 && self.rect.height > 0.0
    }

    /// **The axis part under `p`**, a point on the same plane as [`Self::rect`],
    /// or `None` when it is on no part.
    ///
    /// Tried in this order: x's title, x's labels, x's line, then y's, so where
    /// two parts overlap, as the two lines' reaches do at the plot's lower-left
    /// corner, x has it. The title and the labels are outside the data area; the
    /// line's strip reaches into it and `in_data_area` says whether `p` is there.
    #[must_use]
    pub fn axis_part_at(&self, p: kurbo::Point) -> Option<AxisHit> {
        let local = kurbo::Point::new(p.x - self.rect.x, p.y - self.rect.y);
        let area = self.data_area();
        let in_data_area = p.x >= area.x
            && p.x <= area.x + area.width
            && p.y >= area.y
            && p.y <= area.y + area.height;
        let part_of = |axis: &AxisTargets| {
            if axis.title.is_some_and(|r| r.contains(local)) {
                Some(AxisPart::Title)
            } else if axis.labels.is_some_and(|r| r.contains(local)) {
                Some(AxisPart::Labels)
            } else if axis.line.contains(local) {
                Some(AxisPart::Line)
            } else {
                None
            }
        };
        [(Channel::X, self.axes.x), (Channel::Y, self.axes.y)]
            .into_iter()
            .find_map(|(channel, axis)| {
                let part = part_of(&axis?)?;
                Some(AxisHit {
                    channel,
                    part,
                    in_data_area,
                })
            })
    }

    /// **The plot's data area**, on the same plane as [`Self::rect`]: the
    /// placed allocation less the margins its [`Self::layout`] was drawn with,
    /// which hold the tick labels and the axis and plot titles. What a gesture
    /// on this plot paints inside.
    ///
    /// The parse refuses a spec whose declared size cannot hold its margins
    /// (`brightfield_spec::layout::plot_frame_fault`), and [`ChartLayout`]
    /// collapses a tile placed smaller than its margins to zero width or
    /// height inside the tile rather than inverting it. Callers clamping into
    /// it still use `min`/`max` defensively rather than `f64::clamp`.
    #[must_use]
    pub fn data_area(&self) -> Rect {
        Rect::new(
            self.rect.x + self.layout.plot_x_start(),
            self.rect.y + self.layout.plot_y_start(),
            self.layout.plot_width(),
            self.layout.plot_height(),
        )
    }
}

/// How a [`HoverLayer`] reads the datum under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoverKind {
    /// A row-level mark (such as `dot`) whose positional channels bind plain
    /// columns: [`brightfield_engine::Session::nearest_row`] finds the nearest
    /// drawn row within the hit radius.
    Rows,
    /// A binned rect (`rectY` / `rectX` / `rect` with `x: { bin: ... }` or
    /// `y: { bin: ... }`): [`brightfield_engine::Session::bin_at`] reads the
    /// bin covering the pointer.
    Bin {
        /// Which axis carries the bins (`Channel::X` for `rectY`, `Channel::Y`
        /// for `rectX`).
        axis: Channel,
        /// The bin's SQL expression when the spec binned an expression (such as
        /// `"revenue" / 1e9`), or `None` for a bare column bin.
        expression: Option<String>,
    },
}

/// **Which of a plot's layers a hover reads, and what that layer encodes.**
///
/// A generated tile is two marks over one table: a ghost that never narrows,
/// drawn first, and the subset that reads the shared selection through
/// `filterBy:`, drawn over it. A reader resting the pointer on a dot or a
/// histogram bar is pointing at the layer on top, and that layer is the
/// filtered one — so the read has to run against *its* mark index or the
/// answer can come from rows the brush has already excluded from the picture.
/// Which mark that is comes off the composed spec rather than off a position,
/// and
/// `a_selection_leaves_the_hover_reading_only_what_the_map_still_draws`
/// is what holds it: it puts another plot's clause on the selection and then
/// asks the map about a row that clause excluded.
#[derive(Clone, Debug, PartialEq)]
pub struct HoverLayer {
    /// The mark's depth-first index — the engine's own mark numbering, so it
    /// is what [`brightfield_engine::Session::nearest_row`] or
    /// [`brightfield_engine::Session::bin_at`] is asked about.
    pub mark: usize,
    /// What this layer encodes, as `(channel, column)` in readout order: x,
    /// y, colour, size. Empty for [`HoverKind::Bin`], whose source column and
    /// group come back from the engine's bin read.
    pub channels: Vec<(Channel, String)>,
    /// Additional tooltip channels declared via Mosaic `channels: { label: col }`
    /// on a `dot` mark (such as auto-inferred identity columns on geographic
    /// point maps), in declared order.
    pub tooltip_channels: Vec<(String, String)>,
    /// What each computed channel's column is called, as `(column, label)`.
    pub labels: Vec<(String, String)>,
    /// The tick formats a readout prints a value on each positional axis with. For
    /// [`HoverKind::Rows`] they are the ones the axes draw with ([`tick_format_as_drawn`]); for
    /// [`HoverKind::Bin`] they are the ones the plot wrote, since a bin's edges take their
    /// decimals from the bin's own step.
    pub tick_formats: brightfield_spec::layout::TickFormats,
    /// Whether this layer reads rows or histogram bins.
    pub kind: HoverKind,
}

impl HoverLayer {
    /// The column this layer binds to `channel`, if any.
    #[must_use]
    pub fn column(&self, channel: Channel) -> Option<&str> {
        self.channels
            .iter()
            .find(|(c, _)| *c == channel)
            .map(|(_, col)| col.as_str())
    }
}

/// **The shapes a plot's `geo` layer drew, and what each one stands for**: the
/// layer a click on a shape selects through and a pointer resting on one reads.
///
/// The layer is the topmost drawn `geo` mark whose fill reads the data, as a
/// choropleth's does, or the topmost drawn `geo` mark when none does: the
/// countries behind a choropleth have a literal fill and are not the map's
/// subject. Each shape's name, value and key are read off the rows the layer
/// drew, so a tip and a click say what is painted.
#[derive(Clone, Debug)]
pub struct ShapeLayer {
    /// The mark's depth-first index.
    pub mark: usize,
    /// The drawn shapes, as pixel paths in the plot's own coordinates.
    pub features: brightfield_render::mark::GeoFeatures,
    /// The table the layer reads, with any `$param` resolved, when it names one.
    pub table: Option<String>,
    /// How the table takes its shapes from a table of shapes through a key,
    /// when the Protocol's model says so: what a click needs to name the
    /// rows of the shape clicked.
    pub key: Option<brightfield_sql::lower::GeometryKey>,
    /// Each drawn row's value of the shapes' key, when the layer is keyed.
    pub keys: Vec<Option<String>>,
    /// Each drawn row's `name`, when the layer's rows carry one.
    pub names: Vec<Option<String>>,
    /// Each drawn row's fill value, when the fill reads a number.
    pub values: Vec<Option<f64>>,
    /// What the fill value is, as a tip names it: `count`, `sum of amount`.
    pub value_label: Option<String>,
    /// Whether the mark asks for a tip (`tip: true`).
    pub tip: bool,
    /// **The rows of the layer's table that matched no shape**, counted over
    /// the whole table whatever the page selects, when the layer is keyed and
    /// the model names the analyst's column it was matched from. Filled in by
    /// [`LiveDashboard::present`](super::LiveDashboard::present); `None` from a composition with no live
    /// session behind it, and for a layer the count does not apply to.
    pub unmatched: Option<brightfield_engine::Unmatched>,
}

impl ShapeLayer {
    /// **The note written under the map** for [`Self::unmatched`]: how many
    /// rows were not drawn, and the values they hold, most rows first
    /// ("3 rows not drawn: Unspecified 2, European Community 1",
    /// `the_note_counts_and_names_unmatched_values`). `None` when no row was
    /// left unmatched (`no_note_when_every_row_matched`), or the count does
    /// not apply.
    #[must_use]
    pub fn unmatched_note(&self) -> Option<String> {
        let unmatched = self.unmatched.as_ref().filter(|u| u.rows > 0)?;
        let rows = if unmatched.rows == 1 { "row" } else { "rows" };
        let values: Vec<String> = unmatched
            .top
            .iter()
            .map(|(value, n)| format!("{value} {n}"))
            .collect();
        Some(format!(
            "{} {rows} not drawn: {}",
            unmatched.rows,
            values.join(", ")
        ))
    }

    /// The row of the shape under `p`, a point in page-local logical pixels,
    /// on a plot placed at `rect`.
    #[must_use]
    pub fn row_at(&self, rect: &Rect, p: kurbo::Point) -> Option<usize> {
        self.features
            .geo_feature_at(kurbo::Point::new(p.x - rect.x, p.y - rect.y))
    }
}

/// **A `select: toggle` on a map that a click cannot select through**, named
/// as the parser names a toggle on any other plot: one warning when a plot's
/// binding is a [`BrushKind::Shape`] and its shapes layer reads no
/// table, is not keyed to a table of shapes in the Protocol's model, or whose
/// relationship records no column of the analyst's to select rows by.
/// [`LiveDashboard::shape_clause`](super::LiveDashboard::shape_clause) answers nothing on such a plot, so a click
/// there would do nothing unsaid (`a_toggle_on_an_unkeyed_map_is_named`). A
/// keyed choropleth earns none
/// (`a_click_selects_every_spelling_of_the_country`).
pub(super) fn dead_shape_toggles(
    plots: &[PlotHandle],
    source_columns: &indexmap::IndexMap<String, String>,
) -> Vec<ParseWarning> {
    let selects = |plot: &PlotHandle| {
        plot.shapes.as_ref().is_some_and(|shapes| {
            shapes.key.is_some()
                && shapes
                    .table
                    .as_ref()
                    .is_some_and(|t| source_columns.contains_key(t))
        })
    };
    let dead = plots
        .iter()
        .any(|plot| plot.gestures.iter().any(|g| g.kind == BrushKind::Shape) && !selects(plot));
    if dead {
        vec![ParseWarning::Unimplemented {
            name: brightfield_spec::vocab::InteractorKind::Toggle
                .wire_name()
                .to_string(),
            surface: brightfield_spec::error::NameSurface::Interactor,
            status: brightfield_spec::vocab::ImplStatus::Unimplemented,
        }]
    } else {
        Vec::new()
    }
}

/// The values of `column` in `batch`, as text, or `None` when the batch has no
/// such column or it does not cast to text.
pub(super) fn text_column(batch: &RecordBatch, column: &str) -> Option<Vec<Option<String>>> {
    use arrow::array::{Array, StringArray};
    let index = batch.schema().index_of(column).ok()?;
    let cast = arrow::compute::cast(batch.column(index), &arrow::datatypes::DataType::Utf8).ok()?;
    let strings = cast.as_any().downcast_ref::<StringArray>()?;
    Some(
        (0..strings.len())
            .map(|i| (!strings.is_null(i)).then(|| strings.value(i).to_string()))
            .collect(),
    )
}

/// The values of `column` in `batch`, as numbers, or `None` when the batch has
/// no such column or it does not cast to a number.
fn number_column(batch: &RecordBatch, column: &str) -> Option<Vec<Option<f64>>> {
    use arrow::array::{Array, Float64Array};
    let index = batch.schema().index_of(column).ok()?;
    let cast =
        arrow::compute::cast(batch.column(index), &arrow::datatypes::DataType::Float64).ok()?;
    let numbers = cast.as_any().downcast_ref::<Float64Array>()?;
    Some(
        (0..numbers.len())
            .map(|i| (!numbers.is_null(i)).then(|| numbers.value(i)))
            .collect(),
    )
}

/// What a mark's `fill:` is, as a tip names its value: the aggregate and its
/// column (`count`, `sum of amount`), or the column a plain fill reads.
fn fill_label(mark: &brightfield_spec::ast::Mark) -> Option<String> {
    use brightfield_spec::ast::{AggregateFunc, ValueOrParamRef};
    match mark.options.get(Channel::Fill.wire_name())? {
        ValueOrParamRef::Value(SpecValue::Aggregate {
            func: AggregateFunc::Count,
            ..
        }) => Some("count".to_string()),
        ValueOrParamRef::Value(SpecValue::Aggregate {
            func,
            column: Some(column),
        }) => Some(format!("{} of {column}", func.wire_name())),
        ValueOrParamRef::Value(SpecValue::String(column))
            if !brightfield_spec::vocab::is_colour_literal(column) =>
        {
            Some(column.clone())
        }
        ValueOrParamRef::Value(SpecValue::Transform(computed)) => Some(computed.label()),
        _ => None,
    }
}

/// The [`ShapeLayer`] of a plot, given the marks it drew in draw order, the
/// batches and channel maps they were drawn with, the plot's scales, the
/// spec's declared parameters, and the live session holding current parameter
/// values and the tables the Protocol's model says take their shapes through a
/// key.
pub(super) fn shape_layer(
    drawn: &[usize],
    marks: &[&brightfield_spec::ast::Mark],
    batches: &[Option<RecordBatch>],
    maps: &[ChannelMap],
    scales: &ScaleSet,
    params: &indexmap::IndexMap<String, brightfield_spec::ast::ParamNode>,
    session: Option<&brightfield_engine::Session>,
) -> Option<ShapeLayer> {
    let geo: Vec<usize> = drawn
        .iter()
        .copied()
        .filter(|&mi| marks[mi].kind == MarkKind::Geo)
        .collect();
    let mark = geo
        .iter()
        .rev()
        .find(|&&mi| maps[mi].fill_reads_data())
        .or_else(|| geo.last())
        .copied()?;
    let batch = batches.get(mark)?.as_ref()?;
    let map = &maps[mark];
    let table = match &marks[mark].data {
        Some(MarkData::From { source, .. }) => {
            Some(super::resolved_table(source, session, params).to_string())
        }
        _ => None,
    };
    let keys = session.map(brightfield_engine::Session::geometry_keys);
    let key = table.as_ref().and_then(|t| keys?.get(t)).cloned();
    let rows = batch.num_rows();
    let keys = key
        .as_ref()
        .and_then(|k| text_column(batch, &k.shapes_key))
        .unwrap_or_else(|| vec![None; rows]);
    let names = text_column(batch, brightfield_sql::lower::SHAPE_NAME_COLUMN)
        .unwrap_or_else(|| vec![None; rows]);
    let values = map
        .get(Channel::Fill)
        .and_then(|c| number_column(batch, c))
        .unwrap_or_else(|| vec![None; rows]);
    let tip = matches!(
        marks[mark].options.get("tip"),
        Some(brightfield_spec::ast::ValueOrParamRef::Value(
            SpecValue::Bool(true)
        ))
    );
    Some(ShapeLayer {
        mark,
        features: brightfield_render::mark::GeoFeatures::of(batch, map, scales),
        table,
        key,
        keys,
        names,
        values,
        value_label: fill_label(marks[mark]),
        tip,
        unmatched: None,
    })
}

/// The channels this readout names, in the order it names them.
///
/// Four, and the two positional ones are load-bearing: a readout that named
/// only what the mark was coloured by would leave a reader unable to say where
/// the dot they are pointing at *is*. Colour and size follow because they are
/// the other two channels a mark can encode a column in, and a mark that binds
/// neither shows neither rather than two blank rows.
const READOUT_CHANNELS: [Channel; 4] = [Channel::X, Channel::Y, Channel::Fill, Channel::Size];

/// What one mark encodes, restricted to channels bound to a plain column or to
/// a transform, whose column the mark's own rows carry.
///
/// The **raw option** is what decides, not the channel map: `ChannelMap` maps
/// `y: { count: }` onto the reserved count column and `x: { bin: c }` onto `c`,
/// both of which are columns of the *chart's* query and neither of which is a
/// column of the step's rows. A bare string is a column name a row read can
/// project, and so is a transform's, since the engine reads a mark that has one
/// from its own query. The channel map is then consulted anyway, because a colour
/// literal is a bare string too and that is the one place the distinction
/// already lives — a literal binds no column there.
fn hover_channels(mark: &brightfield_spec::ast::Mark, map: &ChannelMap) -> Vec<(Channel, String)> {
    READOUT_CHANNELS
        .iter()
        .filter_map(|&channel| {
            let raw = mark.options.get(channel.wire_name())?;
            if !matches!(
                raw,
                brightfield_spec::ast::ValueOrParamRef::Value(
                    SpecValue::String(_) | SpecValue::Transform(_)
                )
            ) {
                return None;
            }
            Some((channel, map.get(channel)?.to_string()))
        })
        .collect()
}

/// Each computed channel's column on `map`, with what a person calls it.
pub(super) fn computed_labels(map: &ChannelMap) -> Vec<(String, String)> {
    map.iter()
        .filter_map(|(channel, column)| {
            Some((
                column.to_string(),
                map.computed_label(*channel)?.to_string(),
            ))
        })
        // A stack's group may be on a channel the map does not hold, as `z`.
        .chain(
            map.stacked_group()
                .zip(map.stacked_group_label())
                .map(|(column, label)| (column.to_string(), label.to_string())),
        )
        .collect()
}

/// Additional `(label, column)` pairs declared under `channels:` on a `dot`
/// mark, preserving YAML key order.
fn hover_tooltip_channels(mark: &brightfield_spec::ast::Mark) -> Vec<(String, String)> {
    // A group of rows has no one value of another column.
    let groups = mark.options.values().any(|value| {
        matches!(
            value,
            brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Transform(computed))
                if computed.expr.aggregates()
        )
    });
    if mark.kind != MarkKind::Dot || groups {
        return Vec::new();
    }
    let Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Object(map))) =
        mark.options.get("channels")
    else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(label, value)| match value {
            SpecValue::String(col) if !label.is_empty() && !col.is_empty() => {
                Some((label.clone(), col.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Whether this mark narrows under a live selection — the `filterBy:` that
/// separates a generated tile's subset layer from the ghost behind it.
fn narrows(mark: &brightfield_spec::ast::Mark) -> bool {
    matches!(
        &mark.data,
        Some(MarkData::From {
            filter_by: Some(_),
            ..
        })
    )
}

/// **How many data units one logical pixel spans** on a scale, or `None` for a
/// scale that cannot answer.
///
/// Linear only, and that is a real limit rather than an oversight. A
/// [`Scale::Band`] has no pixels-per-unit: a category has a slot, not a
/// coordinate, and "how far is this row from the pointer" has no answer along
/// it — `a_hover_on_a_plot_that_encodes_colour_names_the_colour_column` asks
/// that of the banded plot in its fixture. A [`Scale::Time`] does have one, but its column is a DuckDB `TIMESTAMP`
/// and the nearest-point query does arithmetic on the column itself, so a time
/// axis needs an epoch conversion in the emitted SQL that this build does not
/// write — a plot with one offers no hover layer rather than offering a wrong
/// one.
///
/// One definition, two callers: this decides whether a plot *has* a hover
/// layer, and [`crate::chart_item`] uses the same number to build the probe. A
/// second spelling is how a plot could come to declare a hover the pointer
/// path then declines to serve.
#[must_use]
pub fn units_per_pixel(scale: &Scale) -> Option<f64> {
    let Scale::Linear {
        domain_min,
        domain_max,
        range_start,
        range_end,
    } = scale
    else {
        return None;
    };
    let range = range_end - range_start;
    let domain = domain_max - domain_min;
    (range.abs() > f64::EPSILON && domain.abs() > f64::EPSILON).then_some(domain / range)
}

/// Whether `scale` is a continuous numeric scale whose inverse can map a pixel
/// back into data units (`Linear`, `Log`, or `Symlog` with a non-zero span).
fn continuous_numeric_scale(scale: &Scale) -> bool {
    match scale {
        Scale::Linear {
            domain_min,
            domain_max,
            range_start,
            range_end,
        }
        | Scale::Log {
            domain_min,
            domain_max,
            range_start,
            range_end,
        }
        | Scale::Symlog {
            domain_min,
            domain_max,
            range_start,
            range_end,
        } => {
            (range_end - range_start).abs() > f64::EPSILON
                && (domain_max - domain_min).abs() > f64::EPSILON
        }
        _ => false,
    }
}

/// The [`HoverKind::Bin`] metadata for `mark` when it is a binned rect drawn
/// against continuous numeric scales, or `None` otherwise.
fn binned_rect_hover(mark: &brightfield_spec::ast::Mark, scales: &ScaleSet) -> Option<HoverKind> {
    if !matches!(
        mark.kind,
        MarkKind::Rect | MarkKind::RectX | MarkKind::RectY
    ) {
        return None;
    }
    let on_time = |channel| matches!(scales.get(channel), Some(Scale::Time { .. }));
    let continuous =
        |channel| on_time(channel) || scales.get(channel).is_some_and(continuous_numeric_scale);
    if !continuous(Channel::X) || !continuous(Channel::Y) {
        return None;
    }
    [("x", Channel::X), ("y", Channel::Y)]
        .into_iter()
        .find_map(|(key, axis)| match mark.options.get(key) {
            Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Bin {
                operand, ..
            })) => {
                let expression = match operand {
                    brightfield_spec::ast::BinOperand::Column(_) => None,
                    brightfield_spec::ast::BinOperand::Expression(sql) => Some(sql.clone()),
                };
                Some(HoverKind::Bin { axis, expression })
            }
            Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
                use brightfield_spec::transform::ChannelExpr;
                let (operand, _) = computed.as_bin()?;
                let expression = match operand {
                    ChannelExpr::Column(_) => None,
                    other => other.to_sql(),
                };
                Some(HoverKind::Bin { axis, expression })
            }
            _ => None,
        })
}

/// The [`HoverLayer`] for a plot, given its mark indices, the marks it
/// **drew** in draw order, and the scales it drew them against.
///
/// The layer that narrows, latest first; otherwise the topmost drawn
/// non-backdrop layer (skipping decorative `frame`, `hexgrid`, `sphere` and
/// `graticule` marks that carry no data rows), which is what an authored
/// single-layer plot gets. When the plot carries a narrowing layer that drew
/// zero rows (for example after a brush emptied the subset), this returns
/// `None` rather than falling back to the unfiltered ghost layer behind it.
///
/// Offers [`HoverKind::Bin`] for a binned rect on continuous numeric scales,
/// and [`HoverKind::Rows`] for a mark binding both positional channels to plain
/// columns on linear scales.
pub(super) fn hover_layer(
    group_marks: &[usize],
    drawn: &[usize],
    marks: &[&brightfield_spec::ast::Mark],
    maps: &[ChannelMap],
    scales: &ScaleSet,
    tick_counts: brightfield_spec::layout::TickCounts,
    tick_formats: &brightfield_spec::layout::TickFormats,
) -> Option<HoverLayer> {
    let has_narrowing = group_marks.iter().any(|&mi| narrows(marks[mi]));
    let mark = if has_narrowing {
        drawn
            .iter()
            .rev()
            .find(|&&mi| narrows(marks[mi]))
            .copied()?
    } else {
        drawn
            .iter()
            .rev()
            .find(|&&mi| {
                !matches!(
                    marks[mi].kind,
                    MarkKind::Frame
                        | MarkKind::AxisX
                        | MarkKind::AxisY
                        | MarkKind::AxisFx
                        | MarkKind::AxisFy
                        | MarkKind::GridX
                        | MarkKind::GridY
                        | MarkKind::GridFx
                        | MarkKind::GridFy
                        | MarkKind::Hexgrid
                        | MarkKind::Sphere
                        | MarkKind::Graticule
                )
            })
            .copied()?
    };
    if let Some(kind) = binned_rect_hover(marks[mark], scales) {
        return Some(HoverLayer {
            mark,
            channels: Vec::new(),
            tooltip_channels: Vec::new(),
            labels: Vec::new(),
            tick_formats: tick_formats.clone(),
            kind,
        });
    }
    for channel in [Channel::X, Channel::Y] {
        scales.get(channel).and_then(units_per_pixel)?;
    }
    let channels = hover_channels(marks[mark], &maps[mark]);
    let tooltip_channels = hover_tooltip_channels(marks[mark]);
    let positional = channels
        .iter()
        .filter(|(c, _)| matches!(c, Channel::X | Channel::Y))
        .count();
    let as_drawn = |channel, target, format: &Option<_>| {
        let format = format.as_ref()?;
        Some(tick_format_as_drawn(scales.get(channel)?, target, format))
    };
    (positional == 2).then(|| HoverLayer {
        mark,
        channels,
        tooltip_channels,
        labels: computed_labels(&maps[mark]),
        tick_formats: brightfield_spec::layout::TickFormats {
            x: as_drawn(Channel::X, tick_counts.x_target(), &tick_formats.x),
            y: as_drawn(Channel::Y, tick_counts.y_target(), &tick_formats.y),
        },
        kind: HoverKind::Rows,
    })
}
