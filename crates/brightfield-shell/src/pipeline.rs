//! Spec → composited Vello scene (framework-free).
//!
//! A focused port of the app's `build_everything` plot-composition path, using
//! only the framework-free crates (`brightfield-spec` / `-engine` / `-sql` /
//! `-render`). It parses a Mosaic spec, executes each mark's query on the
//! engine, builds one Vello scene per plot (its own axes/scales/legend, titles
//! and axis insets resolved via the same public helpers the app uses), and
//! composites them into a single dashboard scene the egui host presents.
//!
//! Scope for the loop-first phase: projection / highlight are NOT ported (the
//! golden `dashboard.yaml` and the simple examples do not exercise them). A
//! plot's `colorDomain` and `colorRange` are ported for its dot and hexbin
//! marks: the ends of a number ramp, the order of a string column's categories
//! and the colours both draw in. A line, an area, a bar, a rectangle, a cell or
//! text takes the categories and colours they write for a categorical colour
//! scale and leaves a fill ramp alone; a line split by a number `stroke` column
//! takes them all on its stroke ramp. A plot's `colorScale: quantize` with
//! `colorN` cuts a dot's or hexbin's number ramp into steps.
//! Standalone-legend relocation is ported for one placement: a colour
//! legend under the plot it is for in a `vconcat` is drawn in the band the layout
//! reserved for it ([`PlotHandle::legend_below`]). A standalone legend placed
//! any other way is drawn at the plot's right, in a band the plot gives up out
//! of its own box ([`PlotHandle::legend_right`]). A plot's `colorScheme` is ported:
//! it reaches the ramps of its dot, raster, heatmap, cell, hexbin and geo marks,
//! and so their legend. Each mark
//! draws EVERY materialised chunk — its result batches are assembled into one
//! drawable batch via [`assemble_batches`], so a row-per-mark chart wider than a
//! single ~2048-row chunk draws all its rows, and an assembly that cannot
//! proceed fails loudly by name rather than silently drawing the first chunk.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use arrow::record_batch::RecordBatch;
use brightfield_conformance::LoadDiagnostics;
use brightfield_engine::coordinator::{Coordinator, Interaction};
use brightfield_engine::error::EngineError;
use brightfield_engine::facts::MarkFacts;
use brightfield_engine::nearest::{BinProbe, BinRead, NearestProbe, NearestRead};
use brightfield_engine::{
    assemble_batches, DeclinedMark, Engine, NavigationExtent, RowsAudience, ScanTally, Session,
};
use brightfield_render::axis::{
    axis_kind, axis_scale_word, tick_count_applies, tick_format_applies, tick_format_crosses_axis,
    AxisKind, AxisTargets, PlotAxes,
};
use brightfield_render::canvas_host::SurfaceRect;
use brightfield_render::channel::{Channel, ChannelMap};
use brightfield_render::ink::ChartInk;
use brightfield_render::inset::{resolve_insets_for_marks, DEFAULT_SCALE_INSET};
use brightfield_render::layout::{ChartLayout, Margins};
use brightfield_render::mark::{default_renderers_scaled, find_renderer, MarkRenderer};
use brightfield_render::past_ends::{
    mark_counts_rows_past, render_rows_past, rows_past_band_margins, PastEnds,
};
use brightfield_render::sample_notice::{sample_band_margins, SampleFact};
use brightfield_render::sample_policy;
use brightfield_render::scale::{
    written_domain_applies, written_ends_apply, ColourOverride, ColourScale, PinnedDomains, Scale,
    ScaleSet, SequentialScheme, ViewExtent,
};
use brightfield_render::scene::{
    axis_ends_apply, axis_keys_apply, colour_categories_apply, colour_override_applies,
    colour_reverse_applies, compose_dashboard, draw_plot_with_counting,
    plot_axis_targets_with_rows_past, resolve_pinned_scales_and_rows_past,
    unrestorable_under_sampling, why_drew_nothing, ChartData, DrawnPlot, PlotOptions,
    UnsampledDomains,
};
use brightfield_render::selection::{
    committed_selection_rect, render_committed_selection, CommittedSelection, Selected,
};
pub use brightfield_render::PlotAppearance;
use brightfield_render::{grow_margins_at, resolve_titles};
use brightfield_spec::analysis::{
    analyse_spec, build_brushable_bindings, BrushKind, ChannelField, ComponentPath, SpecAnalysis,
};
use brightfield_spec::ast::{
    Component, ConcatNode, MarkData, ParamNode, PlotNode, SpaceNode, SpecValue,
};
use brightfield_spec::edit::{
    colour_legend_placement, plot_at_path, plot_at_path_mut, LegendPlacement,
};
use brightfield_spec::layout::{
    collect_plot_nodes, grid_switch, literal_attribute, param_held_axis_warnings,
    param_held_colour_warnings, placed_concat_titles_with, placed_plots_with, plot_label,
    read_domains_in, resolve_axis_ends_in, resolve_axis_reverse_in, resolve_colour_pivot,
    resolve_colour_reverse, resolve_colour_scale_diverging, resolve_colour_scale_log,
    resolve_colour_scale_quantile, resolve_colour_scheme_name, resolve_colour_steps,
    resolve_fixed_domains, resolve_grid_lines_in, resolve_plot_insets, resolve_plot_margins,
    resolve_plot_stack_offset, resolve_tick_counts_in, resolve_tick_formats_in, AxisEnds,
    AxisFormat, AxisReverse, DomainReading, DomainReadings, PlotAxis, Rect, ScaleType, StackOffset,
    TickCounts, TickFormats, DEFAULT_QUANTILE_STEPS, PLOT_TITLE_BAND,
};
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, parse_spec_path, Format, ParseOutput, ParseWarning, Spec};
use brightfield_sql::emit::{as_bound_selection_default, plan_for_mark, plan_returns_rows};
use brightfield_sql::ir::{Predicate, SampleRate, ScalarValue};
use brightfield_sql::lower::{compile_selection, NO_SELF_EXCLUDE};
use brightfield_sql::{collect_marks, collect_plot_groups, plot_of_each_mark};
use brightfield_workbench::subject::RunState;
use vello::Scene;

use crate::design::Mode;
use crate::regions::{ink_regions, KnownColumn, RegionJob, RegionsWorker};

/// **The most times composing a dashboard's first screen reads the data
/// file** — whatever the file, and whatever the tile count.
///
/// Zero, and it is zero rather than small for a reason worth stating: a
/// composition that read the file *once* would still read it once per tile
/// the moment somebody added a statement, because "once" does not say where
/// the once comes from. `data_file::open` reads the file into a
/// session-scoped table before the first composition, so a tile's query scans
/// memory and the composition touches the file at no leaf of any plan — see
/// [`brightfield_engine::Session::materialise_source`].
///
/// **This is not a bound on statements or on leaves.** The composition still
/// issues one query per tile and the status band's two counts beside them,
/// and their plans still have leaves; what those leaves read is a table this
/// session built. `ScanTally::file_reads` is the number, `ScanTally::scans`
/// is the other one, and
/// `composing_a_wide_dashboard_reads_the_file_no_more_often_than_a_narrow_one`
/// in the open-scan harness is what holds them apart.
///
/// A file that was not copied is not bounded by this, and the harness does not
/// measure it there. Two branches leave a file uncopied: one too large on disk
/// to attempt ([`crate::data_file::MATERIALISE_UNDER_BYTES`]) and one whose
/// table would not fit the memory budget
/// ([`crate::data_file::MATERIALISE_BUDGET_BYTES`]).
pub const COMPOSITION_FILE_READS: u32 = 0;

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
    /// The plot's brush/point gesture binding, when its spec declares one.
    pub gesture: Option<GestureBinding>,
    /// **This plot's own committed selection, as its raster-local pixel
    /// rectangle** — the same box `ink_committed_selections` washes,
    /// resolved through the *displayed* scales at compose time rather than
    /// recomputed later, on the same standing as the rest of the fields here.
    ///
    /// `None` for a plot holding no selection, one whose constraint cannot be
    /// placed as a rectangle (a category pick), or a one-shot composition
    /// with no session behind it — `ink_committed_selections` writes it
    /// alone, from [`LiveDashboard::present`]. The shell's move gesture is
    /// the one reader: a press inside this rect moves it instead of starting
    /// a fresh sweep.
    pub committed_rect: Option<SurfaceRect>,
    /// The x channel's column on this plot's first mark — the column a
    /// navigation extent over its x axis names. Carried here rather than
    /// re-derived at gesture time because a plot with no brush interactor is
    /// still navigable, so `gesture` cannot be the only place columns live.
    pub x_column: Option<String>,
    /// The y channel's column on this plot's first mark. See
    /// [`PlotHandle::x_column`].
    pub y_column: Option<String>,
    /// **The column this plot's bins are split by**, when one of its marks is
    /// a binned rect whose `fill:` named a column — the fact that decides
    /// whether a normalise control is offered here at all, and the column that
    /// control names in its hover text.
    ///
    /// Read off the drawn mark's channel map
    /// ([`ChannelMap::stacked_group`](brightfield_render::channel::ChannelMap::stacked_group)),
    /// so it is the group the picture was actually composed with. A plot whose
    /// marks carry no stack has none, which is the case for a generated tile —
    /// `the_housing_dashboard_draws_no_normalise_control` reads that page.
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
    /// **The shapes this plot's `geo` layer drew**, when it has one — what a
    /// click on a shape and its tip read. See [`ShapeLayer`].
    pub shapes: Option<ShapeLayer>,
    /// **This plot's navigated extent has no data beneath it** — its own
    /// marks queried clean and drew zero rows apiece, and it stayed placed
    /// (see the empty-under-navigation fallback in `compose_from_results`)
    /// rather than being dropped. `false` for the overwhelming common case:
    /// a plot with real marks drawn, whether navigated or not.
    ///
    /// A fact about the composition rather than an instruction to any
    /// reader: the plot's axes still say where the navigated extent is, and
    /// this says that nothing is there.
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
    /// **Where each part of this plot's axes is drawn** — the title, the tick
    /// labels and the axis line of x and of y, as the render crate reports them
    /// from the axes it drew. In the plot's own scene, the tile's top-left corner
    /// at the origin, so [`Self::rect`] places them on the page; nothing in the
    /// shell works an axis's layout out for itself. A plot that draws no axis
    /// carries none. Read by [`Self::axis_part_at`].
    pub axes: PlotAxes,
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
    /// (`brightfield_spec::layout::plot_frame_fault`), but the window can
    /// place a plot smaller than it declared, and this returns what the layout
    /// holds either way — so a caller clamping into it takes `min` and `max`
    /// rather than `f64::clamp`, which panics on an inverted range.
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
/// `a_brush_on_a_tile_leaves_the_hover_reading_only_what_the_map_still_draws`
/// is what holds it: it brushes a tile and then asks the map about a row that
/// brush excluded.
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
    /// The tick formats the plot wrote for its positional axes, which a readout prints a value
    /// on that axis with.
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
    /// The table the layer reads, when it names one.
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
    /// [`LiveDashboard::present`]; `None` from a composition with no live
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
/// [`LiveDashboard::shape_clause`] answers nothing on such a plot, so a click
/// there would do nothing unsaid (`a_toggle_on_an_unkeyed_map_is_named`). A
/// keyed choropleth earns none
/// (`a_click_selects_every_spelling_of_the_country`).
fn dead_shape_toggles(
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
    let dead = plots.iter().any(|plot| {
        plot.gesture
            .as_ref()
            .is_some_and(|g| g.kind == BrushKind::Shape)
            && !selects(plot)
    });
    if dead {
        vec![ParseWarning::Unimplemented {
            name: brightfield_spec::vocab::InteractorKind::Toggle
                .wire_name()
                .to_string(),
            surface: brightfield_spec::error::NameSurface::Interactor,
            status: brightfield_spec::vocab::InteractorKind::Toggle.status(),
        }]
    } else {
        Vec::new()
    }
}

/// The values of `column` in `batch`, as text, or `None` when the batch has no
/// such column or it does not cast to text.
fn text_column(batch: &RecordBatch, column: &str) -> Option<Vec<Option<String>>> {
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
        _ => None,
    }
}

/// The [`ShapeLayer`] of a plot, given the marks it drew in draw order, the
/// batches and channel maps they were drawn with, the plot's scales, and the
/// tables the Protocol's model says take their shapes through a key.
fn shape_layer(
    drawn: &[usize],
    marks: &[&brightfield_spec::ast::Mark],
    batches: &[Option<RecordBatch>],
    maps: &[ChannelMap],
    scales: &ScaleSet,
    keys: Option<&indexmap::IndexMap<String, brightfield_sql::lower::GeometryKey>>,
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
        Some(MarkData::From { source, .. }) => Some(source.clone()),
        _ => None,
    };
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

/// What one mark encodes, restricted to channels bound to a plain column.
///
/// The **raw option** is what decides, not the channel map: `ChannelMap` maps
/// `y: { count: }` onto the reserved count column and `x: { bin: c }` onto `c`,
/// both of which are columns of the *chart's* query and neither of which is a
/// column of the step's rows. Only a bare string is a column name a row read
/// can project. The channel map is then consulted anyway, because a colour
/// literal is a bare string too and that is the one place the distinction
/// already lives — a literal binds no column there.
fn hover_channels(mark: &brightfield_spec::ast::Mark, map: &ChannelMap) -> Vec<(Channel, String)> {
    READOUT_CHANNELS
        .iter()
        .filter_map(|&channel| {
            let raw = mark.options.get(channel.wire_name())?;
            if !matches!(
                raw,
                brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::String(_))
            ) {
                return None;
            }
            Some((channel, map.get(channel)?.to_string()))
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
    for channel in [Channel::X, Channel::Y] {
        if !scales.get(channel).is_some_and(continuous_numeric_scale) {
            return None;
        }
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
            _ => None,
        })
}

/// The [`HoverLayer`] for a plot, given its mark indices, the marks it
/// **drew** in draw order, and the scales it drew them against.
///
/// The layer that narrows, latest first; the topmost drawn layer when no mark
/// of the plot narrows, which is what an authored single-layer plot gets. When
/// the plot carries a narrowing layer that drew zero rows (for example after a
/// brush emptied the subset), this returns `None` rather than falling back to
/// the unfiltered ghost layer behind it.
///
/// Offers [`HoverKind::Bin`] for a binned rect on continuous numeric scales,
/// and [`HoverKind::Rows`] for a mark binding both positional channels to plain
/// columns on linear scales.
fn hover_layer(
    group_marks: &[usize],
    drawn: &[usize],
    marks: &[&brightfield_spec::ast::Mark],
    maps: &[ChannelMap],
    scales: &ScaleSet,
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
        drawn.last().copied()?
    };
    if let Some(kind) = binned_rect_hover(marks[mark], scales) {
        return Some(HoverLayer {
            mark,
            channels: Vec::new(),
            tick_formats: tick_formats.clone(),
            kind,
        });
    }
    for channel in [Channel::X, Channel::Y] {
        scales.get(channel).and_then(units_per_pixel)?;
    }
    let channels = hover_channels(marks[mark], &maps[mark]);
    let positional = channels
        .iter()
        .filter(|(c, _)| matches!(c, Channel::X | Channel::Y))
        .count();
    (positional == 2).then(|| HoverLayer {
        mark,
        channels,
        tick_formats: tick_formats.clone(),
        kind: HoverKind::Rows,
    })
}

/// A plot's declared interaction, resolved from the spec's brushable-interactor
/// analysis to exactly what the coordinator seam consumes: which selection the
/// gesture writes, as which contributor, over which columns.
#[derive(Clone, Debug)]
pub struct GestureBinding {
    /// The selection name the gesture writes to (`as: $brush` → `"brush"`).
    pub selection: String,
    /// The contributor identity (the parent plot's node path) — crossfilter
    /// self-exclusion compares this, so it is carried, never re-derived.
    pub contributor: ComponentPath,
    /// Which gesture the interactor declared (interval axes / point toggle).
    pub kind: BrushKind,
    /// The x channel's field — a column, or a binned expression — when the
    /// first mark names one.
    pub x_field: Option<ChannelField>,
    /// The y channel's field, when the first mark names one.
    pub y_field: Option<ChannelField>,
}

/// One spec-declared scalar parameter with a slider widget behind it: what the
/// controls rail binds instead of its worked example, when the spec declares
/// anything to bind.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamControl {
    /// The parameter name (`$threshold` → `"threshold"`).
    pub name: String,
    /// Its current value.
    pub value: f64,
    /// Slider minimum, from the input widget's `min:` (0 when unstated).
    pub min: f64,
    /// Slider maximum, from the input widget's `max:` (1 when unstated).
    pub max: f64,
    /// Slider step, from the input widget's `step:` (`None` = continuous).
    pub step: Option<f64>,
}

/// One spec-declared **interval slider**: a single-handle widget whose value is
/// the moving end of an interval pushed into a named *selection*, rather than a
/// scalar written into a param.
///
/// The vendored upstream corpus declares it as ONE node carrying BOTH
/// discriminators — `input: slider` for the widget, `select: …` for what the
/// widget writes — plus `column:` naming the column the interval is over. This
/// crate's component discriminator tests `select` before `input`, so such a
/// node parses as an [`Interactor`](brightfield_spec::ast::Component::Interactor)
/// and can never reach the scalar-param collector, which matches
/// [`Input`](brightfield_spec::ast::Component::Input) only. That is why this is
/// a second control type collected on the interactor side, not a widened
/// `ParamControl`.
///
/// The collection itself lives in the spec crate
/// ([`build_interval_sliders`](brightfield_spec::analysis::build_interval_sliders));
/// this type is the rail's view of it. It used to be collected here, and the
/// cost was that spec analysis could not see a slider's `column:` — so the
/// cross-filter column check, derived from plot channels, never looked at it.
///
/// **Deviation from the upstream node, deliberately.** Upstream writes
/// `select: interval`. In this build `interval` is registered Unimplemented —
/// in the plot-brush position nothing consumes it — so a spec declaring it
/// draws an "cannot render" banner, and promoting the name to Implemented to
/// silence the banner would publish a capability the brush position does not
/// have. The shipped example therefore declares `intervalX`, which is already
/// Implemented and already maps to a real brush kind. The axis letter is inert
/// here: a slider's interval is over the column `column:` names, not over a
/// plotted axis.
#[derive(Clone, Debug, PartialEq)]
pub struct IntervalControl {
    /// The selection this slider contributes to (`as: $window` → `"window"`).
    pub selection: String,
    /// The column the pushed interval is over (`column: elapsed`).
    pub column: String,
    /// The contributor identity crossfilter self-exclusion compares against.
    ///
    /// A standalone slider has **no plot of its own**, so unlike a brush it
    /// cannot borrow a parent plot's path — and it must not, because a slider
    /// with no picture has no picture to spare: it has to filter *every*
    /// subscriber, including a plot that declares it as a child. The path is
    /// therefore synthetic — the widget's own position with an `input[slider]`
    /// leaf — and the leaf is what makes it safe: the engine compares this
    /// string RAW against
    /// [`plot_node_path`](brightfield_spec::analysis::plot_node_path) of each
    /// subscriber mark, and that function's output always ends at a `/plot[i]`
    /// boundary (or at a `/mark[…]` leaf), so it can never equal a path ending
    /// `/input[slider]`.
    ///
    /// Held by `a_plot_that_declares_the_slider_is_still_filtered_by_it`, and
    /// by that one specifically. The structural sibling
    /// (`an_interval_sliders_contributor_matches_no_plot_in_the_spec`) reads
    /// like the guard and is not: give this field `plot_node_path(path)` —
    /// which is exactly what a brush legitimately does — and the structural
    /// test stays GREEN, because in the shipped example the slider and the
    /// plot differ by accident of layout and collide with nothing. Only the
    /// behavioural test, over a plot that declares the slider as its own
    /// child, goes red. Name the test that fails, not the one that looks
    /// like it would.
    pub contributor: ComponentPath,
    /// The widget's `label:`, when it declared one. The rail falls back to the
    /// selection name.
    pub label: Option<String>,
    /// The interval's FIXED end, from the widget's `min:` — a slider's value is
    /// one bound, so the other has to come from the declared range.
    pub min: f64,
    /// The widget's `max:` — the top of the handle's travel.
    pub max: f64,
    /// The widget's `step:` (`None` = continuous).
    pub step: Option<f64>,
    /// The handle's value as the spec declared it (`value:`, defaulting to
    /// `max:` — the whole range admitted, which is what an untouched slider
    /// should mean).
    pub value: f64,
}

impl IntervalControl {
    /// The stable key this control's UI-owned drag state is filed under. The
    /// contributor path is already unique per widget, so it is the key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.contributor.0
    }

    /// The interval `[min, value]` this slider means at `value` — the same
    /// structured clause a plot brush pushes, which is what puts a drag on the
    /// selection path (and so through the pre-aggregation cube) rather than the
    /// param path.
    #[must_use]
    pub fn predicate(&self, value: f64) -> brightfield_engine::SqlPredicate {
        brightfield_engine::SqlPredicate::Interval {
            column: self.column.clone(),
            lo: brightfield_sql::ir::ScalarValue::Float(self.min),
            hi: brightfield_sql::ir::ScalarValue::Float(value),
            meta: None,
        }
    }

    /// The whole interaction this slider means at `value`.
    #[must_use]
    pub fn interaction(&self, value: f64) -> Interaction {
        Interaction::Select {
            name: self.selection.clone(),
            contributor: self.contributor.clone(),
            predicate: self.predicate(value),
        }
    }
}

/// One composited dashboard ready to present: the merged Vello scene, its
/// logical bounding size, and the spec's declared title (for the window chrome).
pub struct Composed {
    /// The single composited Vello scene (all plots placed on the page plane).
    pub scene: Scene,
    /// [`Self::scene`] before the overlays a live dashboard draws over it (the
    /// dense regions and the committed selections), when a live dashboard
    /// composed it. [`LiveDashboard::reink`] draws the overlays again over a
    /// copy of it, so a region answer that lands changes the page without the
    /// marks being queried and composed again.
    pub(crate) bare: Option<Scene>,
    /// Dashboard width in logical pixels.
    pub width: u32,
    /// Dashboard height in logical pixels.
    pub height: u32,
    /// The spec's `meta.title`, if declared.
    pub title: Option<String>,
    /// The placed plots, with the scales and gesture bindings each was
    /// composed against. Empty only for [`Composed::empty`].
    pub plots: Vec<PlotHandle>,
    /// The spec's slider-backed scalar params, for the controls rail.
    pub params: Vec<ParamControl>,
    /// The spec's interval sliders — the selection-writing half of the rail.
    pub intervals: Vec<IntervalControl>,
    /// What the load of this spec had to SAY: the parts of it brightfield
    /// cannot draw, and every warning the parse and the analysis produced.
    ///
    /// It rides on the composition because the composition is what the window
    /// receives, and a diagnostic that arrives separately from the picture it
    /// is about is a diagnostic that arrives at the wrong time. Empty for a
    /// spec that renders whole — which is most of them, and is why a surface
    /// can draw this unconditionally without becoming noise.
    pub diagnostics: LoadDiagnostics,
    /// The run-state of materialised data this preview shows, when it shows
    /// any — the honesty channel at the preview surface.
    ///
    /// `None` means the preview makes **no currency claim**: the compose
    /// paths in this module set `None` because they execute their queries
    /// live for this very composition (nothing previewed here outlived an
    /// edit). A caller whose spec reads output materialised by a pipeline
    /// run annotates via [`Composed::with_run_state`], **ingesting** the
    /// state from that run's contract — it is never computed here.
    ///
    /// The render is [`Composed::run_state_line`]: minimal but real, so an
    /// annotated stale preview is never presented bare. Fuller status chrome
    /// arrives with the chart-side status work and must consume this same
    /// vocabulary rather than define a second one.
    pub run_state: Option<RunState>,
    /// The marks whose query the engine REFUSED for this composition — empty
    /// for every composition that ran whole, which is nearly all of them.
    ///
    /// A mark whose query fails is dropped from the picture and the rest of
    /// the dashboard still draws, which is the right posture: one bad mark
    /// must not take a window down. What was missing is the other half. The
    /// drop went to stderr and nowhere else, so the visible result of, say, an
    /// interval slider naming a column its source does not have was a chart
    /// that emptied itself under a handle that claimed to be filtering it —
    /// indistinguishable, on screen, from a filter that matched no rows.
    ///
    /// It rides on the composition for the reason [`Self::diagnostics`] does:
    /// a diagnostic that arrives separately from the picture it is about
    /// arrives at the wrong time.
    pub mark_faults: Vec<MarkFault>,
    /// **The mode this picture's ink was resolved in.** The colours in
    /// [`Self::scene`] — the chart surface, the grid, the axes, the marks, the
    /// legend — came from this mode's tokens, and the scene is a finished
    /// raster-ready object that cannot be re-inked in place.
    /// `no_light_paint_reaches_the_dark_canvas` in `brightfield-render`'s
    /// `tests/dark_canvas.rs` is what holds the enumeration.
    ///
    /// It rides on the composition because a surface that draws the scene knows
    /// which mode the WINDOW is in and, without this, has no way to tell
    /// whether the picture it is about to paint agrees. That is the whole of
    /// the defect: the chart raster's cache key already carried `dark`, so a
    /// theme switch re-rastered — the same light scene, onto a differently
    /// toned base.
    ///
    /// [`crate::app::ChartDoc::set_mode`] is the reader: it re-presents through
    /// the live session when this disagrees with the mode in force, and the
    /// crate-private `ChartDoc::present` calls it before it rasters.
    pub mode: Mode,
    /// How many of the table's rows are currently selected, against the
    /// table's own total — both counted by the engine, never by measuring a
    /// batch this composition already fetched. `None` when the spec has no
    /// ghost/subset device for `ghost_subset_marks` to find (a hand-authored
    /// plot with one layer, say), which is the honest answer: there is no
    /// predicate seam here to read a count off.
    pub rows: Option<RowCount>,
}

/// The status band's row count: how many of [`Self::total`] the current
/// selection state admits.
///
/// Both counted the SAME way [`brightfield_engine::Session::step_rows_count`]
/// counts a mark's step — `count(*)` over the exact SQL that mark's own rows
/// query runs, not a client-side count of a fetched batch — the test
/// `computing_the_row_count_fetches_no_full_table_result` holds that. So this
/// reads the same predicate a brush pushed rather than a second compilation
/// of it. See `compute_row_count` (this module) for where the two marks come
/// from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowCount {
    /// Rows the current selection state admits — the count under the ghost
    /// device's subset layer (`filterBy: $sel`), which is the compiled
    /// predicate a brush pushed.
    pub selected: u64,
    /// The table's own total — the count under the same device's ghost layer,
    /// which never narrows. Read from the engine, not from a file's own
    /// metadata: a Parquet's row-group header can be stale or absent, and this
    /// is the number DuckDB itself just counted.
    pub total: u64,
}

/// **The fault a map says when its table has no outlines and no key to a table of them**, in
/// place of DuckDB's missing-column error, or `None` for any other fault
/// (`a_choropleth_whose_join_lost_its_relationship_says_so`).
///
/// A country join holds each row's code and no outline: a map over it takes each outline from the
/// countries through the relationship the Protocol's model records
/// ([`crate::boundaries::geometry_keys`]). With that relationship gone, or the model unreadable,
/// the layer would read an outline column the table does not have.
fn unkeyed_outline_fault(
    mark: &brightfield_spec::ast::Mark,
    keys: Option<&indexmap::IndexMap<String, brightfield_sql::lower::GeometryKey>>,
    error: &str,
) -> Option<String> {
    if mark.kind != MarkKind::Geo {
        return None;
    }
    let Some(MarkData::From { source, .. }) = &mark.data else {
        return None;
    };
    if keys.is_some_and(|k| k.contains_key(source)) {
        return None;
    }
    let column = brightfield_spec::layout::resolve_geometry_column(mark);
    let missing = error.contains(&format!("\"{column}\"")) && error.contains("not found");
    missing.then(|| {
        format!(
            "{source} has no column {column} of outlines, and the Protocol's model records no \
             relationship from {source} to a table of shapes such as {countries}, so the map has \
             no outlines to draw; choose the choropleth again to record it",
            countries = crate::boundaries::COUNTRIES
        )
    })
}

/// One mark the engine would not run, and what it said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkFault {
    /// The mark's index in the spec's mark order.
    pub mark: usize,
    /// The engine's own words — for a cross-filter onto a column the source
    /// does not expose, DuckDB's binder names the column and lists the ones
    /// that exist, which is the whole of what an author needs.
    pub message: String,
}

impl std::fmt::Display for MarkFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "mark {} did not run: {}", self.mark, self.message)
    }
}

impl Composed {
    /// A dashboard with no plots on it: an empty scene, no area, no title.
    ///
    /// [`compose_spec`] never produces this — it returns `Err` when nothing
    /// rendered, and a dashboard's size is the union of its placed plots' rects,
    /// so any success has area. This exists for
    /// [`brightfield_workbench::audit`], which constructs every pane of a view
    /// and asks it what it shows over a document with nothing in it, and so
    /// needs "nothing in it" to be a value that can be built without a spec, a
    /// device or a window.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            scene: Scene::new(),
            bare: None,
            width: 0,
            height: 0,
            title: None,
            plots: Vec::new(),
            params: Vec::new(),
            intervals: Vec::new(),
            diagnostics: LoadDiagnostics::default(),
            run_state: None,
            mark_faults: Vec::new(),
            mode: Mode::Light,
            rows: None,
        }
    }

    /// Attach what the load of this spec had to say. Consumes and returns
    /// `self` for the reason [`Composed::with_run_state`] does: the
    /// attachment happens at the compose call site rather than as a mutation
    /// something else can forget to make.
    ///
    /// What the composition itself found (a tick format on an axis of the
    /// other kind, known only once the data has typed the axes) is kept and put
    /// after the load's, so attaching the load's diagnostics does not drop it.
    #[must_use]
    pub fn with_diagnostics(mut self, diagnostics: LoadDiagnostics) -> Self {
        self.diagnostics = diagnostics.merged(std::mem::take(&mut self.diagnostics));
        self
    }

    /// Attach the status band's row count. Consumes and returns `self` for the
    /// reason [`Composed::with_diagnostics`] does: the compose call site is
    /// where the `Session` `compute_row_count` needs is still in scope, so
    /// the attachment has to happen there rather than as a mutation something
    /// else could forget to make.
    #[must_use]
    pub fn with_row_count(mut self, rows: Option<RowCount>) -> Self {
        self.rows = rows;
        self
    }

    /// Annotate this preview with the run-state of the materialised data it
    /// shows, read off the run's contract by the caller. Consumes and returns
    /// `self` so the annotation happens at the compose call site, not as a
    /// mutation something else can forget to make.
    #[must_use]
    pub fn with_run_state(mut self, state: RunState) -> Self {
        self.run_state = Some(state);
        self
    }

    /// The one-line run-state banner this preview draws, when it previews
    /// materialised run output at all. `None` for a live-queried dashboard —
    /// no claim is made, so no label is owed.
    ///
    /// The words and tone come from the workbench vocabulary
    /// ([`RunState::label`] / [`RunState::gloss`]), so a stale preview here
    /// and a stale step in the inspector say it the same way — and a preview
    /// annotated stale can never render the fresh line.
    #[must_use]
    pub fn run_state_line(&self) -> Option<String> {
        self.run_state
            .map(|s| format!("data {} — {}", s.label(), s.gloss()))
    }
}

/// Run a Mosaic spec at `spec_path` through parse → analyse → engine → execute →
/// per-plot scene → composite, returning the [`Composed`] dashboard.
///
/// # Errors
///
/// Returns a human-readable message if any pipeline stage fails or no mark
/// renders.
pub fn compose_spec(spec_path: &str) -> Result<Composed, String> {
    compose_spec_sampled(spec_path, None)
}

/// [`compose_spec`] with the ink resolved for `mode`.
///
/// The one-shot composition is the path with no session behind it — the capture
/// tiers and the pixel baselines — so it is the path that cannot be re-inked
/// later. A caller here says which mode it is photographing and gets that
/// picture; [`compose_spec`] is this at [`Mode::Light`], which is what the light
/// baselines are recorded against.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_in_mode(spec_path: &str, mode: Mode) -> Result<Composed, String> {
    let parsed = parse_spec_path(spec_path).map_err(|e| format!("parse error: {e}"))?;
    compose(
        parsed,
        Some(source_name(spec_path)),
        Path::new(spec_path).parent(),
        None,
        Rect::zero(),
        mode,
    )
}

/// [`compose_spec`] at an explicit pushed-down sample rate.
///
/// `None` is [`compose_spec`] exactly. `Some(rate)` makes every row-level mark
/// draw one row in `rate.modulus()` and say so in its own ink — the switch
/// `--force-sample` turns, so that ONE spec can produce a complete PNG and a
/// sampled PNG over the SAME rows. That comparison is the point: judging the
/// treatment against a different, denser dataset would confound it with the
/// density.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_sampled(
    spec_path: &str,
    sample: Option<SampleRate>,
) -> Result<Composed, String> {
    let parsed = parse_spec_path(spec_path).map_err(|e| format!("parse error: {e}"))?;
    compose(
        parsed,
        Some(source_name(spec_path)),
        Path::new(spec_path).parent(),
        sample,
        Rect::zero(),
        Mode::Light,
    )
}

/// [`compose_spec`], with the session **kept**: the live dashboard holding
/// the DuckDB session for interaction, plus its first composite. What the
/// window boots a command-line chart spec through, so a brush has something
/// to re-query; the one-shot [`compose_spec`] remains the capture tiers'
/// deterministic path.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn live_spec(spec_path: &str) -> Result<(LiveDashboard, Composed), String> {
    live_spec_sampled(spec_path, None)
}

/// [`live_spec`] at an explicit pushed-down sample rate — the live window's
/// half of `--force-sample`, so the window and the captures are judged at the
/// same rate rather than one of them being taken on trust.
///
/// # Errors
///
/// As [`live_spec`].
pub fn live_spec_sampled(
    spec_path: &str,
    sample: Option<SampleRate>,
) -> Result<(LiveDashboard, Composed), String> {
    let parsed = parse_spec_path(spec_path).map_err(|e| format!("parse error: {e}"))?;
    let mut dash = LiveDashboard::load_parsed(
        parsed,
        Some(source_name(spec_path)),
        Path::new(spec_path).parent(),
    )?;
    // Only when the caller named one. The constructor has already applied the
    // policy's answer, and `set_sample(None)` would erase it — turning an
    // automatic sample off is not what "no `--force-sample` on the command
    // line" means.
    if sample.is_some() {
        dash.set_sample(sample);
    }
    let composed = dash.present()?;
    Ok((dash, composed))
}

/// The same pipeline over spec **text** rather than a file.
///
/// What it exists for: the starting points in [`crate::starts`] are
/// `include_str!`-ed into the binary, so there is no path to hand
/// [`compose_spec`] — and inventing one by resolving `examples/` relative to
/// the working directory is exactly the decoy this replaces, since it works
/// from the repo root and nowhere else.
///
/// `base_dir` is where relative `file:` paths in the spec resolve; `None` for
/// a spec whose data is inline, which every embedded start's is.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_str(source: &str, base_dir: Option<&Path>) -> Result<Composed, String> {
    compose_spec_str_at(source, base_dir, Rect::zero())
}

/// [`compose_spec_str`] into a box the caller names, in logical pixels.
///
/// [`Rect::zero`] is [`compose_spec_str`] exactly. A positive extent on an axis
/// is the size the composition is laid out to on that axis, whatever the spec
/// declares — the one-shot half of what a resizable pane does through
/// [`LiveDashboard::set_viewport`].
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_str_at(
    source: &str,
    base_dir: Option<&Path>,
    viewport: Rect,
) -> Result<Composed, String> {
    compose_spec_str_in(source, base_dir, viewport, Mode::Light)
}

/// [`compose_spec_str_at`] with the ink resolved for `mode`, for a one-shot
/// picture drawn in a window of either mode: the reason
/// [`compose_spec_in_mode`] gives, over spec text.
///
/// # Errors
///
/// As [`compose_spec`].
pub fn compose_spec_str_in(
    source: &str,
    base_dir: Option<&Path>,
    viewport: Rect,
    mode: Mode,
) -> Result<Composed, String> {
    let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
    compose(parsed, None, base_dir, None, viewport, mode)
}

/// [`compose_spec_str_in`] with the session confined to the folders in `allowed`, with other
/// files, the network and extension loading closed to it
/// ([`brightfield_engine::LoadOptions::confined_to`],
/// `restricted_drawing_reads_only_shipped_results`). What a Protocol nobody has trusted is drawn
/// through, from the result files it carries.
///
/// # Errors
///
/// As [`compose_spec_str_in`], and a source outside `allowed`, which DuckDB refuses.
pub fn compose_spec_str_confined(
    source: &str,
    base_dir: Option<&Path>,
    viewport: Rect,
    mode: Mode,
    allowed: &[PathBuf],
) -> Result<Composed, String> {
    let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
    let options = brightfield_engine::LoadOptions {
        network: brightfield_engine::NetworkPolicy::Disabled,
        confined_to: Some(allowed.to_vec()),
        ..brightfield_engine::LoadOptions::default()
    };
    compose_with(parsed, None, base_dir, None, viewport, mode, &options)
}

/// The name a diagnostic cites for a spec loaded from a path: its file name,
/// which is what the reader has open, not the absolute path they did not type.
fn source_name(spec_path: &str) -> String {
    Path::new(spec_path).file_name().map_or_else(
        || spec_path.to_string(),
        |n| n.to_string_lossy().to_string(),
    )
}

/// Everything after the parse, shared by both entry points above.
///
/// Takes the whole [`ParseOutput`] rather than `.spec` out of it, and that is
/// the point: the previous signature took a `Spec`, so `.warnings` had to be
/// dropped at each call site to satisfy it, and all four of them did. A
/// function that cannot be called without the warnings is the only version of
/// this that stays fixed.
#[allow(clippy::too_many_arguments)]
fn compose(
    parsed: ParseOutput,
    source: Option<String>,
    spec_dir: Option<&Path>,
    sample: Option<SampleRate>,
    viewport: Rect,
    mode: Mode,
) -> Result<Composed, String> {
    compose_with(
        parsed,
        source,
        spec_dir,
        sample,
        viewport,
        mode,
        &brightfield_engine::LoadOptions::default(),
    )
}

/// [`compose`], loading the session with `options`.
#[allow(clippy::too_many_arguments)]
fn compose_with(
    parsed: ParseOutput,
    source: Option<String>,
    spec_dir: Option<&Path>,
    sample: Option<SampleRate>,
    viewport: Rect,
    mode: Mode,
    options: &brightfield_engine::LoadOptions,
) -> Result<Composed, String> {
    let spec = parsed.spec;
    let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
    let diagnostics = LoadDiagnostics::collect(source, &spec, &parsed.warnings, &analysis.warnings);

    let engine = Engine::new();
    let load = engine
        .load_spec_with(spec.clone(), analysis, spec_dir, options)
        .map_err(|e| format!("engine error: {e}"))?;
    let mut session = load.session;
    if let Some(dir) = spec_dir {
        session.set_geometry_keys(crate::boundaries::geometry_keys_in(dir));
    }
    // Resolved BEFORE `execute_all`, which is the whole of the requirement: the
    // first SQL each row-level mark issues already carries the predicate, so no
    // full result set is ever materialised and discarded.
    session.set_sample(resolved_sample(&session, sample));

    // Execute every mark; assemble all its result chunks into one drawable batch.
    let results = session.execute_all();
    let facts = unsampled_facts(&mut session, results.len());
    // A one-shot compose never navigates, so nothing can have declined; read it
    // through the same helper anyway rather than hard-coding the empty answer.
    let beyond = marks_beyond_frame(&session, &spec, results.len());
    // Read BEFORE `results` is moved into `compose_from_results` below.
    let rows = compute_row_count(&session, &spec);
    Ok(compose_from_results(
        &spec,
        results,
        &facts,
        &ViewExtents::new(),
        &beyond,
        &mut PlotPins::new(),
        &mut None,
        viewport,
        mode,
        // A one-shot compose passes an empty `ViewExtents::new()` above, so
        // the empty-under-navigation fallback below has no navigated plot to
        // act on — passed anyway rather than `None`, so this path is
        // exercised against a real session shape here, not just the live one.
        Some(&session),
    )?
    .with_diagnostics(diagnostics)
    .with_row_count(rows))
}

/// A live, session-holding dashboard — the push-down seam at the presentation
/// layer (per the push-down architecture: interactions are queries).
///
/// The one-shot [`compose_spec`] path parses, executes once, composites, and
/// **drops the session**: there is no path for a later brush or slider to
/// re-query. [`LiveDashboard`] instead HOLDS a [`Coordinator`] — and therefore
/// the live DuckDB session — across frames. An interaction is handed to
/// [`LiveDashboard::apply`], which resolves it to a predicate/param the engine
/// pushes into DuckDB, re-queries the affected marks, and re-composites through
/// the identical layout/scene path the first paint took (`compose_from_results`).
/// No frame is ever built by filtering a materialised batch in Rust — the filter
/// is in the emitted SQL.
///
/// This is the synchronous handle a single-window presenter drives on its own
/// thread. The off-UI-thread interaction path (coalescing + interrupt +
/// generation-stamped supersession, forced by a sustained drag) is
/// [`brightfield_engine::coordinator::QueryLoop`]; wiring its channels into a
/// specific egui event loop is the chrome layer's concern, not this seam's.
pub struct LiveDashboard {
    coordinator: Coordinator,
    spec: Spec,
    diagnostics: LoadDiagnostics,
    /// **The directory this dashboard's relative `file:` sources were resolved
    /// against**: the `spec_dir` its own load was handed, kept so a later load
    /// off the same document cannot resolve them against a different one.
    ///
    /// It lives here for the reason [`Self::mode`] does — a re-load after a
    /// gesture has to carry it, and a base a gesture path re-derives is a base
    /// that can differ from the one the picture was built on. It did:
    /// [`crate::app::ChartDoc::set_plot_scale`] took the parent of the
    /// document's spec file, which for a dashboard generated from a data file
    /// is the scratch directory that generated spec was written to and is
    /// nowhere near the data. A table opened by a relative path drew its
    /// picture and then lost it on the first switch thrown, because the
    /// re-load asked DuckDB for the relative path under the scratch directory.
    ///
    /// `None` is the process's working directory — what the file readers
    /// resolve a relative path against when no base is given, which is an
    /// answer and not a missing one.
    base_dir: Option<PathBuf>,
    /// What each plot's axes are DRAWN at, keyed by plot node path — the
    /// render-side half of navigation.
    ///
    /// It exists beside the session's own extent store for one reason: a pan
    /// moves the frame on every pointer sample and re-queries once, when the
    /// gesture settles. Between those two moments the axes have to be somewhere,
    /// and that somewhere cannot be the session — writing the session per sample
    /// is the per-frame re-query the settle rule exists to prevent.
    ///
    /// The two cannot drift, because [`LiveDashboard::apply`] writes this one
    /// from the settled interaction itself rather than trusting a caller to
    /// keep them in step. At rest they are equal, and
    /// `the_two_extent_stores_agree_once_a_gesture_has_settled` holds that.
    view_extents: ViewExtents,
    /// What each `Domain: Fixed` plot's axes are pinned to — the frame of
    /// reference a spec asked to hold while filters move the rows.
    ///
    /// It lives here because it is the only thing in the composition that is
    /// deliberately NOT a function of the current query: a pin is captured
    /// from the first composition and re-applied to every later one, so it has
    /// to outlive the composition that produced it. The one-shot compose path
    /// holds no equivalent and needs none.
    pins: PlotPins,
    /// The plots the last composition drew a legend at the right of, by path,
    /// each with the width its band took, or `None` before the first. The next composition carves its bands from
    /// these first, so a plot whose file and scales disagree about its legend
    /// (a legend item left over a plot with nothing on colour) is drawn once
    /// per composition rather than twice. Like [`Self::pins`], it outlives the
    /// composition that produced it; the one-shot path starts from the file.
    right_legends: Option<Vec<crate::legend::RightBand>>,
    /// The box this dashboard composes into, in logical pixels — what a
    /// surface hands over through [`LiveDashboard::set_viewport`] once it
    /// knows how much room the chart has.
    ///
    /// [`Rect::zero`] until one does, which is the offer that means "no offer":
    /// a dashboard nobody has sized composes at the spec's own declared size,
    /// so the capture tiers and the boot paint are unchanged by the existence
    /// of this field.
    viewport: Rect,
    /// Whether the session's current sample rate is [`automatic_sample`]'s
    /// answer, rather than one a caller named through [`LiveDashboard::set_sample`]
    /// (which is how `--force-sample` reaches here — see [`live_spec_sampled`]).
    ///
    /// The ceiling policy is a function of the row count INSIDE the current
    /// extent, so a settled navigation — the one interaction that changes what
    /// is inside the extent — re-derives it. But `an_explicit_rate_outranks_the_policy`
    /// holds in both directions: a rate someone named must not be quietly
    /// refined, or coarsened, the next time the reader zooms. This flag is how
    /// [`LiveDashboard::apply`] tells "the policy chose this, re-ask it" from
    /// "a caller chose this, leave it alone".
    sample_is_automatic: bool,
    /// **The mode a composition off this dashboard is inked in.**
    ///
    /// [`Mode::Light`] until a surface says otherwise through
    /// [`LiveDashboard::set_mode`], which is what keeps a caller that has not
    /// been taught the mode drawing exactly what it drew before.
    ///
    /// It lives here rather than being handed to [`LiveDashboard::present`] per
    /// call for the reason [`Self::viewport`] does: a re-present after a gesture
    /// has to carry it too, and a parameter the gesture path could forget is a
    /// dashboard that reverts to light on the first brush.
    mode: Mode,
    /// How many pages [`LiveDashboard::present`] has composed, for
    /// [`LiveDashboard::composes`].
    composes: usize,
    /// The region runs of this dashboard's plots, and their answers, which
    /// [`LiveDashboard::present`] draws. Here rather than on the document so
    /// that every re-present draws them, and a dashboard rebuilt from a new
    /// spec starts with none.
    regions: RegionsWorker,
    /// The table's columns as the open profiled them, with how each one's
    /// axis prints it, which the region names are read through. Empty for a
    /// dashboard no data file was opened into; a region run then profiles the
    /// rows it reads.
    region_columns: Vec<KnownColumn>,
    /// The analyst's column each table that takes its shapes through a key was
    /// matched from, as the model in [`Self::base_dir`] records it
    /// ([`crate::boundaries::source_columns_in`]): the column a click on one of
    /// its shapes selects rows by. Empty with no model.
    source_columns: indexmap::IndexMap<String, String>,
    /// The rows of each keyed table that matched no shape, as
    /// [`brightfield_engine::Session::unmatched`] counted them, keyed by the
    /// table. Counted once and kept, since a selection does not move the count
    /// and a whole-table read on every gesture would slow the page; emptied
    /// when the spec is reloaded, as the tables may have been made again.
    unmatched: HashMap<String, Option<brightfield_engine::Unmatched>>,
    /// Whether the dashboard names saved charts, whose plots it does not edit.
    names_charts: bool,
    /// Whether this dashboard's live spec is currently stacked by [`Self::set_column_stack`].
    column_stacked: bool,
    /// Optional uniform pixel height for column tiles when the grid's columns
    /// view draws fixed chart rows.
    column_tile_height: Option<f64>,
    /// Ephemeral per-tile attributes (`xScale`, `yScale`, `xLabel`) before the
    /// grid's columns view overrode them, keyed by `(plot_path, attr_key)`.
    /// `None` records that no attribute stood there.
    grid_scale_saved: BTreeMap<(String, String), Option<SpecValue>>,
    /// Per-plot placement override for scoped partial composition in list/wide
    /// grid modes (`None` uses the full spec layout).
    plot_placements: Option<Vec<PlotPlacement>>,
    /// Uncapped per-mark SQL-keyed result cache used during scoped composition
    /// so unchanged ghost/contributor marks and previously queried visible marks
    /// avoid redundant DuckDB execution.
    mark_cache: Vec<Option<(String, Vec<RecordBatch>)>>,
    /// Session sample rate last held when `mark_cache` was populated.
    mark_cache_sample: Option<SampleRate>,
}

/// Per-plot placement instruction for partial/re-homed compositions such as
/// column lists: draw the hero at its spec rect, draw an on-screen tile at an
/// explicit size and appearance, or skip composing and querying an off-screen
/// plot while keeping `Composed::plots` indices aligned with tile columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlotPlacement {
    /// Compose at the spec's hero rect with full appearance.
    Hero,
    /// Re-home into the grid pane at exact logical `(width, height)` with the
    /// chosen appearance.
    Tile {
        width: f32,
        height: f32,
        appearance: PlotAppearance,
    },
    /// Off screen: skip query and composition, emitting a zero-sized stub
    /// [`PlotHandle`].
    Skip,
}

/// Maximum tile count above which wide tables switch to viewport-scoped
/// plot composition even in `Rows` and `Charts` modes.
pub const WIDE_GRID_TILE_LIMIT: usize = 24;

/// Build hero-only placements for wide generated dashboards when no tile list
/// or chart grid is on screen (`None` for ordinary tables up to
/// [`WIDE_GRID_TILE_LIMIT`]).
#[must_use]
pub(crate) fn wide_hero_placements(plot_len: usize, has_hero: bool) -> Option<Vec<PlotPlacement>> {
    if plot_len <= WIDE_GRID_TILE_LIMIT {
        return None;
    }
    let mut placements = vec![PlotPlacement::Skip; plot_len];
    if has_hero && plot_len > 0 {
        placements[0] = PlotPlacement::Hero;
    }
    Some(placements)
}

/// Target value for an ephemeral grid columns-view attribute override.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GridAttrTarget {
    /// Override `xScale`/`yScale` to `ScaleType`, preserving absent baseline
    /// when `Linear`.
    Scale(ScaleType),
    /// Override a plot attribute (such as `xLabel: null`) explicitly.
    Value(Option<SpecValue>),
}

type ExecutedMarks = (
    Vec<Result<Vec<RecordBatch>, EngineError>>,
    Vec<Option<MarkFacts>>,
);

/// What each plot's axes are drawn at, keyed by plot node path.
pub type ViewExtents = HashMap<String, ViewExtent>;

/// What each plot's `Domain: Fixed` axes are pinned to, keyed by plot node
/// path. Absent for a plot whose spec asks for no pin.
pub type PlotPins = HashMap<String, PinnedDomains>;

/// The render-side extent of an engine-side navigation extent — the one
/// conversion between the two, so a bound cannot be transcribed differently in
/// two places.
#[must_use]
pub fn view_extent_of(extent: &NavigationExtent) -> ViewExtent {
    ViewExtent {
        x: extent.x.as_ref().map(|a| (a.min, a.max)),
        y: extent.y.as_ref().map(|a| (a.min, a.max)),
    }
}

/// A loaded dashboard whose automatic sample is not decided yet, from
/// [`LiveDashboard::load_parsed_unsampled`] or [`LiveDashboard::load_str_unsampled`].
///
/// An open copies each small file it reads into the session before anything is drawn over it.
/// The sample is decided by counting the rows each row-level mark would draw, so deciding it at
/// load would read the file once per such mark ahead of the copy. This holds the dashboard while
/// its sources are copied, and the field is private, so the dashboard is reached through
/// [`UnsampledDashboard::sampled`], which decides the sample.
#[must_use = "a dashboard is drawn only once its sample is decided by `sampled`"]
pub struct UnsampledDashboard(LiveDashboard);

impl UnsampledDashboard {
    /// [`LiveDashboard::materialise_source`].
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::materialise_source`]: the view is left in place.
    pub fn materialise_source(&mut self, name: &str, budget_bytes: u64) -> Result<(), String> {
        self.0.materialise_source(name, budget_bytes)
    }

    /// Decide the automatic sample over the sources as they now stand, and hand the dashboard
    /// over.
    pub fn sampled(self) -> LiveDashboard {
        LiveDashboard::sampled_by_policy(self.0)
    }
}

impl LiveDashboard {
    /// Load a spec and hold its session live for interaction. `spec_dir` is
    /// where relative `file:` paths resolve (`None` for inline-data specs).
    ///
    /// The caller here holds an already-parsed [`Spec`] and therefore no
    /// parse warnings, so the diagnostics this dashboard reports cover the
    /// preflight walk and the analysis only. A caller that still has its
    /// `ParseOutput` should use [`LiveDashboard::load_parsed`] and keep the
    /// whole picture.
    ///
    /// # Errors
    ///
    /// As [`compose_spec`]: a human-readable message on analyse / load failure.
    pub fn load(spec: Spec, spec_dir: Option<&Path>) -> Result<Self, String> {
        let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
        let diagnostics = LoadDiagnostics::collect(None, &spec, &[], &analysis.warnings);
        let coordinator = Coordinator::load(spec.clone(), analysis, spec_dir)
            .map_err(|e| format!("engine error: {e}"))?;
        Ok(Self::sampled_by_policy(Self::keyed_by_model(
            Self::raw_hidden(Self {
                coordinator,
                spec,
                diagnostics,
                base_dir: spec_dir.map(Path::to_path_buf),
                view_extents: ViewExtents::new(),
                pins: PlotPins::new(),
                right_legends: None,
                viewport: Rect::zero(),
                sample_is_automatic: false,
                mode: Mode::Light,
                composes: 0,
                regions: RegionsWorker::default(),
                region_columns: Vec::new(),
                source_columns: indexmap::IndexMap::new(),
                unmatched: HashMap::new(),
                names_charts: false,
                column_stacked: false,
                column_tile_height: None,
                grid_scale_saved: BTreeMap::new(),
                plot_placements: None,
                mark_cache: Vec::new(),
                mark_cache_sample: None,
            }),
        )))
    }

    /// `dash`, with its session told which tables take their outlines from
    /// another table through a key, as the model file in its spec's folder
    /// records them ([`crate::boundaries::geometry_keys_in`]). A folder with
    /// no model file names none, and every query is emitted as before.
    fn keyed_by_model(mut dash: Self) -> Self {
        if let Some(dir) = &dash.base_dir {
            let keys = crate::boundaries::geometry_keys_in(dir);
            dash.coordinator.session_mut().set_geometry_keys(keys);
            dash.source_columns = crate::boundaries::source_columns_in(dir);
        }
        dash
    }

    /// `dash`, with the text its source's casts keep beside each cast column
    /// hidden from the grid — see [`crate::flat_cast::raw_columns_declared`].
    fn raw_hidden(mut dash: Self) -> Self {
        dash.hide_raw_columns();
        dash
    }

    /// Hide from the grid the raw columns this dashboard's spec declares.
    fn hide_raw_columns(&mut self) {
        let raw = crate::flat_cast::raw_columns_declared(&self.spec);
        self.coordinator.session_mut().set_hidden_columns(raw);
    }

    /// Put the automatic rate on a freshly-loaded dashboard, before anything
    /// has executed.
    ///
    /// [`LiveDashboard::load`] goes through here, and [`LiveDashboard::load_parsed`]
    /// and [`LiveDashboard::load_str`] do by way of [`UnsampledDashboard::sampled`],
    /// which a file-opening path that copies its file calls once the copy is made,
    /// so a document opened from a file, from spec text or from an embedded start
    /// is decided the same way.
    /// A caller with a rate of its own overrides afterwards with
    /// [`LiveDashboard::set_sample`] — see [`live_spec_sampled`], which is why
    /// that call is conditional there rather than unconditional.
    fn sampled_by_policy(mut dash: Self) -> Self {
        let rate = automatic_sample(dash.coordinator.session());
        dash.coordinator.session_mut().set_sample(rate);
        dash.sample_is_automatic = true;
        dash
    }

    /// Load from a whole [`ParseOutput`], keeping its warnings.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_parsed(
        parsed: ParseOutput,
        source: Option<String>,
        spec_dir: Option<&Path>,
    ) -> Result<Self, String> {
        Ok(Self::load_parsed_unsampled(parsed, source, spec_dir)?.sampled())
    }

    /// [`LiveDashboard::load_parsed`], with the automatic sample left to decide until
    /// [`UnsampledDashboard::sampled`], so the sources it reads can be copied into the session
    /// first.
    ///
    /// The sample is decided by counting what each row-level mark would draw, and over a view on a
    /// file each count reads and parses the file. Decided after the copy, the counts read the copy.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_parsed_unsampled(
        parsed: ParseOutput,
        source: Option<String>,
        spec_dir: Option<&Path>,
    ) -> Result<UnsampledDashboard, String> {
        let spec = parsed.spec;
        let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
        let diagnostics =
            LoadDiagnostics::collect(source, &spec, &parsed.warnings, &analysis.warnings);
        let coordinator = Coordinator::load(spec.clone(), analysis, spec_dir)
            .map_err(|e| format!("engine error: {e}"))?;
        Ok(UnsampledDashboard(Self::keyed_by_model(Self::raw_hidden(
            Self {
                coordinator,
                spec,
                diagnostics,
                base_dir: spec_dir.map(Path::to_path_buf),
                view_extents: ViewExtents::new(),
                pins: PlotPins::new(),
                right_legends: None,
                viewport: Rect::zero(),
                sample_is_automatic: false,
                mode: Mode::Light,
                composes: 0,
                regions: RegionsWorker::default(),
                region_columns: Vec::new(),
                source_columns: indexmap::IndexMap::new(),
                unmatched: HashMap::new(),
                names_charts: false,
                column_stacked: false,
                column_tile_height: None,
                grid_scale_saved: BTreeMap::new(),
                plot_placements: None,
                mark_cache: Vec::new(),
                mark_cache_sample: None,
            },
        ))))
    }

    /// Load from spec text (mirrors [`compose_spec_str`]).
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_str(source: &str, spec_dir: Option<&Path>) -> Result<Self, String> {
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
        Self::load_parsed(parsed, None, spec_dir)
    }

    /// [`LiveDashboard::load_str`], with the automatic sample left to decide as
    /// [`LiveDashboard::load_parsed_unsampled`] says.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::load`].
    pub fn load_str_unsampled(
        source: &str,
        spec_dir: Option<&Path>,
    ) -> Result<UnsampledDashboard, String> {
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
        Self::load_parsed_unsampled(parsed, None, spec_dir)
    }

    /// What this dashboard's load had to say.
    #[must_use]
    pub fn diagnostics(&self) -> &LoadDiagnostics {
        &self.diagnostics
    }

    /// The spec this dashboard is composing — the parse the engine was built
    /// from, after any rewriting a caller did before handing it over.
    ///
    /// Public for the reason [`crate::app::ChartDoc::live_coordinator`] is:
    /// *what is this document actually reading* has exactly one honest answer,
    /// and it is this. A gate that asked the caller instead would be asking the
    /// code under test to confirm its own intention —
    /// `crate::remote::repointed` rewrites a fetched source's `file:` to the
    /// local path it was written to, and
    /// `crates/brightfield-shell/tests/remote_start.rs` reads that back through
    /// [`spec_data_files`] to say the engine bound a file and not a URL.
    #[must_use]
    pub fn spec(&self) -> &Spec {
        &self.spec
    }

    /// The box the next composite will be laid out into.
    #[must_use]
    pub fn viewport(&self) -> Rect {
        self.viewport
    }

    /// The directory a relative `file:` source in this dashboard's spec
    /// resolves against. `None` is the process's working directory.
    #[must_use]
    pub fn base_dir(&self) -> Option<&Path> {
        self.base_dir.as_deref()
    }

    /// The mode the next composite will be inked in.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Tell this dashboard which mode it is being drawn in, and say whether
    /// that is news — the [`LiveDashboard::set_viewport`] shape, for the same
    /// reason: a surface reports the mode once a frame and must not re-query
    /// once a frame.
    ///
    /// The re-query is unavoidable when it IS news. A composed scene is a
    /// finished list of drawing commands with their brushes already resolved;
    /// there is no in-place re-ink, so a new mode means a new composition, and
    /// a new composition means the batches it draws. No code path switches mode
    /// mid-process today — the window takes a mode at boot and
    /// `crate::app::CanvasKey`'s own note records the same — so in practice this
    /// fires at most once, on the first frame of a dark boot.
    pub fn set_mode(&mut self, mode: Mode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        true
    }

    /// Offer this dashboard a box to compose into, and say whether that is
    /// news. A caller re-presents on `true` and does nothing on `false`, which
    /// is what keeps a surface that reports its size every frame from
    /// re-querying every frame.
    pub fn set_viewport(&mut self, viewport: Rect) -> bool {
        if self.viewport == viewport {
            return false;
        }
        self.viewport = viewport;
        true
    }

    /// Hold the hero `points` short of the composed page's height, and say
    /// whether that is news — the [`LiveDashboard::set_viewport`] shape, for
    /// the same reason and on the same frame.
    ///
    /// The page a generated dashboard composes onto is as tall as its **column**
    /// needs, and an `hconcat` offers every item that flexes its whole height,
    /// so the hero would be composed at the column's height and reach below the
    /// map pane it is drawn in. The generator emits it under a `vspace` for
    /// this: a spacer does not flex, so what is written here comes off the
    /// hero's share rather than the column's. See
    /// [`crate::dashboard::HERO_BOUND`], and
    /// `the_hero_is_composed_whole_inside_the_map_pane` for the frame that
    /// reads the result back.
    ///
    /// `false`, and no write, for a spec whose root is not the shape
    /// [`crate::dashboard::Dashboard::to_spec`] emits. An authored spec has no
    /// such spacer and must not acquire one.
    pub fn set_hero_bound(&mut self, points: f64) -> bool {
        let Some(space) = hero_bound_spacer(&mut self.spec) else {
            return false;
        };
        let next = SpecValue::Float(points);
        if space.value == next {
            return false;
        }
        space.value = next;
        true
    }

    /// Declare the hero `hero` points wide and each stacked tile `tile` points
    /// wide, and say whether that is news — the [`LiveDashboard::set_viewport`]
    /// shape, for the same reason and on the same frame:
    /// `the_transposed_canvas_drops_the_columns_pane_and_gives_the_map_its_width`
    /// reads the split back off the panes it produces.
    ///
    /// A constrained `hconcat` shares its residual out in proportion to its
    /// items' declared widths, so these two numbers are the split of the page
    /// between the hero and the column beside it. The emitted spec's own pair
    /// puts the hero at [`crate::dashboard::HERO_SHARE`] of the page; the
    /// transposed layout writes a different pair, because there the hero fills
    /// a pane the column has left and the column is as wide as a row's
    /// summaries leave it.
    ///
    /// **Numeric, not structural**: the value already there is read through
    /// the same two arms the layout reads it through, so a spec that declares
    /// `width: 620` as an integer is not rewritten as a float it agrees with,
    /// and a frame that asks for the width already declared reports no news. A
    /// re-present per frame is what a structural comparison would cost.
    ///
    /// `false`, and no write, for a spec whose root is not the shape
    /// [`crate::dashboard::Dashboard::to_spec`] emits — as
    /// [`Self::set_hero_bound`].
    pub fn set_page_widths(&mut self, hero: f64, tile: f64) -> bool {
        let Some(Component::HConcat(row)) = self.spec.root.as_mut() else {
            return false;
        };
        let mut news = false;
        if let Some(Component::VConcat(column)) = row.items.first_mut() {
            if let Some(Component::Plot(plot)) = column.items.first_mut() {
                news |= set_declared_width(plot, hero);
            }
        }
        if let Some(Component::VConcat(column)) = row.items.last_mut() {
            for item in &mut column.items {
                if let Component::Plot(plot) = item {
                    news |= set_declared_width(plot, tile);
                }
            }
        }
        news
    }

    /// Whether this dashboard's live spec is currently stacked in the uniform
    /// single-column `vconcat` layout created by [`Self::set_column_stack`].
    #[must_use]
    pub(crate) const fn is_column_stacked(&self) -> bool {
        self.column_stacked
    }

    /// Restore [`Self::is_column_stacked`] across an in-place reload of the
    /// live spec.
    pub(crate) fn set_column_stacked_flag(&mut self, stacked: bool) {
        self.column_stacked = stacked;
    }

    /// Hold each column tile at `height` in logical points during layout when
    /// `Some`, or restore proportional stretching when `None`.
    pub(crate) fn set_column_tile_height(&mut self, height: Option<f64>) -> bool {
        let normalized = height.filter(|h| h.is_finite() && *h > 0.0);
        if self.column_tile_height == normalized {
            return false;
        }
        self.column_tile_height = normalized;
        true
    }

    /// Clear cached per-mark query results when underlying session tables,
    /// sample rates, or specs change.
    pub(crate) fn invalidate_mark_cache(&mut self) {
        self.mark_cache.clear();
        self.mark_cache_sample = self.coordinator.session().sample();
    }

    /// Current partial/re-homed per-plot placement instructions, when active.
    #[must_use]
    pub(crate) fn plot_placements(&self) -> Option<&[PlotPlacement]> {
        self.plot_placements.as_deref()
    }

    /// Set partial/re-homed per-plot placement instructions, returning whether
    /// any active placement changed enough to require re-composing.
    pub(crate) fn set_plot_placements(&mut self, next: Option<Vec<PlotPlacement>>) -> bool {
        let same = match (&self.plot_placements, &next) {
            (None, None) => true,
            (Some(a), Some(b)) if a.len() == b.len() => {
                a.iter().zip(b).all(|(x, y)| match (x, y) {
                    (PlotPlacement::Hero, PlotPlacement::Hero)
                    | (PlotPlacement::Skip, PlotPlacement::Skip) => true,
                    (
                        PlotPlacement::Tile {
                            width: w1,
                            height: h1,
                            appearance: a1,
                        },
                        PlotPlacement::Tile {
                            width: w2,
                            height: h2,
                            appearance: a2,
                        },
                    ) => a1 == a2 && (*w1 - *w2).abs() < 0.25 && (*h1 - *h2).abs() < 0.25,
                    _ => false,
                })
            }
            _ => false,
        };
        if same {
            return false;
        }
        if next.is_none() {
            self.invalidate_mark_cache();
        }
        self.plot_placements = next;
        true
    }

    /// Whether [`Self::set_column_stack`] with `stack` would reshape the page:
    /// a stacking other than the page's, over a root of the generated shape.
    pub(crate) fn restacks_to(&self, stack: bool) -> bool {
        self.column_stacked != stack
            && self
                .spec
                .root
                .as_ref()
                .and_then(|root| reshape_column_stack_root(root, stack))
                .is_some()
    }

    /// Reshape a multi-plot generated dashboard between its hero-plus-column
    /// `hconcat` layout and a uniform single `vconcat` of the plots (including
    /// plot 0) so columns mode over tables without a separate hero pane shows
    /// tile 0 alongside the remaining tiles.
    ///
    /// Returns `Some(remap)` mapping old plot paths to new plot paths when the
    /// root tree changed, or `None` when the tree already matched `stack` or
    /// did not have the generated shape.
    pub(crate) fn set_column_stack(&mut self, stack: bool) -> Option<HashMap<String, String>> {
        if self.column_stacked == stack {
            return None;
        }
        let new_root = reshape_column_stack_root(self.spec.root.as_ref()?, stack)?;
        let mut new_spec = self.spec.clone();
        new_spec.root = Some(new_root);
        let old_paths: Vec<String> = collect_plot_nodes(&self.spec)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        let new_paths: Vec<String> = collect_plot_nodes(&new_spec)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        if old_paths.len() != new_paths.len() {
            return None;
        }
        let analysis = analyse_spec(&new_spec).ok()?;
        let remap: HashMap<String, String> = old_paths
            .iter()
            .cloned()
            .zip(new_paths.iter().cloned())
            .collect();

        self.view_extents = std::mem::take(&mut self.view_extents)
            .into_iter()
            .map(|(k, v)| (remap.get(&k).cloned().unwrap_or(k), v))
            .collect();
        self.pins = std::mem::take(&mut self.pins)
            .into_iter()
            .map(|(k, v)| (remap.get(&k).cloned().unwrap_or(k), v))
            .collect();
        if let Some(legends) = &mut self.right_legends {
            for band in legends {
                if let Some(next) = remap.get(&band.path) {
                    band.path = next.clone();
                }
            }
        }
        self.grid_scale_saved = std::mem::take(&mut self.grid_scale_saved)
            .into_iter()
            .map(|((path, key), prev)| ((remap.get(&path).cloned().unwrap_or(path), key), prev))
            .collect();
        self.regions.stop_all();
        for path in &old_paths {
            self.regions.forget(path);
        }

        self.reload_preserving_state(new_spec, analysis, Some(&remap));
        self.column_stacked = stack;
        Some(remap)
    }

    /// A clone of the live spec with transient columns-view scale overrides
    /// restored so persistent chart edits remain independent of ephemeral grid state.
    pub(crate) fn spec_without_grid_scales(&self) -> Spec {
        let mut spec = self.spec.clone();
        for ((path, key), prev) in &self.grid_scale_saved {
            if let Some(plot) = plot_at_path_mut(&mut spec, path) {
                restore_plot_attr(plot, key, prev.clone());
            }
        }
        spec
    }

    /// Apply or restore ephemeral scale and label overrides for column tiles in
    /// memory without recording document edits or writing any file.
    pub(crate) fn apply_grid_scales(
        &mut self,
        targets: &BTreeMap<(String, String), GridAttrTarget>,
    ) -> bool {
        if targets.is_empty() && self.grid_scale_saved.is_empty() {
            return false;
        }
        let stale_changes_spec = self.grid_scale_saved.iter().any(|(key, prev)| {
            !targets.contains_key(key)
                && plot_at_path(&self.spec, &key.0)
                    .is_some_and(|plot| plot.attributes.get(&key.1) != prev.as_ref())
        });
        let target_changes_spec = !stale_changes_spec
            && targets.iter().any(|((path, key), target)| {
                let Some(plot) = plot_at_path(&self.spec, path) else {
                    return false;
                };
                let current = plot.attributes.get(key);
                let baseline = if self.grid_scale_saved.is_empty() {
                    current
                } else {
                    self.grid_scale_saved
                        .get(&(path.clone(), key.clone()))
                        .map_or(current, Option::as_ref)
                };
                current != desired_grid_attr(target, baseline).as_ref()
            });
        if !stale_changes_spec && !target_changes_spec {
            if !self.grid_scale_saved.is_empty() {
                self.grid_scale_saved.retain(|key, prev| {
                    let Some(target) = targets.get(key) else {
                        return false;
                    };
                    let Some(plot) = plot_at_path(&self.spec, &key.0) else {
                        return true;
                    };
                    let desired = desired_grid_attr(target, prev.as_ref());
                    desired.as_ref() != prev.as_ref()
                        && plot.attributes.get(&key.1) == desired.as_ref()
                });
            }
            return false;
        }
        let mut new_spec = self.spec.clone();
        let mut next_saved = self.grid_scale_saved.clone();
        let mut changed = false;

        let stale: Vec<(String, String)> = next_saved
            .keys()
            .filter(|k| !targets.contains_key(*k))
            .cloned()
            .collect();
        for key in stale {
            if let Some(prev) = next_saved.remove(&key) {
                if let Some(plot) = plot_at_path_mut(&mut new_spec, &key.0) {
                    changed |= restore_plot_attr(plot, &key.1, prev);
                }
            }
        }

        for ((path, key), target) in targets {
            let Some(plot) = plot_at_path_mut(&mut new_spec, path) else {
                continue;
            };
            let current = plot.attributes.get(key).cloned();
            let baseline = next_saved
                .entry((path.clone(), key.clone()))
                .or_insert_with(|| current.clone())
                .clone();
            let desired = desired_grid_attr(target, baseline.as_ref());
            if current != desired {
                changed |= restore_plot_attr(plot, key, desired.clone());
            }
            if desired == baseline {
                next_saved.remove(&(path.clone(), key.clone()));
            }
        }

        if !changed {
            self.grid_scale_saved = next_saved;
            return false;
        }
        let Ok(analysis) = analyse_spec(&new_spec) else {
            return false;
        };
        self.grid_scale_saved = next_saved;
        self.reload_preserving_state(new_spec, analysis, None);
        true
    }

    fn reload_preserving_state(
        &mut self,
        new_spec: Spec,
        analysis: SpecAnalysis,
        remap: Option<&HashMap<String, String>>,
    ) {
        let saved_nav: Vec<(String, NavigationExtent)> = self
            .coordinator
            .session()
            .navigation_extents()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut saved_selections: Vec<(String, ComponentPath, Predicate)> = Vec::new();
        for (name, contribs) in self.coordinator.session().current_selections() {
            for (contrib, pred) in contribs {
                saved_selections.push((name.clone(), contrib.clone(), pred.clone()));
            }
        }
        for (old_k, _) in &saved_nav {
            self.coordinator
                .session_mut()
                .set_navigation_extent(old_k, NavigationExtent::default());
        }
        // Swap selection state without executing subscriber marks: the reload
        // immediately retires derived state and the caller re-presents, so
        // `present()` executes only the active marks on screen
        // (`a_wide_table_scale_and_layout_switch_with_brush_queries_only_visible_tiles`).
        for (name, contrib, _) in &saved_selections {
            self.coordinator
                .session_mut()
                .clear_selection_state(name, contrib.clone());
        }
        self.coordinator
            .session_mut()
            .reload_spec(new_spec.clone(), analysis);
        for (old_k, extent) in saved_nav {
            let next_k = remap
                .and_then(|map| map.get(&old_k).cloned())
                .unwrap_or(old_k);
            self.coordinator
                .session_mut()
                .set_navigation_extent(&next_k, extent);
        }
        for (name, contrib, pred) in saved_selections {
            let next_contrib = remap
                .and_then(|map| map.get(&contrib.0))
                .map_or(contrib, |next| ComponentPath(next.clone()));
            self.coordinator
                .session_mut()
                .set_selection_state(&name, next_contrib, pred);
        }

        self.spec = new_spec;
        self.hide_raw_columns();
        self.invalidate_mark_cache();
    }

    fn execute_for_present(&mut self) -> ExecutedMarks {
        let mark_count = collect_marks(&self.spec).len();
        let Some(placements) = self.plot_placements.as_deref() else {
            let results = self.coordinator.session_mut().execute_all();
            let facts = unsampled_facts(self.coordinator.session_mut(), results.len());
            return (results, facts);
        };

        let active_marks = active_marks_for_placements(&self.spec, placements);
        let current_sample = self.coordinator.session().sample();
        if self.mark_cache_sample != current_sample || self.mark_cache.len() != mark_count {
            self.mark_cache.clear();
            self.mark_cache.resize(mark_count, None);
            self.mark_cache_sample = current_sample;
        }

        let mut results = Vec::with_capacity(mark_count);
        let mut facts = Vec::with_capacity(mark_count);
        for mi in 0..mark_count {
            if !active_marks.contains(&mi) {
                results.push(Ok(Vec::new()));
                facts.push(None);
                continue;
            }
            let sql = self.coordinator.session().emitted_sql_for_mark(mi).ok();
            let cached = sql.as_deref().and_then(|s| {
                self.mark_cache[mi]
                    .as_ref()
                    .filter(|(cached_sql, _)| cached_sql == s)
                    .map(|(_, batches)| batches.clone())
            });
            let result = match cached {
                Some(hit) => Ok(hit),
                None => {
                    let fresh = self.coordinator.session_mut().execute_mark(mi);
                    match (&fresh, sql) {
                        (Ok(batches), Some(s)) => {
                            self.mark_cache[mi] = Some((s, batches.clone()));
                        }
                        (Err(_), _) => self.mark_cache[mi] = None,
                        _ => {}
                    }
                    fresh
                }
            };
            results.push(result);
            let fact = match self.coordinator.session_mut().unsampled_mark_facts(mi) {
                None => None,
                Some(Ok(f)) => Some(f),
                Some(Err(e)) => {
                    eprintln!("warning: unsampled facts for mark {mi}: {e}");
                    None
                }
            };
            facts.push(fact);
        }
        (results, facts)
    }

    /// Composite the CURRENT materialisation into a dashboard scene — the first
    /// paint and every post-interaction re-paint go through here.
    ///
    /// Every composite carries the load's diagnostics, including the ones
    /// after an interaction: the spec did not become renderable because
    /// someone dragged a brush, so a re-present that dropped the warnings
    /// would let a single gesture silence them.
    ///
    /// The committed selections are inked here for the same reason, and it is
    /// the same obligation: the picture is rebuilt from scratch on every
    /// gesture, so a path that composed without them would erase the band on
    /// the next brush and leave a filtered dashboard looking unfiltered.
    ///
    /// # Errors
    ///
    /// As [`compose_spec`] (returns `Err` when nothing renders).
    pub fn present(&mut self) -> Result<Composed, String> {
        self.composes += 1;
        let (results, facts) = self.execute_for_present();
        // Same reasoning, same seam: a mark that could not be narrowed to the
        // frame has to keep saying so on every repaint, not only the first.
        let beyond = marks_beyond_frame(self.coordinator.session(), &self.spec, results.len());
        // Read on each re-present, the same as the first: this IS the seam
        // that makes the band move under a brush — an interaction lands on
        // the session before `present` is called (see `LiveDashboard::apply`),
        // so the count read here is already under the settled predicate. The
        // test `a_brush_moves_selected_to_the_compiled_predicates_count_and_leaves_total`
        // drives a brush through exactly this second call and reads a moved
        // count back.
        let rows = compute_row_count(self.coordinator.session(), &self.spec);
        let layout_spec = if self.plot_placements.is_none() {
            self.column_tile_height.and_then(|tile_h| {
                (self.viewport.height > 0.0).then(|| {
                    spec_with_column_tile_height(
                        &self.spec,
                        self.column_stacked,
                        tile_h,
                        self.viewport.height,
                    )
                })
            })
        } else {
            None
        };
        let mut composed = compose_from_results_with_layout(
            &self.spec,
            layout_spec.as_ref(),
            results,
            &facts,
            &self.view_extents,
            &beyond,
            &mut self.pins,
            &mut self.right_legends,
            self.viewport,
            self.mode,
            Some(self.coordinator.session()),
            self.plot_placements.as_deref(),
        )?
        .with_diagnostics(self.diagnostics.clone())
        .with_row_count(rows);
        self.count_unmatched(&mut composed.plots);
        let dead = dead_shape_toggles(&composed.plots, &self.source_columns);
        if !dead.is_empty() {
            composed = composed.with_diagnostics(LoadDiagnostics::from_composition(&dead));
        }
        // The rows each plot is drawn over now, so an answer found over other
        // rows (before a parameter moved) is not drawn over these.
        self.regions
            .note_shown(self.coordinator.session(), &self.spec, &composed.plots);
        composed.bare = Some(composed.scene.clone());
        self.ink_overlays(&mut composed);
        Ok(composed)
    }

    /// Draw the overlays again over `composed`, a page this dashboard composed:
    /// its scene becomes its bare scene with the dense regions and committed
    /// selections inked over it as they stand now. The page is not composed
    /// again and no mark is queried (`the_frame_the_regions_land_on_composes_no_page`),
    /// so this is what a region answer that lands costs the window's thread,
    /// in place of a whole [`Self::present`].
    ///
    /// The rows each plot was drawn over are left as [`Self::present`] noted
    /// them, since the page is still that page: an answer found over other
    /// rows is still not drawn over it.
    ///
    /// False, with `composed` unchanged, when it carries no bare scene (it was
    /// not composed by a live dashboard), and the caller presents instead.
    pub fn reink(&self, composed: &mut Composed) -> bool {
        let Some(bare) = composed.bare.as_ref() else {
            return false;
        };
        composed.scene = bare.clone();
        self.ink_overlays(composed);
        true
    }

    /// The overlays [`Self::present`] and [`Self::reink`] draw over the bare
    /// page, in the one order both keep: the regions, then the committed
    /// selections over them.
    fn ink_overlays(&self, composed: &mut Composed) {
        ink_regions(composed, &self.regions, self.coordinator.session());
        ink_committed_selections(composed, self.coordinator.session());
    }

    /// Read `name` once into a session-scoped table and point the view at it,
    /// spending at most `budget_bytes` of memory on the copy —
    /// [`brightfield_engine::Session::materialise_source`] on this dashboard's
    /// session, which is where the budget is imposed and what the two units
    /// mean.
    ///
    /// # Errors
    ///
    /// DuckDB's own words when it refuses the copy, including the refusal that
    /// is the budget doing its job: a table that does not fit `budget_bytes`.
    /// The source is left as it was, serving the file.
    pub fn materialise_source(&mut self, name: &str, budget_bytes: u64) -> Result<(), String> {
        // The copy narrows the database's memory settings while it runs.
        // This signals any region run to stop and does not wait for it; every
        // caller today materialises during an open, before a document is
        // attached and so before any region run has started.
        self.regions.stop_all();
        let res = self
            .coordinator
            .session_mut()
            .materialise_source(name, budget_bytes)
            .map_err(|e| e.to_string());
        if res.is_ok() {
            self.invalidate_mark_cache();
        }
        res
    }

    /// Compose `source` from here on, over this dashboard's session and the
    /// views it already holds: the spec is parsed, analysed and swapped into
    /// the session ([`brightfield_engine::Session::reload_spec`]) with no new
    /// DuckDB connection, so a copy already made stays made.
    ///
    /// The diagnostics become the new spec's, and an automatic sample is
    /// decided again, since it depends on the marks.
    ///
    /// # Errors
    ///
    /// The parse or analysis error, in which case nothing changed.
    pub fn reload_str(&mut self, source: &str) -> Result<(), String> {
        let parsed = parse_spec(source, Format::Yaml).map_err(|e| format!("parse error: {e}"))?;
        let spec = parsed.spec;
        let analysis = analyse_spec(&spec).map_err(|e| format!("analysis error: {e}"))?;
        self.diagnostics =
            LoadDiagnostics::collect(None, &spec, &parsed.warnings, &analysis.warnings);
        self.coordinator
            .session_mut()
            .reload_spec(spec.clone(), analysis);
        self.spec = spec;
        self.column_stacked = false;
        self.column_tile_height = None;
        self.grid_scale_saved.clear();
        self.plot_placements = None;
        self.unmatched.clear();
        self.hide_raw_columns();
        if self.sample_is_automatic {
            let rate = automatic_sample(self.coordinator.session());
            self.coordinator.session_mut().set_sample(rate);
        }
        self.invalidate_mark_cache();
        Ok(())
    }

    /// [`LiveDashboard::present`], with DuckDB asked to explain each statement
    /// the composition issues and the leaves of those plans counted.
    ///
    /// The composition is the same composition, performed by the same code —
    /// this brackets that call rather than reimplementing it, so a statement
    /// added to the composition path is counted without anybody remembering to
    /// count it. That is the same shape, and the same reason, as
    /// [`Session::profile_sources_counting_scans`](brightfield_engine::Session::profile_sources_counting_scans).
    ///
    /// **What is counted is leaves of the physical plan, not statements.** A
    /// query per tile and a `UNION ALL` branch per tile both read the table
    /// once per tile, and only a leaf count tells them apart from the one
    /// statement that reads it once.
    ///
    /// The explaining roughly doubles the statements issued, which is why this
    /// is a separate entry point: a benchmark and a test pay for it and a file
    /// open does not.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::present`].
    pub fn present_counting_scans(&mut self) -> Result<(Composed, ScanTally), String> {
        self.coordinator.session().begin_scan_tally();
        let composed = self.present();
        let tally = self.coordinator.session().take_scan_tally();
        composed.map(|c| (c, tally))
    }

    /// Apply one interaction — push its predicate/param into DuckDB, re-query,
    /// and re-composite. This is the seam: an interaction resolves to a query.
    ///
    /// A [`Interaction::SetParam`] also lands in this handle's spec copy, so
    /// the [`ParamControl`]s the next composition surfaces carry the value the
    /// slider was just dragged to — otherwise every re-present would snap the
    /// control back to the spec's boot value while the query ran at the new
    /// one, a lie in whichever direction the reader trusted.
    ///
    /// # Errors
    ///
    /// As [`LiveDashboard::present`].
    pub fn apply(&mut self, interaction: Interaction) -> Result<Composed, String> {
        if let Interaction::SetParam { name, value } = &interaction {
            if let Some(node @ ParamNode::Value(_)) = self.spec.params.get_mut(name) {
                *node = ParamNode::Value(value.clone());
            }
        }
        // A settled navigation writes BOTH stores from the one value it
        // carries. Leaving the render side to the caller is how a settled zoom
        // ends up querying one range and drawing another.
        //
        // The QUERY store is written speculatively and rolled back below if the
        // extent turns out to draw nothing: see the note on that arm.
        let navigated = matches!(interaction, Interaction::Navigate { .. });
        let rollback = match &interaction {
            Interaction::Navigate { plot, extent } => {
                let key = plot.0.clone();
                let previous = self
                    .coordinator
                    .session()
                    .navigation_extent(&key)
                    .cloned()
                    .unwrap_or_default();
                // The automatic rate is a function of the row count inside
                // THIS extent, so it is speculative in exactly the same way
                // the query store's write below is, and for the same reason:
                // an extent that turns out to draw nothing must not leave a
                // rate chosen for it in force.
                let previous_sample = self.coordinator.session().sample();
                self.set_view_extent(&key, view_extent_of(extent));
                Some((key, previous, previous_sample))
            }
            _ => None,
        };
        if let Some(placements) = &self.plot_placements {
            let active = active_marks_for_placements(&self.spec, placements);
            self.coordinator.apply_state_for(interaction, &active);
        } else {
            self.coordinator.apply(interaction);
        }
        // The ceiling policy is asked again HERE, after the extent has landed
        // on the session but before the re-query it governs: a settled
        // navigation is the gesture that changes what is inside the frame,
        // and that count is what `sample_policy::sample_exponent` — the
        // smallest modulus that brings the plot back under the ceiling — is a
        // function of. `Select`, `ClearSelect` and `SetParam` change which
        // rows pass, not how many are in the frame to begin with, so those
        // are deliberately left off this path.
        //
        // Skipped once `sample_is_automatic` is false: an explicit rate
        // (`--force-sample`, or a caller's own `set_sample`) outranks the
        // policy in both directions, so a zoom must not quietly refine OR
        // coarsen a rate someone named.
        //
        // Writing through the session directly (not `Self::set_sample`) is
        // deliberate: that setter is the caller's declaration that they are
        // choosing the rate, and going through it here would flip
        // `sample_is_automatic` to false on the very re-derivation meant to
        // keep it true — the next zoom would then find the flag off and stop
        // re-asking, which is the one-way ratchet AC3 exists to rule out.
        if navigated && self.sample_is_automatic {
            let rate = automatic_sample(self.coordinator.session());
            self.coordinator.session_mut().set_sample(rate);
        }
        let composed = self.present();

        // A gesture onto empty space composes nothing ("no marks rendered
        // successfully"), and the caller keeps the picture it already had. The
        // query store must go back with it: left holding the new extent it
        // would claim the drawn rows are scoped to a range that returned none
        // of them, and every later re-query — a brush, a slider, a full
        // `execute_all` — would re-emit at a range the reader never saw a
        // picture of. The sample rate follows it for the same reason: it was
        // derived from the same rejected extent.
        //
        // The RENDER store is deliberately NOT rolled back. The axes did move,
        // on this step and on every step of the gesture before it; the frame on
        // screen is the moved one, `navigated()` is true because it is, and the
        // reset affordance is offered because pressing it does something. So
        // after a failed settle the two stores disagree ON PURPOSE, and each is
        // true of the half it governs: the render store says where the axes
        // are, the query store says what the rows are. They re-converge on the
        // next settle that draws, or on a reset.
        if let (Err(_), Some((key, previous, previous_sample))) = (&composed, rollback) {
            self.coordinator
                .session_mut()
                .set_navigation_extent(&key, previous);
            self.coordinator.session_mut().set_sample(previous_sample);
            self.invalidate_mark_cache();
        }
        composed
    }

    /// Draw `plot`'s axes at `extent` from the next composite on, WITHOUT
    /// re-querying — what a pan or zoom in progress writes on every step.
    ///
    /// A full extent removes the override, so a reset leaves the map exactly as
    /// a never-navigated dashboard's.
    pub fn set_view_extent(&mut self, plot: &str, extent: ViewExtent) {
        if extent.x.is_none() && extent.y.is_none() {
            self.view_extents.remove(plot);
        } else {
            self.view_extents.insert(plot.to_string(), extent);
        }
    }

    /// What each plot's axes are currently drawn at.
    #[must_use]
    pub fn view_extents(&self) -> &ViewExtents {
        &self.view_extents
    }

    /// What each `Domain: Fixed` plot is pinned to, as captured so far.
    #[must_use]
    pub fn pins(&self) -> &PlotPins {
        &self.pins
    }

    /// What each plot's QUERIES are currently filtered to — the session's own
    /// store, the durable half. Read by the gate that holds the two in step.
    #[must_use]
    pub fn query_extents(&self) -> &std::collections::HashMap<String, NavigationExtent> {
        self.coordinator.session().navigation_extents()
    }

    /// The marks of `plot` that did NOT rescope under the extent it is held
    /// at — see [`brightfield_engine::Session::declined_navigation`].
    ///
    /// Empty for a plot at full extent. Read live rather than remembered: it is
    /// a property of the extent currently in force, and a cached copy would go
    /// on claiming a mark is unscoped after a reset widened the frame back out.
    #[must_use]
    pub fn declined_navigation(&self, plot: &str) -> Vec<DeclinedMark> {
        self.coordinator.session().declined_navigation(plot)
    }

    /// Set the pushed-down sample rate every later query carries — including
    /// every re-query a brush, a click or a slider triggers, which is the
    /// point of holding it on the session rather than on the call.
    ///
    /// A settled navigation is the one exception: it re-asks the policy for
    /// the row count inside its (possibly narrower, possibly wider) extent
    /// rather than carrying this rate forward unchanged — see [`Self::apply`].
    /// Calling this method is what turns that re-asking OFF: from here on the
    /// rate is the caller's, in both directions, until this is called again.
    pub fn set_sample(&mut self, sample: Option<SampleRate>) {
        self.sample_is_automatic = false;
        self.coordinator.session_mut().set_sample(sample);
        self.invalidate_mark_cache();
    }

    /// The live coordinator, for surfaces that read the session directly (a grid
    /// at a step, distinct-value option lists) or hold the interrupt handle.
    pub fn coordinator(&mut self) -> &mut Coordinator {
        &mut self.coordinator
    }

    /// This dashboard's region runs and their answers.
    #[must_use]
    pub fn regions(&self) -> &RegionsWorker {
        &self.regions
    }

    /// The region drawn on `plot` that the plot's own selection holds, which
    /// the page outlines heavier: `None` when it holds no region's cells, or
    /// holds cells selected over an extent other than the one drawn.
    #[must_use]
    pub fn held_region(&self, plot: &PlotHandle) -> Option<usize> {
        crate::regions::held_region(&self.regions, self.coordinator.session(), plot)
    }

    /// Whether `plot` offers the switch that turns its regions off and on:
    /// [`crate::regions::offers_regions_switch`] over this dashboard's session.
    #[must_use]
    pub fn offers_regions_switch(&self, plot: &PlotHandle) -> bool {
        crate::regions::offers_regions_switch(self.coordinator.session(), &self.spec, plot)
    }

    /// The selection a click at `local` (pixels inside `plot`'s own rect)
    /// makes on a drawn region: [`crate::regions::region_clause_at`].
    #[must_use]
    pub fn region_clause_at(&self, plot: &PlotHandle, local: (f64, f64)) -> Option<Predicate> {
        crate::regions::region_clause_at(&self.regions, plot, local)
    }

    /// [`Self::regions`], to set its wake or take its answers.
    pub fn regions_mut(&mut self) -> &mut RegionsWorker {
        &mut self.regions
    }

    /// Start a region run for each of `plots` that qualifies and is not
    /// already answered at the extent it is drawn at.
    pub fn request_regions(&mut self, plots: &[PlotHandle]) {
        self.regions.request_for(
            self.coordinator.session(),
            &self.spec,
            plots,
            &self.region_columns,
        );
    }

    /// The table's columns as the open profiled them, for the region names.
    pub fn set_region_columns(&mut self, columns: Vec<KnownColumn>) {
        self.region_columns = columns;
    }

    /// Record whether the dashboard names saved charts. Such a dashboard takes
    /// no edits: its file holds an entry for a chart, not the plot's own text.
    pub fn set_names_charts(&mut self, named: bool) {
        self.names_charts = named;
    }

    /// Whether the dashboard names saved charts.
    #[must_use]
    pub fn names_charts(&self) -> bool {
        self.names_charts
    }

    /// What [`Self::set_region_columns`] was last given.
    #[must_use]
    pub fn region_columns(&self) -> &[KnownColumn] {
        &self.region_columns
    }

    /// The region job for `plot` at the extent it is drawn at, for a caller
    /// that runs it itself.
    #[must_use]
    pub fn region_job(&self, plot: &PlotHandle) -> Option<RegionJob> {
        RegionJob::for_plot(
            self.coordinator.session(),
            &self.spec,
            plot,
            &self.region_columns,
        )
    }

    /// **The nearest drawn row to a point on one of this dashboard's marks.**
    ///
    /// Straight to the session, deliberately not through
    /// [`Coordinator::apply`]: a hover is a question, not an interaction. It
    /// pushes no predicate, it produces no [`Interaction`], and it leaves
    /// [`Coordinator::generation`] where it found it, so no downstream reader
    /// re-composites and none treats the answer as a new state of the picture —
    /// `a_hover_is_not_an_interaction` holds the three of them.
    ///
    /// # Errors
    ///
    /// As [`brightfield_engine::Session::nearest_row`].
    // The Err variant is the engine's own error type, at the engine's own size,
    // on the same terms as `data_grid::fetch_page`: boxing it at this one seam
    // would leave the hover as its single boxed consumer, and its one caller
    // unwraps it into an `Option` on the next line.
    #[allow(clippy::result_large_err)]
    pub fn nearest_row(
        &mut self,
        mark: usize,
        probe: &NearestProbe,
    ) -> Result<NearestRead, brightfield_engine::error::EngineError> {
        self.coordinator.session_mut().nearest_row(mark, probe)
    }

    /// As [`brightfield_engine::Session::bin_at`].
    ///
    /// Straight to the session, not through [`Coordinator::apply`], for the
    /// same reason [`Self::nearest_row`] is: a hover is a question, not an
    /// interaction.
    ///
    /// # Errors
    ///
    /// As [`brightfield_engine::Session::bin_at`].
    #[allow(clippy::result_large_err)]
    pub fn bin_at(
        &mut self,
        mark: usize,
        probe: &BinProbe,
    ) -> Result<Option<BinRead>, brightfield_engine::error::EngineError> {
        self.coordinator.session_mut().bin_at(mark, probe)
    }

    /// Put on each keyed map in `plots` the rows of its table that matched no
    /// shape ([`ShapeLayer::unmatched`]), read once per table and kept. A
    /// count that cannot be read is said on stderr and leaves the map with
    /// none, so it draws no note.
    fn count_unmatched(&mut self, plots: &mut [PlotHandle]) {
        for shapes in plots.iter_mut().filter_map(|p| p.shapes.as_mut()) {
            let (Some(table), Some(key)) = (&shapes.table, &shapes.key) else {
                continue;
            };
            let Some(column) = self.source_columns.get(table) else {
                continue;
            };
            let session = self.coordinator.session();
            let counted = self.unmatched.entry(table.clone()).or_insert_with(|| {
                session
                    .unmatched(table, &key.key, column)
                    .map_err(|e| eprintln!("warning: {e}"))
                    .ok()
            });
            shapes.unmatched.clone_from(counted);
        }
    }

    /// **The clause a click on row `row` of `shapes` selects**: every row of
    /// the layer's table matched to that shape, named by the analyst's own
    /// column, so the other plots, which read that column, narrow to them.
    ///
    /// A country written two ways ("UK" and "United Kingdom") is one shape,
    /// and the clause holds both spellings, read from the table as they are
    /// written (`a_click_selects_every_spelling_of_the_country`). `None` when
    /// the layer is not keyed, the model names no column it was matched from,
    /// the shape has no key, or no row matched it.
    pub fn shape_clause(
        &mut self,
        shapes: &ShapeLayer,
        row: usize,
    ) -> Option<brightfield_engine::SqlPredicate> {
        use brightfield_sql::ir::ScalarValue;
        let table = shapes.table.as_ref()?;
        let key = shapes.key.as_ref()?;
        let column = self.source_columns.get(table)?;
        let value = shapes.keys.get(row)?.as_ref()?;
        let quote = crate::sql_ident::quote;
        let sql = format!(
            "SELECT DISTINCT CAST({col} AS VARCHAR) FROM {table} WHERE {key} = '{value}' AND {col} IS NOT NULL ORDER BY 1",
            col = quote(column),
            table = quote(table),
            key = quote(&key.key),
            value = value.replace('\'', "''"),
        );
        let batches = match self.coordinator.session_mut().execute_uncached(&sql) {
            Ok(batches) => batches,
            Err(e) => {
                eprintln!("warning: the rows of the shape clicked could not be read: {e}");
                return None;
            }
        };
        let values: Vec<ScalarValue> = batches
            .iter()
            .filter_map(|batch| text_column(batch, batch.schema().field(0).name()))
            .flatten()
            .flatten()
            .map(ScalarValue::Text)
            .collect();
        (!values.is_empty()).then(|| brightfield_engine::SqlPredicate::Point {
            column: quote(column),
            values,
            meta: None,
        })
    }

    /// How many DuckDB executes this dashboard's session has performed.
    ///
    /// Surfaced here because the counter is how a test asks "did that frame
    /// issue a query", and the question is asked of the *dashboard* by the
    /// pair that hold the pointer-stillness gate —
    /// `a_sweep_across_a_plot_issues_no_query` and
    /// `a_rest_issues_exactly_one_query_however_long_it_lasts`. Reading it
    /// needs no `&mut`, which is what lets a test take it around a frame it is
    /// also drawing.
    #[must_use]
    pub fn executes(&self) -> usize {
        self.coordinator.session().duckdb_execute_count()
    }

    /// How many pages [`Self::present`] has composed. A frame that changes
    /// only an overlay ([`Self::reink`]) composes none, and a test reads this
    /// around such a frame to hold it to that: [`Self::executes`] cannot tell,
    /// since a whole compose is served from the session's cache.
    #[must_use]
    pub const fn composes(&self) -> usize {
        self.composes
    }

    /// How many distinct SQL strings the session's renderer-side cache holds.
    ///
    /// The other half of the pair above. A hover read that went through the
    /// caching path would move this, and a stream of one-shot pointer
    /// positions would evict the chart's own results out of the LRU —
    /// `a_hover_read_raises_the_execute_count_without_touching_the_cache`.
    #[must_use]
    pub fn sql_cache_len(&self) -> usize {
        self.coordinator.session().sql_cache_len()
    }

    /// **The mark index this dashboard's rows are read at** by a surface that
    /// is not a plot — [`presenting_rows_mark`] over the spec this dashboard
    /// was composed from.
    ///
    /// It lives here because the spec does: the grid pane holds a `ChartDoc`,
    /// the `ChartDoc` holds this, and the alternative — the pane reaching for
    /// the spec itself — is how a second copy of the rule gets written. There
    /// is one rule and this is the only way to it from a pane.
    #[must_use]
    pub fn rows_mark(&self) -> usize {
        presenting_rows_mark(&self.spec)
    }

    /// **Whether the rows read at [`Self::rows_mark`] are narrowed by a
    /// selection now**: that mark's `filterBy:` names a selection holding a
    /// clause ([`Self::selection_clauses`]). A selection that only highlights,
    /// or one the rows mark is not filtered by, leaves those rows as they are,
    /// so it is not a narrowing however much it holds.
    #[must_use]
    pub fn rows_narrowed(&self) -> bool {
        let marks = collect_marks(&self.spec);
        let Some(MarkData::From {
            filter_by: Some(by),
            ..
        }) = marks.get(self.rows_mark()).and_then(|m| m.data.as_ref())
        else {
            return false;
        };
        // The grid's own clause is a filter the grid already shows, not a
        // selection somebody made.
        self.clauses_apart_from(Some(crate::app::GRID_CONTRIBUTOR))
            .iter()
            .any(|(name, _)| *name == by.0)
    }

    /// **What each live selection currently HOLDS**, as `(name, clause)` pairs
    /// ordered by name — the store's own values, resolved through the very
    /// [`compile_selection`] every emitted query resolves them through, so a
    /// surface that shows one of these clauses is showing the string DuckDB
    /// was handed rather than a second rendering of it.
    ///
    /// Sorted because the store is a `HashMap`: iteration order is arbitrary
    /// and a readout that reordered itself between frames would read as
    /// flicker.
    ///
    /// **Held, not applied** — the distinction the wording of any readout over
    /// this has to keep:
    ///
    /// - Under `select: crossfilter` each consumer drops a *different* clause
    ///   (its own), so no single consumer's WHERE can stand for the value.
    ///   [`NO_SELF_EXCLUDE`] drops none, which is the value itself.
    /// - A static `data.filter`, a navigation extent pushed into a plot's
    ///   query, and a pushed-down sample rate all add to the executed WHERE
    ///   and appear in no selection store, so this is a floor on what ran, not
    ///   the whole of it.
    /// - Under `highlight, by: $sel` the clause is projected as a per-row
    ///   boolean and DIMS rather than filtering. The clause is the same string;
    ///   what it does to the rows is not.
    ///
    /// A selection with no live contributor, or one whose contributors compile
    /// to `TRUE` (nothing constrained), is absent — the empty state is an empty
    /// list, never a `WHERE TRUE` nobody drew.
    ///
    /// **`TRUE` is the only value dropped, and `FALSE` is deliberately not.**
    /// A `Predicate::Point` with no values and an empty `Predicate::Or` both
    /// render as `FALSE`, so the question is whether a gesture can make one:
    /// it cannot. Every structured point a click produces carries exactly one
    /// value — `chart_item`'s band-scale resolution builds a one-element
    /// `values` — nothing
    /// removes a value from a held clause, and `compile_selection` returns
    /// `TRUE` rather than an empty `Or`/`And` when a selection has no live
    /// contributor. If some future producer ever did hold one, `$name = FALSE`
    /// is the honest line for it: the selection genuinely admits no rows,
    /// which is a fact to show rather than a rest state to hide. `TRUE` is
    /// filtered because it is the one value that means "nothing is held".
    ///
    /// A selection created only by an `as:` binding and never declared in
    /// `params:` — `highlight.yaml`'s `$range` — resolves through
    /// [`as_bound_selection_default`], the same fallback the highlight emit
    /// path takes. Skipping those names would go silent on exactly the specs
    /// whose selection is born from the gesture rather than declared ahead of
    /// it. A declared VALUE param of the same name is not a selection and is
    /// skipped, as it is at emit.
    #[must_use]
    pub fn selection_clauses(&self) -> Vec<(String, Predicate)> {
        self.clauses_apart_from(None)
    }

    /// The selection clauses held by chart gestures alone — excluding the
    /// grid's own `where` clause ([`crate::app::GRID_CONTRIBUTOR`]).
    #[must_use]
    pub fn gesture_selection_clauses(&self) -> Vec<(String, Predicate)> {
        self.clauses_apart_from(Some(crate::app::GRID_CONTRIBUTOR))
    }

    /// [`Self::selection_clauses`] without the clause of the contributor at
    /// `skip`, when one is named.
    fn clauses_apart_from(&self, skip: Option<&str>) -> Vec<(String, Predicate)> {
        let as_bound = as_bound_selection_default();
        let mut held: Vec<(String, Predicate)> = self
            .coordinator
            .session()
            .current_selections()
            .iter()
            .filter_map(|(name, contributors)| {
                let node = match self.spec.params.get(name) {
                    Some(ParamNode::Selection(node)) => node,
                    Some(ParamNode::Value(_)) => return None,
                    None => &as_bound,
                };
                let by_source: Vec<(String, Predicate)> = contributors
                    .iter()
                    .filter(|(path, _)| skip != Some(path.0.as_str()))
                    .map(|(path, predicate)| (path.0.clone(), predicate.clone()))
                    .collect();
                let clause = compile_selection(node, NO_SELF_EXCLUDE, &by_source);
                (clause != Predicate::True).then(|| (name.clone(), clause))
            })
            .collect();
        held.sort_by(|(a, _), (b, _)| a.cmp(b));
        held
    }

    /// The clause `contributor` is currently holding in the selection `name`,
    /// if any.
    ///
    /// The live per-contributor slot, read through
    /// [`Session::contributor_predicate`](brightfield_engine::Session::contributor_predicate)
    /// rather than through a copy this crate keeps: an interactor writing the
    /// same `(selection, contributor)` identity writes this slot, so a gesture
    /// that replaces or retracts the clause is observed here instead of
    /// desynchronising a mirror. The legend toggle already decides
    /// dispatch-versus-clear from it; this is the same read for a plot's own
    /// point gesture.
    #[must_use]
    pub fn held_clause(&self, name: &str, contributor: &ComponentPath) -> Option<&Predicate> {
        self.coordinator
            .session()
            .contributor_predicate(name, &contributor.0)
    }

    /// The local files this dashboard's spec reads through `file:` data
    /// sources — see [`spec_data_files`], which this delegates to over the
    /// held spec.
    #[must_use]
    pub fn data_files(&self, spec_dir: Option<&Path>) -> Vec<PathBuf> {
        spec_data_files(&self.spec, spec_dir)
    }
}

/// Write `points` as a plot's declared `key` (`"width"` or `"height"`), and
/// say whether the value moved — the numeric comparison
/// [`LiveDashboard::set_page_widths`] needs.
///
/// The two arms are the layout's own: `brightfield_spec::layout` reads a
/// declared dimension as an integer or as a float and defaults where it is
/// neither, so a comparison that tested the `SpecValue` for equality would
/// call an unchanged 620 news on the frame after the first write.
fn set_declared_dimension(plot: &mut PlotNode, key: &str, points: f64) -> bool {
    let current = match plot.attributes.get(key) {
        #[allow(clippy::cast_precision_loss)]
        Some(SpecValue::Integer(n)) => Some(*n as f64),
        Some(SpecValue::Float(f)) => Some(*f),
        _ => None,
    };
    if current == Some(points) {
        return false;
    }
    plot.attributes
        .insert(key.to_string(), SpecValue::Float(points));
    true
}

fn set_declared_width(plot: &mut PlotNode, points: f64) -> bool {
    set_declared_dimension(plot, "width", points)
}

fn set_column_item_height(item: &mut Component, height: f64) {
    match item {
        Component::Plot(plot) => {
            set_declared_dimension(plot, "height", height);
        }
        Component::VConcat(concat) => {
            for child in &mut concat.items {
                set_column_item_height(child, height);
            }
        }
        _ => {}
    }
}

fn apply_tile_height_to_vconcat(col: &mut ConcatNode, tile_h: f64, viewport_h: f64) {
    let mut count = 0usize;
    for item in &mut col.items {
        if is_column_plot_item(item) {
            set_column_item_height(item, tile_h);
            count += 1;
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let excess = (viewport_h - count as f64 * tile_h).max(0.0);
    if excess > 0.0 {
        col.items.push(Component::VSpace(SpaceNode {
            value: SpecValue::Float(excess),
        }));
    }
}

/// Clone `spec` for tile-height placement, holding each column tile at
/// `tile_h` and padding the column container with a trailing `vspace` if
/// `viewport_h` exceeds the stack so tiles do not stretch taller than
/// `tile_h`.
fn spec_with_column_tile_height(
    spec: &Spec,
    column_stacked: bool,
    tile_h: f64,
    viewport_h: f64,
) -> Spec {
    let mut cloned = spec.clone();
    match cloned.root.as_mut() {
        Some(Component::HConcat(row)) if !column_stacked => {
            if let Some(Component::VConcat(col)) = row.items.last_mut() {
                apply_tile_height_to_vconcat(col, tile_h, viewport_h);
            }
        }
        Some(Component::VConcat(col)) if column_stacked => {
            apply_tile_height_to_vconcat(col, tile_h, viewport_h);
        }
        Some(Component::VConcat(col)) if col.items.len() == 1 => {
            if let Some(Component::HConcat(row)) = col.items.first_mut() {
                if !row.items.is_empty() && row.items.iter().all(is_column_plot_item) {
                    for item in &mut row.items {
                        set_column_item_height(item, tile_h);
                    }
                    let excess = (viewport_h - tile_h).max(0.0);
                    if excess > 0.0 {
                        col.items.push(Component::VSpace(SpaceNode {
                            value: SpecValue::Float(excess),
                        }));
                    }
                }
            }
        }
        _ => {}
    }
    cloned
}

fn desired_grid_attr(target: &GridAttrTarget, baseline: Option<&SpecValue>) -> Option<SpecValue> {
    match target {
        GridAttrTarget::Scale(scale) => match scale {
            ScaleType::Log => Some(SpecValue::String("log".to_string())),
            ScaleType::Symlog => Some(SpecValue::String("symlog".to_string())),
            ScaleType::Linear => match baseline {
                None => None,
                Some(SpecValue::String(s)) if s == "linear" => baseline.cloned(),
                Some(_) => Some(SpecValue::String("linear".to_string())),
            },
        },
        GridAttrTarget::Value(val) => val.clone(),
    }
}

fn restore_plot_attr(plot: &mut PlotNode, key: &str, value: Option<SpecValue>) -> bool {
    match value {
        Some(val) => {
            if plot.attributes.get(key) == Some(&val) {
                return false;
            }
            plot.attributes.insert(key.to_string(), val);
            true
        }
        None => plot.attributes.shift_remove(key).is_some(),
    }
}

fn set_declared_size(plot: &mut PlotNode, width: u32, height: u32) {
    plot.attributes
        .insert("width".to_string(), SpecValue::Float(f64::from(width)));
    plot.attributes
        .insert("height".to_string(), SpecValue::Float(f64::from(height)));
}

fn is_column_plot_item(item: &Component) -> bool {
    match item {
        Component::Plot(_) => true,
        Component::VConcat(concat) => {
            concat
                .items
                .first()
                .is_some_and(|first| matches!(first, Component::Plot(_)))
                && concat
                    .items
                    .iter()
                    .skip(1)
                    .all(|rest| matches!(rest, Component::Legend(_)))
        }
        _ => false,
    }
}

fn resize_column_item(item: &Component, width: u32, height: u32) -> Component {
    match item {
        Component::Plot(plot) => {
            let mut resized = plot.clone();
            set_declared_size(&mut resized, width, height);
            Component::Plot(resized)
        }
        Component::VConcat(concat) => Component::VConcat(ConcatNode {
            items: concat
                .items
                .iter()
                .map(|child| resize_column_item(child, width, height))
                .collect(),
            title: concat.title.clone(),
        }),
        other => other.clone(),
    }
}

fn reshape_column_stack_root(root: &Component, stack: bool) -> Option<Component> {
    if stack {
        let Component::HConcat(row) = root else {
            return None;
        };
        let [Component::VConcat(left), Component::HSpace(_), Component::VConcat(right)] =
            row.items.as_slice()
        else {
            return None;
        };
        let [hero, Component::VSpace(_)] = left.items.as_slice() else {
            return None;
        };
        if !is_column_plot_item(hero)
            || right.items.is_empty()
            || !right.items.iter().all(is_column_plot_item)
        {
            return None;
        }
        let mut stacked = Vec::with_capacity(1 + right.items.len());
        stacked.push(resize_column_item(
            hero,
            crate::dashboard::COLUMN_TILE_WIDTH,
            crate::dashboard::COLUMN_TILE_HEIGHT,
        ));
        for item in &right.items {
            stacked.push(resize_column_item(
                item,
                crate::dashboard::COLUMN_TILE_WIDTH,
                crate::dashboard::COLUMN_TILE_HEIGHT,
            ));
        }
        Some(Component::VConcat(ConcatNode {
            items: stacked,
            title: row.title.clone(),
        }))
    } else {
        let Component::VConcat(col) = root else {
            return None;
        };
        if col.items.len() < 2 {
            return None;
        }
        let hero = resize_column_item(
            &col.items[0],
            crate::dashboard::HERO_WIDTH,
            crate::dashboard::HERO_HEIGHT,
        );
        let rest = col.items[1..]
            .iter()
            .map(|item| {
                resize_column_item(
                    item,
                    crate::dashboard::COLUMN_TILE_WIDTH,
                    crate::dashboard::COLUMN_TILE_HEIGHT,
                )
            })
            .collect();
        Some(Component::HConcat(ConcatNode {
            items: vec![
                Component::VConcat(ConcatNode {
                    items: vec![
                        hero,
                        Component::VSpace(SpaceNode {
                            value: SpecValue::Float(f64::from(crate::dashboard::HERO_BOUND)),
                        }),
                    ],
                    title: None,
                }),
                Component::HSpace(SpaceNode {
                    value: SpecValue::Float(f64::from(crate::dashboard::HERO_GUTTER)),
                }),
                Component::VConcat(ConcatNode {
                    items: rest,
                    title: None,
                }),
            ],
            title: col.title.clone(),
        }))
    }
}

fn parse_indexed_tail(rest: &str) -> Option<(usize, &str)> {
    let (idx_str, tail) = rest.split_once(']')?;
    if !tail.is_empty() && !tail.starts_with('/') {
        return None;
    }
    let index = idx_str.parse::<usize>().ok()?;
    Some((index, tail))
}

/// Map a plot path or nested node prefix from the stacked `vconcat` column
/// form back to its canonical unstacked `hconcat` plot path.
#[must_use]
pub(crate) fn canonical_path_for_stacked(path: &str) -> String {
    let Some((index, tail)) = path
        .strip_prefix("root/vconcat[")
        .and_then(parse_indexed_tail)
    else {
        return path.to_string();
    };
    if index == 0 {
        format!("root/hconcat[0]/vconcat[0]{tail}")
    } else {
        format!("root/hconcat[2]/vconcat[{}]{tail}", index - 1)
    }
}

/// Map a plot path or nested node prefix from the canonical unstacked
/// `hconcat` form to the live stacked `vconcat` plot path when
/// [`LiveDashboard::is_column_stacked`] holds.
#[must_use]
pub(crate) fn stacked_path_for_canonical(path: &str) -> String {
    if let Some(tail) = path.strip_prefix("root/hconcat[0]/vconcat[0]") {
        if tail.is_empty() || tail.starts_with('/') {
            return format!("root/vconcat[0]{tail}");
        }
        return path.to_string();
    }
    let Some((index, tail)) = path
        .strip_prefix("root/hconcat[2]/vconcat[")
        .and_then(parse_indexed_tail)
    else {
        return path.to_string();
    };
    format!("root/vconcat[{}]{tail}", index + 1)
}

/// The spacer that holds the hero short of the page's height, in a spec shaped
/// as [`crate::dashboard::Dashboard::to_spec`] writes one: the last item of the
/// `vconcat` that is the first item of the root `hconcat`.
///
/// `None` for a spec of another shape, and the match is the whole of that
/// judgement — an authored `hconcat` whose first item happens to be a `vconcat`
/// ending in a `vspace` is a spec that asked for exactly this and gets it. The
/// shape is matched here rather than a marker being written into the emitted
/// source, because a spec is a file a reader edits and a magic comment they
/// could delete would take the map's axis with it.
fn hero_bound_spacer(spec: &mut Spec) -> Option<&mut SpaceNode> {
    let Some(Component::HConcat(row)) = spec.root.as_mut() else {
        return None;
    };
    let Some(Component::VConcat(column)) = row.items.first_mut() else {
        return None;
    };
    match column.items.last_mut() {
        Some(Component::VSpace(space)) => Some(space),
        _ => None,
    }
}

/// **Draw each plot's own committed selection onto the dashboard scene** — the
/// half of a cross-filter that had no picture.
///
/// The receiving plot narrows and says so by narrowing. The plot the gesture
/// happened on says nothing once the pointer is up: the brush rectangle is an
/// egui quad painted from the drag state, and a committed selection lived only
/// as a predicate in the engine. This is where it acquires ink.
///
/// Applied to the composed dashboard rather than threaded through
/// [`compose_from_results`] because a [`PlotHandle`] already carries every
/// input the band needs — the placed rect, the layout, and the *displayed*
/// scales the gesture inverted through.
fn ink_committed_selections(composed: &mut Composed, session: &Session) {
    for plot in &mut composed.plots {
        if plot.rect.width <= 0.0 || plot.rect.height <= 0.0 {
            continue;
        }
        let held = plot_selection(session, plot);
        // Raster-local, so the shell's press-inside-the-committed-rectangle
        // test — `chart_item::drive_gestures` — can compare it directly
        // against a raw pointer point without knowing this plot's own
        // margin offset.
        plot.committed_rect =
            committed_selection_rect(&plot.layout, &plot.scales, &held).map(|r| {
                SurfaceRect::new(
                    r.x0 + plot.rect.x,
                    r.y0 + plot.rect.y,
                    r.width(),
                    r.height(),
                )
            });
        if held.is_empty() {
            continue;
        }
        let mut band = Scene::new();
        render_committed_selection(&mut band, &plot.layout, &plot.scales, &held);
        composed.scene.append(
            &band,
            Some(kurbo::Affine::translate((plot.rect.x, plot.rect.y))),
        );
    }
}

/// What `plot`'s own gesture is holding right now, read from the live
/// per-contributor selection store.
///
/// Keyed on the contributor path, which is the plot's own node path — so a
/// plot draws the clause IT contributed and never a sibling's, whatever the
/// selection's resolution mode does with the two downstream. That is what
/// makes the band true under `crossfilter`, where the brushed plot's own query
/// omits its own clause and the rows under the band are therefore unfiltered.
fn plot_selection(session: &Session, plot: &PlotHandle) -> CommittedSelection {
    let mut held = CommittedSelection::default();
    for contributors in session.current_selections().values() {
        for (contributor, predicate) in contributors {
            if contributor.0 == plot.path {
                gather_selected(predicate, plot, &mut held);
            }
        }
    }
    held
}

/// Fold one contributor's clause into the channels it constrains.
///
/// `And` is walked because an `intervalXY` sweep dispatches one clause per
/// swept axis, `And`-ed. `Or` is deliberately NOT walked: a disjunction of
/// intervals is several disjoint regions, and drawing one of them as though it
/// were the selection is a picture that reads as a narrower filter than the one
/// in force. Nothing is drawn for a shape this cannot represent.
///
/// The first clause naming a channel is the one drawn.
fn gather_selected(predicate: &Predicate, plot: &PlotHandle, held: &mut CommittedSelection) {
    match predicate {
        Predicate::And(parts) => {
            for part in parts {
                gather_selected(part, plot, held);
            }
        }
        Predicate::Interval { column, lo, hi, .. } => {
            let (Some(lo), Some(hi)) = (bound_position(lo), bound_position(hi)) else {
                return;
            };
            if let Some(slot) = channel_slot(plot, column, held) {
                *slot = Some(Selected::Interval(lo, hi));
            }
        }
        Predicate::Point { column, values, .. } => {
            let categories: Vec<String> = values
                .iter()
                .filter_map(|v| match v {
                    ScalarValue::Text(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            if categories.is_empty() || categories.len() != values.len() {
                return;
            }
            if let Some(slot) = channel_slot(plot, column, held) {
                *slot = Some(Selected::Categories(categories));
            }
        }
        Predicate::Expr(_)
        | Predicate::Param { .. }
        | Predicate::Or(_)
        | Predicate::True
        | Predicate::False => {}
        // A region's cells are not a band on either axis. Their picture is
        // the region's heavier outline, which `crate::regions::ink_regions`
        // draws; leaving them out here also leaves the plot no committed
        // rectangle, so a second click on the region is a click and toggles
        // it off rather than starting a move.
        Predicate::Cells { .. } => {}
    }
}

/// The channel slot `column` occupies on this plot, when the plot draws that
/// column on a positional channel and has not already taken the slot.
///
/// Matched against the columns the plot itself draws on each axis, so a
/// clause a plot did not draw an axis for gets no band. A binned expression is
/// matched there through the field the plot's own gesture sweeps, on the
/// spelling that gesture writes ([`clause_names_axis`]).
///
/// Any other column is matched on its NAME rather than on its spelling. A clause carries the
/// column as a SQL identifier (`"observed by hour"`) because that is what a
/// WHERE has to say; a plot handle carries the name the mark was bound to
/// (`observed by hour`). Comparing the two strings directly matched neither the
/// gesture's own clause nor a hand-written one — [`crate::sql_ident`] is the
/// one place that knows they are the same column.
fn channel_slot<'a>(
    plot: &PlotHandle,
    column: &str,
    held: &'a mut CommittedSelection,
) -> Option<&'a mut Option<Selected>> {
    let gesture = plot.gesture.as_ref();
    let x_field = gesture.and_then(|g| g.x_field.as_ref());
    if clause_names_axis(column, plot.x_column.as_deref(), x_field) && held.x.is_none() {
        return Some(&mut held.x);
    }
    let y_field = gesture.and_then(|g| g.y_field.as_ref());
    if clause_names_axis(column, plot.y_column.as_deref(), y_field) && held.y.is_none() {
        return Some(&mut held.y);
    }
    None
}

/// Whether a clause's `column` is what a plot draws on one axis, given the
/// name the axis was bound to and the field the plot's own gesture sweeps there.
///
/// A binned expression is matched on the spelling its gesture writes,
/// `("revenue" / 1e9)`, against the plot whose axis carries that expression's
/// text — the name its bin is aliased to. A plot draws the clause it
/// contributed ([`plot_selection`]), so the gesture that wrote such a clause is
/// this plot's own; `a_sweep_over_a_binned_expression_filters_and_draws_its_band`
/// draws one. Every other axis is matched on the column's name, as above.
fn clause_names_axis(column: &str, drawn: Option<&str>, swept: Option<&ChannelField>) -> bool {
    let Some(drawn) = drawn else {
        return false;
    };
    match swept {
        Some(field @ ChannelField::Expression(expr)) => {
            expr == drawn && field.clause(crate::sql_ident::quote) == column
        }
        _ => crate::sql_ident::name_of(column) == drawn,
    }
}

/// A bound's position in the units its scale reads — microseconds for the two
/// timestamp forms, matching what `Scale::inverse_f64` returned to build them.
/// `None` for a text bound, which no continuous scale can place.
fn bound_position(value: &ScalarValue) -> Option<f64> {
    match value {
        ScalarValue::Float(n) => Some(*n),
        ScalarValue::Int(i) => Some(*i as f64),
        ScalarValue::TimestampMicros(us) | ScalarValue::TimestampTzMicros(us) => Some(*us as f64),
        ScalarValue::Text(_) => None,
    }
}

/// The local files `spec` reads through `file:` data sources, resolved
/// against `spec_dir` — the list the document's file watcher watches. URLs
/// are not files and are skipped; whether a listed path exists is the
/// watcher's business (a file appearing where the spec expects one is a
/// change worth noticing).
#[must_use]
pub fn spec_data_files(spec: &Spec, spec_dir: Option<&Path>) -> Vec<PathBuf> {
    use brightfield_spec::ast::DataSourceKind;
    spec.data
        .values()
        .filter_map(|source| match &source.kind {
            DataSourceKind::File(f) if !f.contains("://") => Some(match spec_dir {
                Some(dir) => dir.join(f),
                None => PathBuf::from(f),
            }),
            _ => None,
        })
        .collect()
}

/// **The rate a session will run at when nobody named one.**
///
/// This is the driver the sampling mechanism shipped without. `--force-sample`
/// is a switch someone has to already know to reach for.
///
/// Answered from [`brightfield_engine::Session::drawn_primitive_estimate`] —
/// counted before any mark is executed — and decided by
/// [`sample_policy::sample_exponent`], which owns the ceiling and the choice of
/// modulus.
///
/// `None` for a spec that draws complete, and `None` when the estimate cannot
/// be taken: a session that cannot count its own rows has no basis to sample,
/// and drawing complete is what this driver replaced.
fn automatic_sample(session: &Session) -> Option<SampleRate> {
    let estimate = match session.drawn_primitive_estimate() {
        Ok(n) => n,
        Err(e) => {
            eprintln!("warning: cannot estimate drawn primitives, drawing complete: {e}");
            return None;
        }
    };
    let exponent = sample_policy::sample_exponent(estimate)?;
    let rate = SampleRate::from_exponent(exponent);
    if rate.is_none() {
        eprintln!(
            "warning: {estimate} drawn primitives needs a 1-in-2^{exponent} sample, which is \
             past the largest representable rate — drawing complete"
        );
    }
    rate
}

/// The rate to run at: the caller's if they named one, otherwise
/// [`automatic_sample`]'s.
///
/// An explicit `--force-sample` outranks the policy in both directions — it is
/// how one spec is rendered complete and sampled over the same rows for
/// comparison, and a policy that overrode it would take that away.
fn resolved_sample(session: &Session, explicit: Option<SampleRate>) -> Option<SampleRate> {
    match explicit {
        Some(rate) => Some(rate),
        None => automatic_sample(session),
    }
}

/// The unsampled facts for every mark, or `None` per mark when the session is
/// not sampling.
///
/// No query at all for a mark the rate did not reach, which is what keeps an
/// unsampled chart's query count byte-unchanged by this feature's existence.
fn unsampled_facts(session: &mut Session, marks: usize) -> Vec<Option<MarkFacts>> {
    (0..marks)
        .map(|i| match session.unsampled_mark_facts(i) {
            None => None,
            Some(Ok(f)) => Some(f),
            Some(Err(e)) => {
                // A failed facts query must not take the picture down with it:
                // the chart still draws, it just cannot say what it is a
                // sample of, and says so by not claiming.
                eprintln!("warning: unsampled facts for mark {i}: {e}");
                None
            }
        })
        .collect()
}

/// Which marks still summarise rows their plot's frame excludes, by flat mark
/// index.
///
/// Read off [`brightfield_engine::Session::declined_navigation`] — the ONE
/// detection, resolved against the very plan the emitter ran — and gathered
/// here beside [`unsampled_facts`] for the same reason that one is: the live
/// re-present after a gesture takes this path too, so a fact gathered only on
/// the first paint would be silently dropped by the first drag.
///
/// Costs nothing on an unnavigated dashboard: `declined_navigation` returns
/// empty for any plot with no extent in force, without planning a thing.
fn marks_beyond_frame(session: &Session, spec: &Spec, marks: usize) -> Vec<bool> {
    let mut out = vec![false; marks];
    for group in collect_plot_groups(spec) {
        for declined in session.declined_navigation(&group.plot_path) {
            if let Some(slot) = out.get_mut(declined.index) {
                *slot = true;
            }
        }
    }
    out
}

fn active_marks_for_placements(spec: &Spec, placements: &[PlotPlacement]) -> HashSet<usize> {
    let groups = collect_plot_groups(spec);
    let plot_nodes = collect_plot_nodes(spec);
    let mut active = HashSet::new();
    for (pi, (path, _)) in plot_nodes.iter().enumerate() {
        if placements.get(pi).copied() == Some(PlotPlacement::Skip) {
            continue;
        }
        if let Some(group) = groups.iter().find(|g| g.plot_path == *path) {
            active.extend(group.mark_indices.iter().copied());
        }
    }
    active
}

fn skipped_plot_handle(
    plot_path: &str,
    mark_indices: &[usize],
    kinds: &[MarkKind],
    channel_maps: &[ChannelMap],
    ink: ChartInk,
) -> PlotHandle {
    let plot_marks: Vec<MarkKind> = mark_indices.iter().map(|&mi| kinds[mi]).collect();
    let x_column = mark_indices
        .iter()
        .find_map(|&mi| channel_maps.get(mi).and_then(|c| c.get(Channel::X)))
        .map(str::to_string);
    let y_column = mark_indices
        .iter()
        .find_map(|&mi| channel_maps.get(mi).and_then(|c| c.get(Channel::Y)))
        .map(str::to_string);
    PlotHandle {
        path: plot_path.to_string(),
        rect: Rect::new(-1.0, -1.0, 0.0, 0.0),
        scales: ScaleSet::in_ink(ink),
        layout: ChartLayout::new(0.0, 0.0),
        marks: plot_marks,
        gesture: None,
        committed_rect: None,
        x_column,
        y_column,
        group_column: None,
        stack_offset: StackOffset::default(),
        sample: None,
        rows_past: PastEnds::default(),
        hover: None,
        navigated_empty: false,
        fill_column: None,
        legend_declared: false,
        legend_label: brightfield_spec::layout::AxisTitle::Derive,
        legend_below: None,
        legend_right: None,
        axes: PlotAxes::default(),
        shapes: None,
    }
}

/// Build the composited dashboard from a spec and its per-mark execution
/// results. Shared by the one-shot [`compose`] path and the live
/// [`LiveDashboard`] re-query seam, so a re-composite after an interaction takes
/// the identical layout and scene path as the first paint.
///
/// `pins` is the one piece of state that must survive between compositions:
/// a `Domain: Fixed` axis is pinned to the scales its FIRST composition drew
/// against, so this reads a plot's pin from the store before drawing and
/// captures it back afterwards. A caller with nowhere to keep the store passes
/// a fresh one — a composition that is never repeated cannot observe a pin, so
/// the one-shot path is unaffected by construction.
#[allow(clippy::too_many_arguments)]
fn compose_from_results(
    spec: &Spec,
    results: Vec<Result<Vec<RecordBatch>, EngineError>>,
    facts: &[Option<MarkFacts>],
    extents: &ViewExtents,
    beyond_frame: &[bool],
    pins: &mut PlotPins,
    right_legends: &mut Option<Vec<crate::legend::RightBand>>,
    viewport: Rect,
    mode: Mode,
    session: Option<&Session>,
) -> Result<Composed, String> {
    compose_from_results_with_layout(
        spec,
        None,
        results,
        facts,
        extents,
        beyond_frame,
        pins,
        right_legends,
        viewport,
        mode,
        session,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn compose_from_results_with_layout(
    spec: &Spec,
    layout_spec: Option<&Spec>,
    results: Vec<Result<Vec<RecordBatch>, EngineError>>,
    facts: &[Option<MarkFacts>],
    extents: &ViewExtents,
    beyond_frame: &[bool],
    pins: &mut PlotPins,
    // The plots the last composition drew a legend at the right of, read as
    // this one's first guess and written with its answer; `None` guesses from
    // the file. See `LiveDashboard::right_legends`.
    right_legends: &mut Option<Vec<crate::legend::RightBand>>,
    viewport: Rect,
    mode: Mode,
    // The live session, for the one thing this function cannot get from its
    // other arguments: a mark's real column TYPES when its query drew no
    // rows to infer them from. `None` for a caller with no session behind it
    // — every unit test below — which simply leaves the empty-under-navigation
    // fallback unreachable, same as today.
    session: Option<&Session>,
    plot_placements: Option<&[PlotPlacement]>,
) -> Result<Composed, String> {
    // One canvas for the whole composition, resolved once here: every plot's
    // scene and the page they are placed on take the same answer, so a plot
    // cannot end up a different mode from the dashboard behind it.
    let ink = ChartInk::for_mode(mode.is_dark());
    let marks = collect_marks(spec);
    // The plot each mark sits in — the only thing a plot-level attribute needs
    // to reach the mark drawing under it. `projectionType` is that attribute.
    let mark_plots = plot_of_each_mark(spec);
    let mut batches: Vec<Option<RecordBatch>> = Vec::with_capacity(marks.len());
    let mut channel_maps: Vec<ChannelMap> = Vec::with_capacity(marks.len());
    let mut kinds = Vec::with_capacity(marks.len());
    let mut mark_faults: Vec<MarkFault> = Vec::new();
    // What each plot's axis instructions meet once its scales exist: tick formats
    // that sit on an axis of the other kind ([`crossed_tick_formats`]), and axis
    // instructions the axis they meet does not act on
    // ([`inert_axis_instructions`]).
    let mut composed_warnings: Vec<ParseWarning> = Vec::new();
    for (i, result) in results.into_iter().enumerate() {
        // Assemble EVERY materialised chunk into the one batch this mark draws,
        // not just the first ~2048-row chunk. A row-per-mark chart wider than one
        // chunk must draw all its rows; taking `bs.into_iter().next()` silently
        // dropped the rest. Assembly failure is a loud, NAMED error, surfaced
        // here rather than masked by drawing a partial batch.
        let batch = match result {
            Ok(bs) => assemble_batches(bs).map_err(|e| format!("mark {i}: {e}"))?,
            Err(e) => {
                // Kept out of the picture, and no longer kept quiet: the fault
                // rides out on the composition so the window can say which
                // mark the engine refused and why. See [`Composed::mark_faults`].
                eprintln!("warning: skipping mark {i}: {e}");
                let keys = session.map(Session::geometry_keys);
                mark_faults.push(MarkFault {
                    mark: i,
                    message: unkeyed_outline_fault(marks[i], keys, &e.to_string())
                        .unwrap_or_else(|| e.to_string()),
                });
                None
            }
        };
        batches.push(batch);
        channel_maps.push(ChannelMap::from_mark_in_spec(
            marks[i],
            mark_plots.get(i).copied().flatten(),
            &spec.params,
        ));
        kinds.push(marks[i].kind);
    }
    // Whether ANYTHING in this composition actually drew a row — the gate the
    // empty-under-navigation fallback below reads before it keeps a plot
    // placed on nothing. A composition with no real content anywhere (a
    // single-plot spec panned or zoomed past its own data, say) must still
    // fail with "no marks rendered successfully" and let the caller roll the
    // gesture back, exactly as before: `a_settled_gesture_that_drew_nothing_rolls_the_query_store_back`
    // (`tests/navigation_extent.rs`) is a single plot navigated to empty and
    // depends on that failure to know to restore the picture it had. It is
    // only a plot alongside OTHER plots that still drew something for which
    // staying placed, empty, keeps `plots`/`groups` at one index apiece.
    let any_real_batch = batches.iter().any(Option::is_some);

    let active_layout_spec = layout_spec.unwrap_or(spec);
    let concat_title_height = |title: &str, width: f64| {
        let lines = brightfield_render::axis::heading_lines(title, width)
            .lines
            .len();
        PLOT_TITLE_BAND
            + brightfield_render::axis::HEADING_LINE_HEIGHT * (lines.saturating_sub(1) as f64)
    };
    let placed = placed_plots_with(active_layout_spec, viewport, &concat_title_height);
    let concat_titles = if plot_placements.is_none() {
        placed_concat_titles_with(active_layout_spec, viewport, &concat_title_height)
    } else {
        Vec::new()
    };
    let groups = collect_plot_groups(spec);
    let plot_nodes = collect_plot_nodes(spec);
    let brushable = build_brushable_bindings(spec);

    // **The plots that give up the right of their box to a legend.** A legend
    // at a plot's right stands beside that plot and nowhere else, so the plot
    // is drawn in its box less the band ([`crate::legend::carve_right`]) and
    // the band is recorded on its handle. Whether a plot draws one is known
    // only once its scales exist, so the plots are drawn against what the file
    // says, and drawn again when the scales disagree: a legend item over a plot
    // with nothing on colour draws no legend and gives up no room, and a
    // standalone legend with no `for:` falls to the one plot whose scales call
    // for it. The band is as wide as the legend it holds
    // ([`crate::legend::right_band_width_of`]): a list of categories takes at
    // least the default block width, a number legend the width of its values,
    // and either widens up to [`crate::legend::MAX_BLOCK_WIDTH`] for a wider
    // title, which is also known once the scales are, so the first guess from
    // the file is the default list band and the second pass narrows or widens
    // it to match. Carving
    // changes neither a plot's colour scale nor what the file declares, so the
    // second pass draws what the first one found. The first
    // guess is the last composition's answer when there is one, so a plot the
    // file and the scales disagree about is drawn twice once, not on every
    // re-present; and a number legend's band does not shrink while its column
    // stays the same ([`crate::legend::right_legend_bands`]), so a brush that moves
    // its domain does not move the plot on each update.
    let mut carved: Vec<crate::legend::RightBand> = right_legends.clone().unwrap_or_else(|| {
        placed
            .iter()
            .filter(|p| colour_legend_placement(spec, &p.path) == LegendPlacement::Right)
            .map(|p| crate::legend::RightBand {
                path: p.path.clone(),
                name: None,
                measured: false,
                width: crate::legend::right_band_width(),
            })
            .collect()
    });
    let tile_atlas_x = plot_placements.map_or(0.0, |ps| {
        let hero_right = placed
            .iter()
            .enumerate()
            .filter(|(i, _)| matches!(ps.get(*i), Some(PlotPlacement::Hero)))
            .map(|(_, p)| p.rect.x + p.rect.width)
            .fold(0.0_f64, f64::max);
        if hero_right > 0.0 {
            hero_right + 8.0
        } else {
            0.0
        }
    });
    let mut passes = 0;
    let (placements, plots) = loop {
        passes += 1;
        // Own each plot's scene; place them below.
        let mut placements: Vec<(f64, f64, Scene)> = Vec::new();
        let mut plots: Vec<PlotHandle> = Vec::new();
        let mut tile_atlas_y = 0.0_f64;
        for (plot_idx, plot) in placed.iter().enumerate() {
            let placement = plot_placements.and_then(|ps| ps.get(plot_idx).copied());
            let Some(group) = groups.iter().find(|g| g.plot_path == plot.path) else {
                continue;
            };
            if placement == Some(PlotPlacement::Skip) {
                plots.push(skipped_plot_handle(
                    &plot.path,
                    &group.mark_indices,
                    &kinds,
                    &channel_maps,
                    ink,
                ));
                continue;
            }
            let appearance = match placement {
                Some(PlotPlacement::Tile { appearance, .. }) => appearance,
                _ => PlotAppearance::Full,
            };
            let (rect, legend_right) = match placement {
                Some(PlotPlacement::Tile { width, height, .. }) => {
                    let r = Rect::new(
                        tile_atlas_x,
                        tile_atlas_y,
                        f64::from(width.max(1.0)),
                        f64::from(height.max(1.0)),
                    );
                    tile_atlas_y += r.height + 2.0;
                    (r, None)
                }
                _ => match carved.iter().find(|band| band.path == plot.path) {
                    Some(carve) => {
                        let (rect, band) = crate::legend::carve_right(plot.rect, carve.width);
                        (rect, Some(band))
                    }
                    None => (plot.rect, None),
                },
            };

            // The extent this plot is navigated to, if any — read from the ONE
            // store the engine also filters on, so the axes and the numbers cannot
            // describe different ranges.
            let plot_extent = extents.get(&plot.path);

            // The renderers this plot draws through: the marks `configured_renderer`
            // names take the plot's `colorScheme`. The name is read from the spec
            // this composition draws, so a plot redrawn after a gesture, or after
            // the param its `colorScheme` names was written, draws in the scheme
            // it names now. A name no renderer draws, and no name, draw the
            // default ramp. Both lookups below read this one registry, the
            // empty-under-navigation fallback included.
            //
            // A plot's `colorScale` and `colorPivot` ride the same route: read from
            // the spec this composition draws, so a param that holds either is read
            // as it stands now, and handed to the dot renderers and the geo
            // renderer beside the scheme. `diverging`, `log` and `quantile` are
            // named here; the dots read all three, and a geo mark reads `log` and
            // `quantile`. Any other name draws the linear ramp, and the parser has
            // said so. The scheme the plot WROTE is kept
            // apart from the one it draws, because a diverging scale with no scheme
            // is the design system's blue-red pair and not the sequential default.
            let plot_node = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| node);
            let written_scheme = plot_node
                .and_then(|node| resolve_colour_scheme_name(node, &spec.params))
                .and_then(SequentialScheme::from_wire);
            let scheme = written_scheme.unwrap_or_default();
            let colour_scale = match plot_node {
                Some(node) if resolve_colour_scale_diverging(node, &spec.params) => {
                    ColourScale::Diverging {
                        pivot: resolve_colour_pivot(node, &spec.params),
                        scheme: written_scheme,
                    }
                }
                Some(node) if resolve_colour_scale_log(node, &spec.params) => ColourScale::Log,
                Some(node) if resolve_colour_scale_quantile(node, &spec.params) => {
                    ColourScale::Quantile {
                        steps: resolve_colour_steps(node, &spec.params)
                            .unwrap_or(DEFAULT_QUANTILE_STEPS),
                    }
                }
                _ => ColourScale::Linear,
            };
            let registry = default_renderers_scaled(scheme, colour_scale);

            // Backs `chart_data` in the empty-under-navigation fallback below —
            // declared here, ahead of `chart_data`, so it outlives the borrows
            // `chart_data` takes of it (Rust drops locals in reverse declaration
            // order, and a `ChartData` is exactly as long-lived as the `&Scene`
            // built from it needs).
            let mut synthetic_batches: Vec<RecordBatch> = Vec::new();
            let mut chart_data: Vec<ChartData<'_>> = Vec::new();
            // Set by the empty-under-navigation fallback below, and there alone,
            // once it has actually populated `chart_data` rather than merely
            // attempted to — see [`PlotHandle::navigated_empty`].
            let mut navigated_empty = false;
            let mut plot_marks: Vec<MarkKind> = Vec::new();
            let mut plot_domains = UnsampledDomains::default();
            let mut plot_x_column: Option<String> = None;
            let mut plot_y_column: Option<String> = None;
            let mut plot_group_column: Option<String> = None;
            let mut plot_fill_column: Option<String> = None;
            let mut plot_stroke_column: Option<String> = None;
            // The marks this plot DREW, in draw order — the candidates a hover can
            // read. A mark the engine refused is not on screen, so a pointer
            // cannot be resting on it, and offering it here would hand a reader a
            // row from a layer they cannot see.
            let mut drawn: Vec<usize> = Vec::new();
            for &mi in &group.mark_indices {
                let Some(batch) = batches.get(mi).and_then(|b| b.as_ref()) else {
                    continue;
                };
                let renderer: &dyn MarkRenderer = match find_renderer(&registry, kinds[mi]) {
                    Some(r) => r,
                    None => {
                        eprintln!("warning: no renderer for mark {mi} — skipping");
                        continue;
                    }
                };
                plot_marks.push(kinds[mi]);
                drawn.push(mi);
                if plot_x_column.is_none() {
                    plot_x_column = channel_maps[mi].get(Channel::X).map(str::to_string);
                }
                if plot_y_column.is_none() {
                    plot_y_column = channel_maps[mi].get(Channel::Y).map(str::to_string);
                }
                if plot_group_column.is_none() {
                    plot_group_column = channel_maps[mi].stacked_group().map(str::to_string);
                }
                if plot_fill_column.is_none() {
                    plot_fill_column = channel_maps[mi].get(Channel::Fill).map(str::to_string);
                }
                if plot_stroke_column.is_none() {
                    plot_stroke_column = channel_maps[mi].get(Channel::Stroke).map(str::to_string);
                }
                // A mark is sampled exactly when the session produced unsampled
                // facts for it; `drawn` is what actually arrived, `of` is what the
                // same query returns without the clause.
                let sample = facts.get(mi).and_then(Option::as_ref).map(|f| SampleFact {
                    drawn: batch.num_rows() as u64,
                    of: f.rows,
                });
                if let Some(f) = facts.get(mi).and_then(Option::as_ref) {
                    // Unioned across the plot's marks for the reason the categories
                    // below are, and it bites harder here: the colour channel has a
                    // containment test that refuses a domain it cannot trust, and
                    // the positional one has none, so one mark's extent installed
                    // over the plot clips its siblings out of the frame entirely.
                    for (channel, measured) in [(Channel::X, f.x_domain), (Channel::Y, f.y_domain)]
                    {
                        if let Some(measured) = measured {
                            plot_domains.merge_extent(channel, measured);
                        }
                    }
                    // Keyed by the channel's Mosaic wire name on the way out of the
                    // engine, which owns no view vocabulary. Unioned across the
                    // plot's marks, because the scale this is checked against is: a
                    // plot draws one scale per channel and its drawn domain is the
                    // union of what its marks drew, so the measured set has to be
                    // the union of what its marks measured or the comparison is
                    // between two differently-assembled lists.
                    for (wire, cats) in &f.categories {
                        let Some(channel) = Channel::from_wire(wire) else {
                            continue;
                        };
                        plot_domains.merge_categories(channel, cats);
                    }
                    // The band channels' unsampled ORDER, keyed and unioned the
                    // same way, and kept apart from the sets above because it is a
                    // different quantity: a band scale reads the order, a colour
                    // scale reads only the membership.
                    for (wire, cats) in &f.band_categories {
                        let Some(channel) = Channel::from_wire(wire) else {
                            continue;
                        };
                        plot_domains.merge_band_categories(channel, cats);
                    }
                }
                chart_data.push(ChartData {
                    batch,
                    channel_map: &channel_maps[mi],
                    renderer,
                    layout: ChartLayout::new(rect.width, rect.height),
                    view_extent: plot_extent,
                    highlight: None,
                    sample,
                    beyond_frame: beyond_frame.get(mi).copied().unwrap_or(false),
                });
            }
            if chart_data.is_empty() {
                // A plot whose marks each queried clean and came back with no
                // rows — no engine refusal touched this group (`mark_faults`
                // carries no entry for any of its marks) and the plot itself has
                // a navigated extent in force. That second condition is what
                // makes this the empty-under-NAVIGATION case rather than an
                // ordinary empty result: an unnavigated plot with no marks to
                // draw keeps today's behaviour (dropped below), because there is
                // no "held frame" for it to stay honest about.
                let no_faults = !group
                    .mark_indices
                    .iter()
                    .any(|mi| mark_faults.iter().any(|f| f.mark == *mi));
                if let (true, Some(session)) = (
                    plot_extent.is_some() && no_faults && any_real_batch,
                    session,
                ) {
                    // Fetch each mark's real column types first, with no
                    // `ChartData` borrowing `synthetic_batches` yet — the second
                    // pass below is what turns them into entries, once this
                    // plot's own marks have a home apiece. A schema miss on any
                    // of them (the source has since vanished, say) abandons the
                    // whole plot rather than drawing one layer's axes and not the
                    // other's, so `chart_data` stays empty and the plot is
                    // dropped exactly as it would be without this fallback.
                    let renderers: Vec<(usize, &(dyn MarkRenderer + Send + Sync))> = group
                        .mark_indices
                        .iter()
                        .filter_map(|&mi| find_renderer(&registry, kinds[mi]).map(|r| (mi, r)))
                        .collect();
                    if renderers.len() == group.mark_indices.len() {
                        for &(mi, _) in &renderers {
                            if let Ok(schema) = session.mark_schema(mi) {
                                synthetic_batches.push(RecordBatch::new_empty(schema));
                            }
                        }
                        if synthetic_batches.len() == renderers.len() {
                            for (k, &(mi, renderer)) in renderers.iter().enumerate() {
                                plot_marks.push(kinds[mi]);
                                drawn.push(mi);
                                if plot_x_column.is_none() {
                                    plot_x_column =
                                        channel_maps[mi].get(Channel::X).map(str::to_string);
                                }
                                if plot_y_column.is_none() {
                                    plot_y_column =
                                        channel_maps[mi].get(Channel::Y).map(str::to_string);
                                }
                                if plot_fill_column.is_none() {
                                    plot_fill_column =
                                        channel_maps[mi].get(Channel::Fill).map(str::to_string);
                                }
                                if plot_stroke_column.is_none() {
                                    plot_stroke_column =
                                        channel_maps[mi].get(Channel::Stroke).map(str::to_string);
                                }
                                chart_data.push(ChartData {
                                    batch: &synthetic_batches[k],
                                    channel_map: &channel_maps[mi],
                                    renderer,
                                    layout: ChartLayout::new(rect.width, rect.height),
                                    view_extent: plot_extent,
                                    highlight: None,
                                    // Zero rows either way, and no sampling
                                    // clause dropped any of them — the frame is
                                    // empty because the reader navigated it there.
                                    sample: None,
                                    beyond_frame: beyond_frame.get(mi).copied().unwrap_or(false),
                                });
                            }
                            navigated_empty = true;
                        } else {
                            synthetic_batches.clear();
                        }
                    }
                }
                if chart_data.is_empty() {
                    continue;
                }
            }

            // Axis + plot titles, then grow the margins to reserve their band.
            let title_maps: Vec<&ChannelMap> = chart_data.iter().map(|d| d.channel_map).collect();
            let titles = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_titles(node, &title_maps))
                .unwrap_or_default();
            drop(title_maps);

            // Axis insets so edge marks render whole inside the frame clip.
            let explicit_insets = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_plot_insets(node))
                .unwrap_or_default();
            let inset_entries: Vec<_> = chart_data
                .iter()
                .map(|d| (d.batch, d.channel_map, d.renderer))
                .collect();
            let insets =
                resolve_insets_for_marks(explicit_insets, &inset_entries, DEFAULT_SCALE_INSET);
            drop(inset_entries);

            // The margins the spec declared, laid over the defaults: what the
            // author wrote is the floor and what the plot's own furniture needs
            // grows it, never the other way round.
            let declared_margins = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_plot_margins(node))
                .unwrap_or_default();

            // Three bands, reserved the same way: one for the axis titles, one for
            // the sampling notice, and the title row an untitled axis's count of
            // the rows past its fixed ends is drawn in. Growing the margin is what
            // makes the device removable later without disturbing anything else's
            // geometry.
            // What this plot's spec asked to hold still, and what it is holding
            // still so far. The pin is READ before the draw and CAPTURED after, so
            // the first composition draws against its own inference (there is
            // nothing to hold to yet) and every later one draws against that.
            let fixed = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_fixed_domains(node))
                .unwrap_or_default();
            let held_pins = pins.get(&plot.path).cloned().unwrap_or_default();
            // The ends the spec wrote as two numbers, read from the spec this
            // composition draws so a param that holds them is read as it stands
            // now. They are laid over what the plot holds and are not stored with
            // it: the next composition reads them again.
            let written_ends = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| read_domains_in(node, &spec.params))
                .unwrap_or_default();
            let plot_pins = held_pins.clone().with_written_ends(&written_ends);

            // Which of this plot's marks count their rows past an end the file
            // fixed, index for index with `chart_data`: a dot whose plan returns
            // rows one for one. A dot that aggregates or bins draws a mark per
            // group, and the emitter's plan is what says so.
            let counts_rows: Vec<bool> = drawn
                .iter()
                .zip(&plot_marks)
                .map(|(&mi, &kind)| {
                    mark_counts_rows_past(kind)
                        && plan_for_mark(spec, mi, None, None).is_ok_and(|p| plan_returns_rows(&p))
                })
                .collect();
            let sparkline = appearance == PlotAppearance::Sparkline;
            let titles = if sparkline {
                brightfield_render::title::ResolvedTitles::default()
            } else {
                titles
            };
            let plot_sample = (!sparkline)
                .then(|| chart_data.iter().find_map(|d| d.sample))
                .flatten();
            let base_margins = if sparkline {
                Margins {
                    top: 2.0,
                    right: 2.0,
                    bottom: 2.0,
                    left: 2.0,
                }
            } else {
                sample_band_margins(
                    grow_margins_at(
                        Margins::default().with_declared(declared_margins),
                        &titles,
                        rect.width,
                    ),
                    plot_sample.is_some(),
                )
            };
            let base_layout =
                ChartLayout::with_margins_and_insets(rect.width, rect.height, base_margins, insets);
            for d in &mut chart_data {
                d.layout = base_layout;
            }
            // An untitled axis with written ends and a counting mark can grow
            // `base_margins` for an out-of-range count. Titled plots skip this
            // pre-pass and infer scales once inside `draw_plot_with_counting`;
            // untitled plots whose count is zero reuse the inferred scales
            // directly because `base_layout` does not move.
            let untitled_fixed = !sparkline
                && counts_rows.contains(&true)
                && ((titles.x.is_none() && plot_pins.x_written)
                    || (titles.y.is_none() && plot_pins.y_written));
            let (margins, pre_pinned) = if untitled_fixed {
                let (scales, past) = {
                    let refs: Vec<&ChartData<'_>> = chart_data.iter().collect();
                    resolve_pinned_scales_and_rows_past(
                        &refs,
                        &counts_rows,
                        &plot_domains,
                        &plot_pins,
                        ink,
                    )
                };
                let grown = rows_past_band_margins(base_margins, &titles, past);
                let unchanged = (grown.bottom - base_margins.bottom).abs() < f64::EPSILON
                    && (grown.left - base_margins.left).abs() < f64::EPSILON;
                (grown, unchanged.then_some((scales, past)))
            } else {
                (base_margins, None)
            };
            let layout = if pre_pinned.is_some() || !untitled_fixed {
                base_layout
            } else {
                let grown_layout =
                    ChartLayout::with_margins_and_insets(rect.width, rect.height, margins, insets);
                for d in &mut chart_data {
                    d.layout = grown_layout;
                }
                grown_layout
            };
            // A title is the plot's heading, set across the plot's whole width,
            // the band at its right included, and wrapped onto a second line
            // when it is wider than that; so the band at a titled plot's right
            // starts under the heading's lines rather than beside them, where
            // its legend would cover the end of a long title.
            let legend_right = match legend_right {
                Some(band) if titles.plot.is_some() => {
                    Some(crate::legend::below_title(band, layout.plot_y_start()))
                }
                band => band,
            };

            // What this plot's spec asked each positional axis's ticks to target
            // — `xTicks`/`yTicks`. A plot that asks for neither reads back its
            // default via `TickCounts::x_target`/`y_target` inside the draw call
            // below, same as before this resolver existed. The six axis keys below
            // are read from the spec this composition draws, so a param that holds
            // one is read as it stands now.
            let tick_counts = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_tick_counts_in(node, &spec.params))
                .unwrap_or_default();

            // What this plot's spec asked each positional axis's tick TEXT to
            // follow — `xTickFormat`/`yTickFormat`, when it wrote a number or a date
            // format.
            // A plot that asks for neither draws the text its axes drew before a
            // format could be asked for.
            let tick_formats = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_tick_formats_in(node, &spec.params))
                .unwrap_or_default();

            // Which positional axes this plot's spec asked to draw gridlines —
            // `grid`, `xGrid`, `yGrid`. A plot that asks for none draws them on
            // both axes, as before these keys were read.
            let grid = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_grid_lines_in(node, &spec.params))
                .unwrap_or_default();

            // Where this plot's spec asked each positional axis to start and end —
            // `xZero`, `xNice`, `yZero`, `yNice`. A plot that asks for none carries
            // its axes no further than its data and its marks take them, as before
            // these keys were read.
            let axis_ends = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_axis_ends_in(node, &spec.params))
                .unwrap_or_default();

            // Which way this plot's spec asked each positional axis to run —
            // `xReverse`, `yReverse`. A plot that asks for neither draws x from the
            // left edge to the right and y from the bottom to the top, as before
            // these keys were read. The scales this builds are the ones the plot
            // handle keeps, so the brush inverts a pixel through the axis as drawn.
            let axis_reverse = plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| resolve_axis_reverse_in(node, &spec.params))
                .unwrap_or_default();

            // Whether this plot's spec asked its colour to run the other way —
            // `colorReverse`, read from the spec this composition draws so a param
            // that holds it is read as it stands now. The dots are the marks that
            // turn it: a plot that draws none keeps the ramp it draws today.
            let colour_reverse = plot_node
                .is_some_and(|node| resolve_colour_reverse(node, &spec.params))
                && colour_reverse_applies(&plot_marks);

            // The ends and colours the plot's spec wrote for its colour —
            // `colorDomain` and `colorRange` — and the steps it cuts the ramp into,
            // `colorScale: quantize` with `colorN`, read from the spec this
            // composition draws so a param that holds any of them is read as it
            // stands now. Dots and hexbins take all of them; a plot with neither
            // keeps the ramp it draws today
            // (`a_cell_a_heatmap_and_a_raster_keep_their_ramp`). A line, an area, a
            // bar, a rectangle, a cell or text takes the categories and colours the
            // plot writes for a categorical colour scale and leaves a fill ramp
            // alone (`a_line_with_a_written_colour_range_draws_it`); a line split
            // by a number stroke column takes them all on its stroke ramp.
            let colour_override = plot_node
                .and_then(|node| {
                    if colour_override_applies(&plot_marks) {
                        Some(ColourOverride::of_plot(node, &spec.params))
                    } else if colour_categories_apply(&plot_marks) {
                        Some(ColourOverride::of_plot(node, &spec.params).categorical_only())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();

            let refs: Vec<&ChartData<'_>> = chart_data.iter().collect();
            // `draw_inline_legend = false`: the legend is NOT baked into the data
            // scene. The shell draws it as a native margin panel outside the plot
            // rect, from the scales returned here — one legend per chart, one
            // source of truth, and no in-plot swatch block a margin copy could
            // drift from or that could sit on top of the marks.
            let DrawnPlot {
                mut scene,
                scales,
                blank,
                rows_past,
            } = draw_plot_with_counting(
                &refs,
                &counts_rows,
                &PlotOptions {
                    draw_inline_legend: false,
                    titles: &titles,
                    domains: &plot_domains,
                    pins: &plot_pins,
                    tick_counts,
                    tick_formats: &tick_formats,
                    grid,
                    axis_ends,
                    axis_reverse,
                    colour_override: &colour_override,
                    colour_reverse,
                    ink,
                },
                pre_pinned,
                appearance,
            );
            // A layer that had rows and put no ink down leaves a plot with axes
            // and nothing in them unless it is named; the note says which mark
            // and why, on the tile and on an export's stderr alike.
            let blank_layers: Vec<ParseWarning> = blank
                .iter()
                .filter(|&&k| refs[k].batch.num_rows() > 0)
                .map(|&k| ParseWarning::MarkDrewNothing {
                    mark: plot_marks[k].wire_name().to_string(),
                    reason: why_drew_nothing(refs[k], &scales, plot_marks[k]),
                })
                .collect();
            let axes = if sparkline {
                PlotAxes::default()
            } else {
                // Where the axes just drawn put their title, labels and line, taken
                // from the routine that drew them and kept on the plot's handle.
                let axes = plot_axis_targets_with_rows_past(
                    &refs,
                    &titles,
                    tick_counts,
                    &tick_formats,
                    &scales,
                    rows_past,
                );
                render_rows_past(&mut scene, &layout, &scales, rows_past, ink);
                axes
            };
            drop(refs);
            drop(chart_data);

            for warning in plot_nodes
                .iter()
                .find(|(p, _)| *p == plot.path)
                .map(|(_, node)| {
                    // A key given through a `$param` that holds a value its judge
                    // refuses is named as the same value written in the file is;
                    // the parser could not, having no value to judge.
                    let mut found = param_held_axis_warnings(node, &spec.params);
                    found.extend(param_held_colour_warnings(node, &spec.params));
                    found.extend(repeated_colours(&scales, &colour_override));
                    found.extend(blank_layers.iter().cloned());
                    found.extend(crossed_tick_formats(node, spec, &tick_formats, &scales));
                    found.extend(inert_axis_instructions(
                        &plot_label(&plot.path, node),
                        node,
                        spec,
                        axis_ends,
                        tick_counts,
                        &tick_formats,
                        axis_reverse,
                        &written_ends,
                        &scales,
                    ));
                    found
                })
                .unwrap_or_default()
            {
                if !composed_warnings.contains(&warning) {
                    composed_warnings.push(warning);
                }
            }

            if !fixed.is_empty() {
                let mut held = held_pins;
                held.capture(&scales, fixed);
                pins.insert(plot.path.clone(), held);
            }

            // REFUSE rather than draw a confidently wrong picture. A sampled plot
            // whose scale set carries a channel `apply_unsampled_domains` cannot
            // restore renders a value in a different place, or a different colour,
            // than the complete one — under a notice that tells the reader rows
            // were dropped and not that any value moved. Checked here because here is where the scales exist — one
            // seam covering `--force-sample` on `brightfield-shot`, on the live
            // window, and every re-present after a gesture, rather than three
            // argument parsers each remembering.
            //
            // The list this reads is derived from the scales and the domains, so it
            // narrows on its own as restorations become available rather than being
            // edited: a colour channel whose set `plot_domains` carries is no longer
            // in it.
            if plot_sample.is_some() {
                let unrestorable = unrestorable_under_sampling(&scales, &plot_domains);
                let has_opacity_column = drawn
                    .iter()
                    .any(|&mi| channel_maps[mi].opacity_column().is_some());
                if !unrestorable.is_empty() || has_opacity_column {
                    let mut names: Vec<&str> =
                        unrestorable.iter().map(|(c, _)| c.wire_name()).collect();
                    let mut faults: Vec<String> = unrestorable
                        .iter()
                        .map(|(c, why)| format!("{} is {}", c.wire_name(), why.reason()))
                        .collect();
                    if has_opacity_column {
                        names.push("opacity");
                        faults.push(
                            "opacity is an opacity column anchored to the drawn rows, which a \
                             sample would rescale"
                                .to_string(),
                        );
                    }
                    let names = names.join(", ");
                    return Err(format!(
                        "refusing to sample plot {}: {}. The sampled render would place or colour \
                     the same value differently from the complete one, and the sampling notice \
                     would not say so. Drop {names} from this plot, or bind {names} to a column \
                     whose domain the unsampled query can put back.",
                        plot.path,
                        faults.join("; "),
                    ));
                }
            }

            placements.push((rect.x, rect.y, scene));

            let gesture = brushable
                .iter()
                .find(|b| b.parent_plot.0 == plot.path)
                .map(|b| GestureBinding {
                    selection: b.selection.clone(),
                    contributor: b.parent_plot.clone(),
                    kind: b.kind,
                    x_field: b.channels.x.clone(),
                    y_field: b.channels.y.clone(),
                });
            let hover = hover_layer(
                &group.mark_indices,
                &drawn,
                &marks,
                &channel_maps,
                &scales,
                &tick_formats,
            );
            let shapes = shape_layer(
                &drawn,
                &marks,
                &batches,
                &channel_maps,
                &scales,
                session.map(Session::geometry_keys),
            );
            // A map keeps its shape, so in a box taller than it needs it sits
            // lower than the box's top, and the band at its right starts level
            // with it rather than alone above it.
            let legend_right = match (legend_right, crate::legend::map_top(&scales)) {
                (Some(band), Some(top)) => {
                    let below = band.y - rect.y;
                    Some(crate::legend::below_title(band, top - below))
                }
                (band, _) => band,
            };
            plots.push(PlotHandle {
                path: plot.path.clone(),
                rect,
                scales,
                layout,
                marks: plot_marks,
                gesture,
                x_column: plot_x_column,
                y_column: plot_y_column,
                group_column: plot_group_column,
                // The legend scale is the plot's fill scale, or its stroke scale
                // when no mark fills, so the name follows the same order.
                fill_column: plot_fill_column.or(plot_stroke_column),
                stack_offset: plot_nodes
                    .iter()
                    .find(|(p, _)| *p == plot.path)
                    .map(|(_, node)| resolve_plot_stack_offset(node))
                    .unwrap_or_default(),
                sample: plot_sample,
                rows_past,
                hover,
                shapes,
                navigated_empty,
                // Set by `ink_committed_selections` alone — a one-shot
                // composition has no session to hold a selection and does not
                // call it, so it stays `None` here.
                committed_rect: None,
                legend_declared: false,
                legend_label: brightfield_spec::layout::AxisTitle::Derive,
                legend_below: None,
                legend_right,
                axes,
            });
        }
        crate::legend::declare_legends(spec, viewport, &concat_title_height, &mut plots);
        let drawn = crate::legend::right_legend_bands(&plots, &carved);
        if crate::legend::same_carving(&drawn, &carved) || passes == 2 {
            *right_legends = Some(drawn);
            break (placements, plots);
        }
        carved = drawn;
    };

    let any_active = plot_placements.is_none_or(|ps| ps.iter().any(|p| *p != PlotPlacement::Skip));
    if placements.is_empty() && any_active {
        // Carry the reasons out with the failure. When EVERY mark is refused
        // there is no composition to hang [`Composed::mark_faults`] on, and
        // this is exactly the case where the reasons matter most — a bare "no
        // marks rendered successfully" is the sentence a user got instead of
        // DuckDB naming the column it could not bind.
        return Err(if mark_faults.is_empty() {
            "no marks rendered successfully".to_string()
        } else {
            format!(
                "no marks rendered successfully — {}",
                mark_faults
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        });
    }

    let (width, height) = if plot_placements.is_some() {
        let w = plots
            .iter()
            .filter(|p| p.rect.width > 0.0 && p.rect.height > 0.0)
            .map(|p| p.rect.x + p.rect.width)
            .fold(1.0_f64, f64::max)
            .ceil() as u32;
        let h = plots
            .iter()
            .filter(|p| p.rect.width > 0.0 && p.rect.height > 0.0)
            .map(|p| p.rect.y + p.rect.height)
            .fold(1.0_f64, f64::max)
            .ceil() as u32;
        (w, h)
    } else {
        let w = placed
            .iter()
            .map(|p| p.rect.x + p.rect.width)
            .chain(concat_titles.iter().map(|ct| ct.rect.x + ct.rect.width))
            .fold(0.0_f64, f64::max)
            .ceil() as u32;
        let h = placed
            .iter()
            .map(|p| p.rect.y + p.rect.height)
            .chain(concat_titles.iter().map(|ct| ct.rect.y + ct.rect.height))
            .fold(0.0_f64, f64::max)
            .ceil() as u32;
        (w, h)
    };

    let refs2: Vec<(f64, f64, &Scene)> = placements.iter().map(|(x, y, s)| (*x, *y, s)).collect();
    let mut scene = compose_dashboard(f64::from(width), f64::from(height), &refs2, ink);
    for ct in &concat_titles {
        brightfield_render::axis::render_heading_at(
            &mut scene,
            ct.rect.x,
            ct.rect.y,
            ct.rect.width,
            &ct.title,
            ink,
        );
    }

    let title = spec.meta.as_ref().and_then(|m| m.title.clone());
    Ok(Composed {
        scene,
        bare: None,
        width,
        height,
        title,
        plots,
        params: param_controls(spec),
        intervals: interval_controls(spec),
        // Attached by the load path, which is the only place that holds the
        // ParseOutput. `compose_from_results` is also reached on every
        // re-present after an interaction, where re-deriving diagnostics from
        // the spec alone would silently lose the parse warnings. What is set here
        // is what this composition found itself, which `with_diagnostics` keeps
        // when the load's are put beside it (`a_repaint_says_a_crossed_format_once`).
        diagnostics: LoadDiagnostics::from_composition(&composed_warnings),
        // Live-queried this very composition — no materialised run output is
        // being previewed, so no currency claim is made (or owed). A caller
        // previewing run output annotates with `with_run_state`, ingesting
        // from the run's contract.
        run_state: None,
        mark_faults,
        mode,
        // Attached by the caller with `with_row_count`, at the call site
        // that still holds the `Session` a count is read from —
        // `compose_from_results` runs after `execute_all`, over batches
        // already fetched, and has no session to query.
        rows: None,
    })
}

/// The note a plot owes when its categorical colour scale has more categories
/// than the palette has colours: the categories past the palette's next-to-last
/// colour share its last one, under one "Other". A plot that writes its own `colorRange` chose its
/// colours and gets no note (`an_explicit_colour_range_carries_no_note`). Fill and stroke are judged alike, and a plot that
/// colours both over the same categories gets the one note, as the caller keeps
/// a warning once.
fn repeated_colours(scales: &ScaleSet, written: &ColourOverride) -> Vec<ParseWarning> {
    if written.range.is_some() {
        return Vec::new();
    }
    [Channel::Fill, Channel::Stroke]
        .into_iter()
        .filter_map(|channel| match scales.get(channel)? {
            Scale::Colour {
                categories,
                palette,
            } if categories.len() > palette.len() => Some(ParseWarning::ColoursRepeat {
                categories: categories.len(),
                palette: palette.len(),
            }),
            _ => None,
        })
        .collect()
}

/// The warnings for a plot's tick formats that sit on an axis of the other kind:
/// a number format on a date axis, a date format on a number axis. A format of
/// either kind on an axis of names is no kind's to cross and is named by
/// [`inert_axis_instructions`], through [`tick_format_applies`].
///
/// Known here, where the data has typed the scales, and asked of
/// [`tick_format_crosses_axis`], the same judge the axis draws through, so a
/// format the axis drops for its kind is named here
/// (`a_format_of_the_other_kind_is_named_and_the_axis_draws_its_default_text`).
/// The axis then draws its default text, which is what the warning says.
fn crossed_tick_formats(
    node: &PlotNode,
    spec: &Spec,
    formats: &TickFormats,
    scales: &ScaleSet,
) -> Vec<ParseWarning> {
    // A plot with a map projection has no axis to cross: its x and y are planar
    // units, and a tick format on it is named once, by
    // [`inert_axis_instructions`], as an instruction the map drops.
    if !axis_keys_apply(scales) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (key, channel, format) in [
        ("xTickFormat", Channel::X, &formats.x),
        ("yTickFormat", Channel::Y, &formats.y),
    ] {
        let (Some(format), Some(scale)) = (format, scales.get(channel)) else {
            continue;
        };
        if !tick_format_crosses_axis(scale, format) {
            continue;
        }
        let Some(SpecValue::String(value)) = literal_attribute(node, &spec.params, key) else {
            continue;
        };
        out.push(ParseWarning::TickFormatOnWrongAxis {
            attribute: key.to_string(),
            value: value.clone(),
            format: match format {
                AxisFormat::Number(_) => "number",
                AxisFormat::Date(_) => "date",
            }
            .to_string(),
            axis: axis_kind(scale)
                .map_or("positional", AxisKind::word)
                .to_string(),
        });
    }
    out
}

/// The plot axis a scale channel is.
fn plot_axis(channel: Channel) -> PlotAxis {
    match channel {
        Channel::X => PlotAxis::X,
        _ => PlotAxis::Y,
    }
}

/// The warnings for a plot's axis instructions that the axis they meet does not
/// act on: `xZero`, `xNice` or `xTicks` (and the `y` of each) on an axis that
/// does not follow it, `xTickFormat` (and `yTickFormat`) of either kind on an
/// axis of names, and any x or y axis instruction (`xZero`, `xNice`, `xTicks`,
/// `xTickFormat`, `xGrid`, `xReverse`, the bare `grid`) on a plot with a map
/// projection, whose x and y are no axis.
///
/// Known here, where the data has typed the scales, and asked of the judges the
/// draw goes through ([`axis_ends_apply`], [`tick_count_applies`],
/// [`tick_format_applies`], [`axis_keys_apply`]), so an instruction the draw
/// drops is an instruction that was named
/// (`an_instruction_an_axis_takes_none_of_is_named_and_the_plot_draws_without_it`,
/// `a_tick_format_on_an_axis_of_names_is_named_and_the_names_are_drawn`,
/// `a_projected_plots_axis_keys_are_named_and_the_map_draws_without_them`).
/// A key set to `false`, or to a value the resolvers read as no request, is no
/// instruction and says nothing. A plot with a projection says each key once,
/// as changing nothing on a plot with a map projection, and says nothing of the
/// kind of axis the key landed on, since there is none.
// Each argument is resolved elsewhere from the plot and read here once, so a
// struct would be a name for the argument list rather than for a thing.
#[allow(clippy::too_many_arguments)]
fn inert_axis_instructions(
    plot: &str,
    node: &PlotNode,
    spec: &Spec,
    ends: AxisEnds,
    counts: TickCounts,
    formats: &TickFormats,
    reverse: AxisReverse,
    written: &DomainReadings,
    scales: &ScaleSet,
) -> Vec<ParseWarning> {
    let projected = !axis_keys_apply(scales);
    // `grid` and `xGrid` are no instruction unless they ask for gridlines.
    let grid_asked =
        |key: &str| literal_attribute(node, &spec.params, key).and_then(grid_switch) == Some(true);
    let mut out = Vec::new();
    // A listed domain this plot's axis does not take, named once however many
    // axes `xyDomain` landed it on, as the spec's own refusal is.
    let mut unread_lists: Vec<(&str, &str)> = Vec::new();
    for (channel, zero, nice, ticks, format, grid, reversed) in [
        (
            Channel::X,
            ("xZero", ends.x.zero),
            ("xNice", ends.x.nice),
            ("xTicks", counts.x.is_some()),
            ("xTickFormat", formats.x.is_some()),
            ("xGrid", grid_asked("xGrid")),
            ("xReverse", reverse.x),
        ),
        (
            Channel::Y,
            ("yZero", ends.y.zero),
            ("yNice", ends.y.nice),
            ("yTicks", counts.y.is_some()),
            ("yTickFormat", formats.y.is_some()),
            ("yGrid", grid_asked("yGrid")),
            ("yReverse", reverse.y),
        ),
    ] {
        // A list of categories orders a band and nothing else: on any other
        // axis it is a domain that is not two numbers, and is named as one. An
        // axis with no scale (a layer that drew no rows) has no kind to judge
        // it against, and says nothing, as two numbers there do.
        if let (DomainReading::Categories { key, value, .. }, Some(scale)) =
            (written.axis(plot_axis(channel)), scales.get(channel))
        {
            let taken =
                !projected && written_domain_applies(written.axis(plot_axis(channel)), scale);
            if !taken && !unread_lists.contains(&(*key, value.as_str())) {
                unread_lists.push((key, value));
                out.push(ParseWarning::UnreadAxisEnds {
                    attribute: (*key).to_string(),
                    value: value.clone(),
                    plot: plot.to_string(),
                });
            }
        }
        if projected {
            for (key, set) in [zero, nice, ticks, format, grid, reversed] {
                if set {
                    out.push(ParseWarning::AxisAttributeUnderProjection {
                        attribute: key.to_string(),
                        plot: plot.to_string(),
                    });
                }
            }
        } else if let Some((scale, axis)) = scales
            .get(channel)
            .and_then(|scale| Some((scale, axis_scale_word(scale)?)))
        {
            // Two numbers written as this axis's ends: they fix a linear, log
            // or symlog axis, and on any other kind they have no effect, which
            // is named as `xZero` is on the same axis. Where they do fix the
            // ends, `xZero` and `xNice` have no effect beside them.
            let ends_fixed = match written.axis(plot_axis(channel)) {
                reading @ DomainReading::Ends { key, lo, hi } => {
                    // Two numbers on a band of numbers are its two categories,
                    // which fix no ends for `xZero` or `xNice` to yield to.
                    if !written_domain_applies(reading, scale) {
                        out.push(ParseWarning::AxisAttributeOnWrongAxis {
                            attribute: (*key).to_string(),
                            plot: plot.to_string(),
                            axis: axis.to_string(),
                        });
                    }
                    // A log axis takes no ends through zero, which the draw leaves
                    // through the same judge: the axis runs over its rows.
                    let applies = written_ends_apply(scale);
                    let refused = applies
                        && matches!(scale, brightfield_render::scale::Scale::Log { .. })
                        && brightfield_render::scale::log_ends_refused(*lo);
                    if refused {
                        out.push(ParseWarning::AxisEndsThroughZeroOnLog {
                            attribute: (*key).to_string(),
                            value: format!("[{lo}, {hi}]"),
                            plot: plot.to_string(),
                        });
                    }
                    applies && !refused
                }
                DomainReading::Absent
                | DomainReading::Refused { .. }
                | DomainReading::Categories { .. } => false,
            };
            for (key, set, applies) in [
                (zero.0, zero.1, axis_ends_apply(scale)),
                (nice.0, nice.1, axis_ends_apply(scale)),
                (ticks.0, ticks.1, tick_count_applies(scale)),
                (format.0, format.1, tick_format_applies(scale)),
            ] {
                if !set {
                    continue;
                }
                if ends_fixed && matches!(key, "xZero" | "xNice" | "yZero" | "yNice") {
                    out.push(ParseWarning::AxisEndsOnFixedAxis {
                        attribute: key.to_string(),
                        plot: plot.to_string(),
                    });
                } else if !applies {
                    out.push(ParseWarning::AxisAttributeOnWrongAxis {
                        attribute: key.to_string(),
                        plot: plot.to_string(),
                        axis: axis.to_string(),
                    });
                }
            }
        }
    }
    if projected && grid_asked("grid") {
        out.push(ParseWarning::AxisAttributeUnderProjection {
            attribute: "grid".to_string(),
            plot: plot.to_string(),
        });
    }
    out
}

/// The `(ghost, subset)` mark indices of the first ghost/subset device this
/// spec's marks contain, `None` when there is no such pair.
///
/// **This is the device three of the generated tiles draw** —
/// [`crate::dashboard::histogram_tile`], [`crate::chart_kinds::point_map_tile`]
/// and the scatter's own tile: two adjacent marks over the SAME `from:`
/// source, the first with no `filterBy:` (the ghost, the whole table, does
/// not narrow) and the second `filterBy:`-bound to a selection (the subset,
/// what a brush leaves). The other generated tiles
/// (`crate::dashboard::time_bars_tile`, `crate::ranked_bars::RankedCategoryBars`)
/// use one mark and `highlight` instead, so a dashboard built from just
/// those tiles gets no row count from this seam. That shape is what this
/// reads back,
/// rather than re-deriving it from [`crate::dashboard::SELECTION`] by name: a
/// hand-authored spec can name its selection whatever it likes, and the
/// pairing the status band needs is structural, not nominal.
///
/// The FIRST such pair, because every tile a generated dashboard writes reads
/// the one opened table through the one shared crossfilter selection — a
/// brush on any tile narrows the same predicate, so any one tile's pair
/// answers for the whole document. A hand-authored spec with several
/// unrelated sources is not this card's scope; see the card for why one
/// figure is what the band owes.
pub(crate) fn ghost_subset_marks(spec: &Spec) -> Option<(usize, usize)> {
    let marks = collect_marks(spec);
    for i in 0..marks.len().checked_sub(1)? {
        let (
            Some(MarkData::From {
                source: ghost_source,
                filter_by: None,
                ..
            }),
            Some(MarkData::From {
                source: subset_source,
                filter_by: Some(_),
                ..
            }),
        ) = (&marks[i].data, &marks[i + 1].data)
        else {
            continue;
        };
        if ghost_source == subset_source {
            return Some((i, i + 1));
        }
    }
    None
}

/// **The mark index a surface that is not a plot reads the presenting step's
/// rows at** — the layer that carries `filterBy:`, resolved from the composed
/// spec rather than written down as a literal.
///
/// The subset mark of the first ghost/subset device `ghost_subset_marks`
/// finds, and mark `0` for a spec that declares no such device. A one-mark spec
/// therefore resolves to its only mark, and a hand-authored single layer bound
/// `filterBy:` resolves to itself — in both cases because there is no ghost to
/// pass over, not because `0` is a safe default.
///
/// # Why a literal was wrong, and why the obvious repair is also wrong
///
/// A generated tile writes its ghost first and its subset second — see
/// [`crate::chart_kinds::point_map_tile`] and the histogram and scatter tiles
/// beside it — so mark `0` of a generated dashboard is the hero's **ghost** —
/// `data: { from: opened }` and no `filterBy:`. A surface reading it
/// reads the whole table whatever anybody brushes, and that is what the rows
/// pane did: it listed 240 of 240 rows beside a status band saying 45 were
/// selected.
///
/// Moving to the subset mark is necessary and not sufficient, and this is the
/// half that is easy to miss. The generated selection is `select: crossfilter`,
/// under which every consumer drops the clause its own plot published, so the
/// hero's subset layer answers 240 under a brush **on the hero** — measured, at
/// the fixture in `tests/canvas_pane_group.rs`: after one interval on
/// `longitude` the sixteen marks count
/// `[240, 240, 240, 45, 240, 45, 240, 45, 240, 45, 240, 45, 240, 45, 240, 45]`,
/// and marks 0 and 1 are the hero's pair. So the mark index answers *which
/// materialisation*, and
/// [`RowsAudience`] answers *whose clause is
/// dropped*; a reader needs both and passes `Reader` for the second.
#[must_use]
pub fn presenting_rows_mark(spec: &Spec) -> usize {
    ghost_subset_marks(spec).map_or(0, |(_ghost, subset)| subset)
}

/// The mark a reader names the chart's table by, and that table's `data:`
/// name: the mark at [`presenting_rows_mark`] where it reads a source, and
/// otherwise the first mark that does.
///
/// A hand-written spec may draw its first layer from rows written on the
/// mark itself, an annotation rule say, and its later layers from a table.
/// That chart still reads the table, so the presenting mark's inline rows
/// pass it to the next mark rather than answer that there is none. `None`
/// when no mark reads a source.
#[must_use]
pub fn reads_source(spec: &Spec) -> Option<(usize, String)> {
    let marks = collect_marks(spec);
    let from = |at: usize| match marks.get(at)?.data.as_ref()? {
        MarkData::From { source, .. } => Some((at, source.clone())),
        MarkData::Inline(_) => None,
    };
    from(presenting_rows_mark(spec)).or_else(|| (0..marks.len()).find_map(from))
}

/// The status band's row count, read off `session` under its CURRENT
/// interaction state — the one query this seam owes, at the ghost/subset
/// device [`ghost_subset_marks`] finds.
///
/// Both figures ride [`brightfield_engine::Session::step_rows_count`], the
/// same `count(*)`-over-the-emitted-SQL seam the data grid sizes its scroll
/// range with: `count(*)` inside DuckDB, not a materialised batch counted on
/// this side — `computing_the_row_count_fetches_no_full_table_result` is the
/// test that holds that. The subset mark's own `filterBy:` is what makes its
/// count move under a brush — the SAME predicate the mark's own query is
/// filtered by, not a second compilation of it — and the ghost mark declares
/// no `filterBy:` at all, so its count is the table's total regardless of
/// what is currently held.
///
/// `None` when the spec has no such device, or when either count fails (the
/// mark's source has since vanished, say) — a band that cannot ask the engine
/// stays quiet rather than say something it did not check.
fn compute_row_count(session: &Session, spec: &Spec) -> Option<RowCount> {
    let (ghost, subset) = ghost_subset_marks(spec)?;
    let total = session.step_rows_count(ghost, RowsAudience::Reader).ok()?;
    let selected = session.step_rows_count(subset, RowsAudience::Reader).ok()?;
    Some(RowCount { selected, total })
}

/// The spec's slider-backed scalar params: every `input: slider` widget bound
/// `as: $param` whose param currently holds a number, with the widget's own
/// `min:`/`max:`/`step:` range. Read off the spec, never invented — a rail
/// slider over a range the spec did not declare would be a control whose ends
/// mean nothing.
fn param_controls(spec: &Spec) -> Vec<ParamControl> {
    use brightfield_spec::ast::{Component, Input, ParamNode, SpecValue, ValueOrParamRef};
    use brightfield_spec::vocab::InputKind;

    fn numeric(v: &SpecValue) -> Option<f64> {
        match v {
            SpecValue::Integer(i) => Some(*i as f64),
            SpecValue::Float(f) => Some(*f),
            _ => None,
        }
    }

    fn collect<'s>(component: &'s Component, out: &mut Vec<&'s Input>) {
        match component {
            Component::Input(input) => out.push(input),
            Component::Plot(node) => {
                for item in &node.items {
                    collect(item, out);
                }
            }
            Component::HConcat(node) | Component::VConcat(node) => {
                for item in &node.items {
                    collect(item, out);
                }
            }
            _ => {}
        }
    }

    let mut inputs = Vec::new();
    if let Some(root) = &spec.root {
        collect(root, &mut inputs);
    }

    let mut out = Vec::new();
    for input in inputs {
        if input.kind != InputKind::Slider {
            continue;
        }
        let Some(param) = &input.as_param else {
            continue;
        };
        let name = param.0.clone();
        let Some(ParamNode::Value(value)) = spec.params.get(&name) else {
            continue;
        };
        let Some(value) = numeric(value) else {
            continue;
        };
        let option = |key: &str| match input.options.get(key) {
            Some(ValueOrParamRef::Value(v)) => numeric(v),
            _ => None,
        };
        out.push(ParamControl {
            name,
            value,
            min: option("min").unwrap_or(0.0),
            max: option("max").unwrap_or(1.0),
            step: option("step"),
        });
    }
    out
}

/// The spec's interval sliders as the rail's control type.
///
/// A thin map over [`brightfield_spec::analysis::build_interval_sliders`],
/// which owns the walk and the acceptance rule. It used to own them here, and
/// the cost was that the spec layer could not see a slider's `column:` — so
/// the cross-filter column check, which is derived from plot channels, never
/// looked at it and a typo'd column reached the user as a chart that never
/// filtered. One collector, one rule, and both consumers read it.
///
/// The warnings for nodes that asked for a slider and will not get one are
/// raised by `analyse_spec` (they ride to the surface on the composition's
/// diagnostics), so the sink here is correct: this call re-walks for the
/// widgets, not for the diagnosis.
fn interval_controls(spec: &Spec) -> Vec<IntervalControl> {
    let mut sink = Vec::new();
    brightfield_spec::analysis::build_interval_sliders(spec, &mut sink)
        .into_iter()
        .map(|s| IntervalControl {
            selection: s.selection,
            column: s.column,
            contributor: s.path,
            label: s.label,
            min: s.min,
            max: s.max,
            step: s.step,
            value: s.value,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::SqlPredicate;
    use brightfield_spec::analysis::ComponentPath;

    const SPEC: &str = r#"
params:
  brush:
    select: intersect
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
    - { x: 3, y: 30 }
    - { x: 4, y: 40 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;

    #[test]
    fn live_dashboard_holds_session_and_re_queries_on_interaction() {
        // The seam at the presentation layer: the session is held across frames
        // and a brush resolves to a pushed predicate + a re-composite, rather
        // than the one-shot compose_spec path that drops the session.
        let mut dash = LiveDashboard::load_str(SPEC, None).expect("load");
        let first = dash.present().expect("first paint");
        assert!(first.width > 0 && first.height > 0, "first paint has area");
        assert_eq!(dash.coordinator().generation(), 0);

        let after = dash
            .apply(Interaction::Select {
                name: "brush".to_string(),
                contributor: ComponentPath("root/plot[99]".to_string()),
                predicate: SqlPredicate::Expr("x > 2".to_string()),
            })
            .expect("re-paint after brush");
        assert!(after.width > 0 && after.height > 0, "re-paint has area");
        assert_eq!(
            dash.coordinator().generation(),
            1,
            "the interaction advanced the materialisation generation"
        );

        // The re-composite drew from a DuckDB-filtered batch: 2 rows kept, and
        // no Rust-side path filtered a materialised batch.
        let rows: usize = dash
            .coordinator()
            .chart_rows(0)
            .expect("chart rows")
            .iter()
            .map(RecordBatch::num_rows)
            .sum();
        assert_eq!(rows, 2, "brush kept x in {{3,4}} via a pushed predicate");
    }

    /// The same seam, driven with the STRUCTURED clause the chart gestures
    /// prefer: a `Predicate::Interval` keeps exactly the rows its hand-written
    /// string form would — the variants render byte-identical SQL — while the
    /// column and bounds stay machine-readable end to end.
    #[test]
    fn a_structured_interval_selects_the_same_rows_as_its_string_form() {
        use brightfield_sql::ir::ScalarValue;
        let mut dash = LiveDashboard::load_str(SPEC, None).expect("load");
        let _ = dash.present().expect("first paint");

        let interval = SqlPredicate::Interval {
            column: "x".to_string(),
            lo: ScalarValue::Float(2.0),
            hi: ScalarValue::Float(3.0),
            meta: None,
        };
        assert_eq!(
            interval.to_string(),
            "(x >= 2 AND x <= 3)",
            "the structured clause renders exactly the string form"
        );
        let after = dash
            .apply(Interaction::Select {
                name: "brush".to_string(),
                contributor: ComponentPath("root/plot[99]".to_string()),
                predicate: interval,
            })
            .expect("re-paint after structured brush");
        assert!(after.width > 0 && after.height > 0);
        let rows: usize = dash
            .coordinator()
            .chart_rows(0)
            .expect("chart rows")
            .iter()
            .map(RecordBatch::num_rows)
            .sum();
        assert_eq!(rows, 2, "the interval kept x in {{2,3}} in DuckDB");
    }

    /// A live-queried dashboard makes no currency claim — its queries ran for
    /// this very composition, so there is no materialised run output whose
    /// staleness could be misrepresented, and no banner is owed.
    #[test]
    fn a_live_queried_preview_makes_no_run_state_claim() {
        let mut dash = LiveDashboard::load_str(SPEC, None).expect("load");
        let composed = dash.present().expect("paint");
        assert_eq!(composed.run_state, None);
        assert_eq!(composed.run_state_line(), None);
        assert_eq!(Composed::empty().run_state, None, "empty claims nothing");
    }

    /// A preview annotated with run output's state renders that state's own
    /// words: a stale annotation can never produce the fresh line, and a
    /// never-run annotation is not the fresh line either — the preview
    /// surface cannot show materialised data as though it were current.
    #[test]
    fn an_annotated_preview_is_labelled_not_merely_rendered() {
        let stale = Composed::empty().with_run_state(RunState::StaleUpstream);
        let line = stale.run_state_line().expect("an annotated preview labels");
        assert!(line.contains("stale"), "the stale line says stale: {line}");
        assert!(
            !stale.run_state.expect("annotated").is_current(),
            "a stale preview may never claim current"
        );

        let fresh_line = Composed::empty()
            .with_run_state(RunState::Fresh)
            .run_state_line()
            .expect("labelled");
        let never_line = Composed::empty()
            .with_run_state(RunState::NeverRun)
            .run_state_line()
            .expect("labelled");
        assert_ne!(line, fresh_line, "stale and fresh are different words");
        assert_ne!(
            never_line, fresh_line,
            "never-run is visibly distinct from fresh"
        );
    }

    // --- Drawing every materialised chunk (the row-per-mark fix) -----------

    /// A one-mark dot spec whose inline data is irrelevant — these tests feed
    /// the execution results directly, so `compose_from_results` never queries.
    const DOT_SPEC: &str = r#"
data:
  t:
    - { x: 0, y: 0 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: y
"#;

    fn xy_batch(xs: Vec<f64>, ys: Vec<f64>) -> RecordBatch {
        use arrow::array::Float64Array;
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        let schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Float64, false),
        ]));
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Float64Array::from(xs)),
                Arc::new(Float64Array::from(ys)),
            ],
        )
        .unwrap()
    }

    /// Two chunks that, between them, span more than one DuckDB vector
    /// (>2048 rows). The FIRST chunk already carries the domain endpoints (0
    /// and 100 on both axes), so the inferred scales — and therefore the grid
    /// and axis ink — are byte-identical whether the composite sees only the
    /// first chunk or both. That pins every non-mark path constant, so a
    /// path-count DIFFERENCE between the two composites is exactly the extra
    /// dots drawn.
    fn two_chunk_dot_results(
        first_rows: usize,
        second_rows: usize,
    ) -> (Vec<Result<Vec<RecordBatch>, EngineError>>, usize) {
        let first_x: Vec<f64> = (0..first_rows).map(|i| (i % 101) as f64).collect();
        let first_y: Vec<f64> = (0..first_rows).map(|i| (i % 101) as f64).collect();
        let first = xy_batch(first_x, first_y);
        // Second chunk stays strictly inside [0, 100] so it cannot widen the
        // domain — every value is the midpoint.
        let second = xy_batch(vec![50.0; second_rows], vec![50.0; second_rows]);
        let total = first_rows + second_rows;
        (vec![Ok(vec![first, second])], total)
    }

    /// A row-per-mark chart over more than one ~2048-row chunk draws EVERY
    /// materialised row, not just the first chunk. Proven two ways: the whole
    /// materialisation composites to strictly more mark ink than the first
    /// chunk alone, by exactly the dropped-row count; and chunking is
    /// invisible — one 3052-row batch draws identically to 2000 + 1052.
    #[test]
    fn a_chart_over_2048_rows_draws_every_materialised_row() {
        use brightfield_render::mark::count_scene_paths;
        let spec = parse_spec(DOT_SPEC, Format::Yaml).expect("parse").spec;

        let first_rows = 2000;
        let second_rows = 1052;
        let materialised = first_rows + second_rows;
        assert!(
            materialised > 2048,
            "the fixture must exceed one DuckDB vector"
        );

        // The whole materialisation vs the first chunk only (what the old code
        // drew). Domains are pinned equal, so the frame ink is identical and
        // the path-count delta is purely the extra dots.
        let (full_results, total) = two_chunk_dot_results(first_rows, second_rows);
        assert_eq!(total, materialised);
        let full = compose_from_results(
            &spec,
            full_results,
            &[],
            &ViewExtents::new(),
            &[],
            &mut PlotPins::new(),
            &mut None,
            Rect::zero(),
            Mode::Light,
            None,
        )
        .expect("compose full");

        let first_only: Vec<Result<Vec<RecordBatch>, EngineError>> = vec![Ok(vec![xy_batch(
            (0..first_rows).map(|i| (i % 101) as f64).collect(),
            (0..first_rows).map(|i| (i % 101) as f64).collect(),
        )])];
        let first = compose_from_results(
            &spec,
            first_only,
            &[],
            &ViewExtents::new(),
            &[],
            &mut PlotPins::new(),
            &mut None,
            Rect::zero(),
            Mode::Light,
            None,
        )
        .expect("compose first");

        let drawn_delta = count_scene_paths(&full.scene) - count_scene_paths(&first.scene);
        assert_eq!(
            drawn_delta, second_rows,
            "the composite drew exactly the rows the first-chunk cap used to drop"
        );

        // Chunking is invisible: one batch of all rows draws the same as two.
        let single: Vec<Result<Vec<RecordBatch>, EngineError>> = vec![Ok(vec![xy_batch(
            (0..materialised).map(|i| (i % 101) as f64).collect(),
            (0..materialised).map(|i| (i % 101) as f64).collect(),
        )])];
        let single = compose_from_results(
            &spec,
            single,
            &[],
            &ViewExtents::new(),
            &[],
            &mut PlotPins::new(),
            &mut None,
            Rect::zero(),
            Mode::Light,
            None,
        )
        .expect("compose single");
        assert_eq!(
            count_scene_paths(&full.scene),
            count_scene_paths(&single.scene),
            "a chart draws the same whether its rows arrive in one chunk or many"
        );
    }

    /// Hitting a real assembly limit — a mark's chunks whose schemas disagree —
    /// fails the compose loudly, by NAME, naming the mark, instead of silently
    /// drawing only the first chunk.
    #[test]
    fn an_unassemblable_mark_fails_loudly_by_name() {
        use arrow::array::{Float64Array, Int64Array};
        use arrow::datatypes::{DataType, Field, Schema};
        use std::sync::Arc;
        let parsed = parse_spec(DOT_SPEC, Format::Yaml).expect("parse");
        let spec = parsed.spec;

        let int_schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Int64, false),
            Field::new("y", DataType::Int64, false),
        ]));
        let a = RecordBatch::try_new(
            int_schema,
            vec![
                Arc::new(Int64Array::from(vec![1_i64, 2])),
                Arc::new(Int64Array::from(vec![1_i64, 2])),
            ],
        )
        .unwrap();
        // Same column names, a different x type — the chunks cannot concatenate.
        let drift_schema = Arc::new(Schema::new(vec![
            Field::new("x", DataType::Float64, false),
            Field::new("y", DataType::Int64, false),
        ]));
        let b = RecordBatch::try_new(
            drift_schema,
            vec![
                Arc::new(Float64Array::from(vec![3.0_f64])),
                Arc::new(Int64Array::from(vec![3_i64])),
            ],
        )
        .unwrap();

        let results: Vec<Result<Vec<RecordBatch>, EngineError>> = vec![Ok(vec![a, b])];
        // `.err()` rather than `.expect_err()` — `Composed` is deliberately not
        // `Debug` (it holds a Vello scene), so we inspect the error side directly.
        let err = compose_from_results(
            &spec,
            results,
            &[],
            &ViewExtents::new(),
            &[],
            &mut PlotPins::new(),
            &mut None,
            Rect::zero(),
            Mode::Light,
            None,
        )
        .err()
        .expect("must fail loudly");
        assert!(err.contains("mark 0"), "the failure names the mark: {err}");
        assert!(
            err.contains("batch-assembly limit"),
            "the failure names the limit: {err}"
        );
    }

    // -----------------------------------------------------------------
    // The status band's row count — the ghost/subset device
    // -----------------------------------------------------------------

    /// A minimal ghost/subset device over ten known rows: mark 0 the ghost
    /// (`data: { from: t }`, no `filterBy:`), mark 1 the subset
    /// (`filterBy: $sel`) — the shape `dashboard::histogram_tile` and
    /// `chart_kinds::point_map_tile` write, over a table small enough to
    /// hand-count.
    const ROW_COUNT_DEVICE: &str = r#"
params:
  sel:
    select: intersect
data:
  t:
    - { x: 1 }
    - { x: 2 }
    - { x: 3 }
    - { x: 4 }
    - { x: 5 }
    - { x: 6 }
    - { x: 7 }
    - { x: 8 }
    - { x: 9 }
    - { x: 10 }
plot:
  - mark: dot
    data: { from: t }
    x: x
    y: x
  - mark: dot
    data: { from: t, filterBy: $sel }
    x: x
    y: x
"#;

    /// [`ghost_subset_marks`] finds the pair by SHAPE — no `filterBy:` beside
    /// a `filterBy:` over the same source, adjacent in mark order — not by
    /// the selection's name, so a spec naming its selection whatever it
    /// likes still earns a row count.
    #[test]
    fn ghost_subset_marks_finds_the_pair_by_shape_not_by_name() {
        let spec = parse_spec(ROW_COUNT_DEVICE, Format::Yaml)
            .expect("parse")
            .spec;
        assert_eq!(ghost_subset_marks(&spec), Some((0, 1)));
    }

    /// A spec with one layer and no `filterBy:` anywhere has no predicate
    /// seam for the band to read a count off — `None`, not a guess.
    #[test]
    fn a_spec_with_no_filter_by_mark_has_no_row_count_device() {
        let spec = parse_spec(DOT_SPEC, Format::Yaml).expect("parse").spec;
        assert_eq!(ghost_subset_marks(&spec), None);
    }

    /// AC1: a freshly opened document with a ghost/subset device reads its
    /// row count straight off the engine — selected equal to total, because
    /// nobody has brushed yet, over a fixture with no file metadata at all
    /// (the rows are inline literals) to prove the number cannot have come
    /// from one.
    #[test]
    fn a_freshly_opened_document_reads_selected_equal_to_total() {
        let mut dash = LiveDashboard::load_str(ROW_COUNT_DEVICE, None).expect("load");
        let composed = dash.present().expect("first paint");
        assert_eq!(
            composed.rows,
            Some(RowCount {
                selected: 10,
                total: 10
            }),
            "ten inline rows, nobody has brushed"
        );
    }

    /// AC2: a brush moves the selected figure to exactly the compiled
    /// predicate's `COUNT(*)` and leaves the total where it was — proof that
    /// the total is the table's own count, not re-derived under the brush.
    #[test]
    fn a_brush_moves_selected_to_the_compiled_predicates_count_and_leaves_total() {
        let mut dash = LiveDashboard::load_str(ROW_COUNT_DEVICE, None).expect("load");
        let _ = dash.present().expect("first paint");

        let after = dash
            .apply(Interaction::Select {
                name: "sel".to_string(),
                contributor: ComponentPath("root/plot[99]".to_string()),
                predicate: SqlPredicate::Expr("x > 5".to_string()),
            })
            .expect("re-paint after brush");
        assert_eq!(
            after.rows,
            Some(RowCount {
                selected: 5,
                total: 10
            }),
            "x > 5 admits {{6,7,8,9,10}} — five of the table's ten rows — and \
             the total must not move under a brush that never touches it"
        );
    }

    /// The same device under `select: crossfilter`, brushed from **its own
    /// plot** — the shape every generated dashboard writes, and the one the
    /// `intersect` fixture above cannot see.
    ///
    /// Under crossfilter a consumer drops the clause its own plot published, so
    /// asking the subset layer as the plot answers ten under this brush: the
    /// figure a status band would report is `10 of 10 rows` beside a chart in
    /// which everything outside the brush has gone grey. That was live until
    /// this round. `compute_row_count` asks as a [`RowsAudience::Reader`] — no
    /// plot, so no contribution of its own to drop — and the first assertion
    /// here holds the fixture's self-exclusion so this cannot go green by the
    /// selection quietly ceasing to be a crossfilter.
    #[test]
    fn a_crossfilter_brush_from_the_plot_itself_still_moves_the_selected_figure() {
        let src = ROW_COUNT_DEVICE.replace("select: intersect", "select: crossfilter");
        let mut dash = LiveDashboard::load_str(&src, None).expect("load");
        let composed = dash.present().expect("first paint");
        let plot = ComponentPath(composed.plots[0].path.clone());

        let after = dash
            .apply(Interaction::Select {
                name: "sel".to_string(),
                contributor: plot,
                predicate: SqlPredicate::Expr("x > 5".to_string()),
            })
            .expect("re-paint after brush");

        let spec = parse_spec(&src, Format::Yaml).expect("parse").spec;
        let (_, subset) = ghost_subset_marks(&spec).expect("the device");
        assert_eq!(
            dash.coordinator()
                .session()
                .step_rows_count(subset, RowsAudience::Plot)
                .expect("subset as the plot"),
            10,
            "the subset layer asked as its own plot must still drop this \
             plot's clause, or the fixture is no longer a crossfilter and \
             nothing below is a claim about one"
        );
        assert_eq!(
            after.rows,
            Some(RowCount {
                selected: 5,
                total: 10
            }),
            "the band reports the selection's own count — reading the subset \
             layer as its plot would report ten of ten under this brush"
        );
    }

    /// AC3: the count is issued to the engine and not computed from a batch
    /// this side already fetched. `Session::duckdb_execute_count` advances on
    /// the cached mark-execution path (`execute_mark`/`execute_emitted`) and
    /// not on the raw query path `step_rows_count` rides (see its own doc),
    /// so reading the row count off a session that has executed no mark yet
    /// leaves that counter at zero — which this test asserts directly, at the
    /// crosswalk's own magnitude (207,099 rows, `crosswalk_chart.rs`'s
    /// `CROSSWALK_ROWS`), where a client-side count would mean fetching and
    /// counting that many rows rather than asking DuckDB for one number.
    #[test]
    fn computing_the_row_count_fetches_no_full_table_result() {
        let spec_src = "params:\n  sel:\n    select: intersect\ndata:\n  t:\n    query: \
             \"SELECT i AS x FROM range(207099) t(i)\"\nplot:\n  - mark: dot\n    \
             data: { from: t }\n    x: x\n    y: x\n  - mark: dot\n    data: \
             { from: t, filterBy: $sel }\n    x: x\n    y: x\n";
        let parsed = parse_spec(spec_src, Format::Yaml).expect("parse").spec;
        let analysis = analyse_spec(&parsed).expect("analyse");
        let session = Engine::new()
            .load_spec(parsed.clone(), analysis, None)
            .expect("load")
            .session;
        assert_eq!(session.duckdb_execute_count(), 0, "nothing executed yet");

        let rows = compute_row_count(&session, &parsed).expect("device found");
        assert_eq!(rows.total, 207_099);
        assert_eq!(rows.selected, 207_099, "nothing brushed yet");
        assert_eq!(
            session.duckdb_execute_count(),
            0,
            "the row count must ride the raw count(*) path — a materialised \
             fetch of any of the 207,099 rows would show up here"
        );
    }

    #[test]
    fn stacked_path_helpers_preserve_nested_suffixes() {
        for (stacked, canonical) in [
            ("root/vconcat[0]", "root/hconcat[0]/vconcat[0]"),
            (
                "root/vconcat[0]/vconcat[0]",
                "root/hconcat[0]/vconcat[0]/vconcat[0]",
            ),
            ("root/vconcat[1]", "root/hconcat[2]/vconcat[0]"),
            (
                "root/vconcat[2]/vconcat[0]",
                "root/hconcat[2]/vconcat[1]/vconcat[0]",
            ),
            (
                "root/vconcat[12]/vconcat[0]/legend[0]",
                "root/hconcat[2]/vconcat[11]/vconcat[0]/legend[0]",
            ),
        ] {
            assert_eq!(canonical_path_for_stacked(stacked), canonical);
            assert_eq!(stacked_path_for_canonical(canonical), stacked);
        }

        for unchanged in [
            "root",
            "root/vconcat[0]extra",
            "root/hconcat[0]/vconcat[0]extra",
            "root/hconcat[2]/vconcat[1]extra",
            "root/hconcat[1]/vconcat[0]",
            "root/vconcat[bad]/vconcat[0]",
        ] {
            assert_eq!(canonical_path_for_stacked(unchanged), unchanged);
            assert_eq!(stacked_path_for_canonical(unchanged), unchanged);
        }

        let vconcat_spec = "\
data:
  t:
    - { a: 1, b: 10 }
    - { a: 2, b: 20 }
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
  - plot:
      - mark: dot
        data: { from: t }
        x: b
        y: a
";
        let mut dash = LiveDashboard::load_str(vconcat_spec, None).expect("vconcat loads");
        assert!(!dash.is_column_stacked());
        assert!(dash.set_column_stack(false).is_none());
        assert!(dash.set_column_stack(true).is_none());
    }

    #[test]
    fn reload_str_resets_column_stacked_flag() {
        let hconcat_spec = "\
data:
  t:
    - { a: 1, b: 10 }
    - { a: 2, b: 20 }
hconcat:
  - vconcat:
      - plot:
          - mark: dot
            data: { from: t }
            x: a
            y: b
        width: 500
        height: 300
      - vspace: 10
  - hspace: 10
  - vconcat:
      - plot:
          - mark: dot
            data: { from: t }
            x: b
            y: a
        width: 300
        height: 180
";
        let mut dash = LiveDashboard::load_str(hconcat_spec, None).expect("hconcat loads");
        assert!(!dash.is_column_stacked());
        assert!(dash.set_column_stack(true).is_some());
        assert!(dash.is_column_stacked());

        dash.reload_str(hconcat_spec).expect("reload succeeds");
        assert!(!dash.is_column_stacked());
    }

    #[test]
    fn apply_grid_scales_skips_unchanged_repaints_and_reload_str_clears_saved() {
        let spec = "\
data:
  t:
    - { a: 1, b: 10 }
    - { a: 100, b: 20 }
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
";
        let mut dash = LiveDashboard::load_str(spec, None).expect("spec loads");
        let path = dash.present().expect("presents").plots[0].path.clone();

        let mut linear = BTreeMap::new();
        linear.insert(
            (path.clone(), "xScale".to_owned()),
            GridAttrTarget::Scale(ScaleType::Linear),
        );
        assert!(
            !dash.apply_grid_scales(&linear),
            "default linear scale matches un-overridden plot"
        );
        assert!(dash.grid_scale_saved.is_empty());

        let mut log = BTreeMap::new();
        log.insert(
            (path.clone(), "xScale".to_owned()),
            GridAttrTarget::Scale(ScaleType::Log),
        );
        assert!(dash.apply_grid_scales(&log));
        assert_eq!(dash.grid_scale_saved.len(), 1);
        assert!(
            !dash.apply_grid_scales(&log),
            "repeating the active override is a no-op"
        );
        assert_eq!(dash.grid_scale_saved.len(), 1);

        assert!(dash.apply_grid_scales(&linear));
        assert!(dash.grid_scale_saved.is_empty());

        assert!(dash.apply_grid_scales(&log));
        assert_eq!(dash.grid_scale_saved.len(), 1);
        dash.reload_str(spec).expect("reload succeeds");
        assert!(dash.grid_scale_saved.is_empty());
    }
}
