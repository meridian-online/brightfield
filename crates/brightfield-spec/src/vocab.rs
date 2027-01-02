//! Registry-backed vocabulary for the Mosaic 0.24.x spec (Option Z).
//!
//! Every mark, interactor, input, and component name a Mosaic spec may use
//! is enumerated here. Each variant carries an implementation status —
//! `Implemented | Planned | Unimplemented` — so the preflight `SupportReport`
//! can walk a parsed AST and report which specs exercise
//! vocabulary brightfield does not yet render without having to second-guess.
//!
//! A name that is not present in the registry at all is a hard
//! `ParseError::UnknownName`; a name that is present but not marked
//! `Implemented` is a `ParseWarning::Unimplemented` + AST stub.

use std::fmt;

/// Implementation status of a vocabulary entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplStatus {
    /// brightfield renders this fully.
    Implemented,
    /// brightfield intends to render this; the card is in flight or queued.
    Planned,
    /// brightfield does not yet render this. Parsing stubs the node.
    Unimplemented,
}

impl fmt::Display for ImplStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Implemented => "implemented",
            Self::Planned => "planned",
            Self::Unimplemented => "unimplemented",
        })
    }
}

/// Helper macro: declare an exhaustive enum of vocabulary names keyed by
/// their wire representation, with a pair of `name()` / `from_wire()` helpers
/// and a `status()` method returning `ImplStatus`.
macro_rules! vocab_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$vmeta:meta])*
                $variant:ident => ($wire:literal, $status:ident)
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        $vis enum $name {
            $(
                $(#[$vmeta])*
                $variant,
            )+
        }

        impl $name {
            /// Canonical wire representation (as it appears in YAML/JSON).
            #[must_use]
            pub fn wire_name(self) -> &'static str {
                match self {
                    $( Self::$variant => $wire, )+
                }
            }

            /// Look up by wire representation. Returns `None` for names not in
            /// the registry — the parser promotes that to
            /// `ParseError::UnknownName`.
            #[must_use]
            pub fn from_wire(wire: &str) -> Option<Self> {
                match wire {
                    $( $wire => Some(Self::$variant), )+
                    _ => None,
                }
            }

            /// Implementation status of this entry.
            #[must_use]
            pub fn status(self) -> ImplStatus {
                match self {
                    $( Self::$variant => ImplStatus::$status, )+
                }
            }

            /// All variants, in declaration order.
            #[must_use]
            pub fn all() -> &'static [Self] {
                &[ $( Self::$variant, )+ ]
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.wire_name())
            }
        }
    };
}

vocab_enum! {
    /// Known mark kinds from Mosaic 0.24.x. Staying true to the spec, every
    /// variant is declared Unimplemented until a downstream card wires up a
    /// renderer for it.
    pub enum MarkKind {
        // Area / bar / column
        Area => ("area", Implemented),
        AreaY => ("areaY", Implemented),
        AreaX => ("areaX", Implemented),
        BarY => ("barY", Implemented),
        BarX => ("barX", Implemented),
        // Cells
        // `cell` bands both axes; `cellX` and `cellY` band their named axis
        // and span the plot along the omitted one. A numeric `fill` maps
        // through a sequential ramp, a Utf8 `fill` keeps the categorical
        // colour path, and an aggregate `fill` (`count`, `avg`, ...) is
        // grouped by `CellLowerer`.
        Cell => ("cell", Implemented),
        CellX => ("cellX", Implemented),
        CellY => ("cellY", Implemented),
        // Dots / circles
        Dot => ("dot", Implemented),
        DotX => ("dotX", Implemented),
        DotY => ("dotY", Implemented),
        Circle => ("circle", Implemented),
        Hexagon => ("hexagon", Implemented),
        // Lines
        Line => ("line", Implemented),
        LineX => ("lineX", Implemented),
        LineY => ("lineY", Implemented),
        // Rectangles
        // rect/rectX/rectY wired end-to-end (2026-07-03): RectRenderer
        // draws rectangles from explicit x1/x2 × y1/y2 extents (bare `rect`), or a
        // ranged edge + zero-baselined value (rectX/rectY numeric-edged bars).
        Rect => ("rect", Implemented),
        RectX => ("rectX", Implemented),
        RectY => ("rectY", Implemented),
        // Rules / ticks
        Rule => ("rule", Unimplemented),
        RuleX => ("ruleX", Implemented),
        RuleY => ("ruleY", Implemented),
        TickX => ("tickX", Implemented),
        TickY => ("tickY", Implemented),
        // Text
        Text => ("text", Implemented),
        TextX => ("textX", Implemented),
        TextY => ("textY", Implemented),
        // Links / vectors / arrows
        Link => ("link", Implemented),
        Vector => ("vector", Implemented),
        VectorX => ("vectorX", Implemented),
        VectorY => ("vectorY", Implemented),
        Spike => ("spike", Implemented),
        Arrow => ("arrow", Implemented),
        // Density / heatmap / contour / raster
        Density => ("density", Implemented),
        DensityX => ("densityX", Implemented),
        DensityY => ("densityY", Implemented),
        DenseLine => ("denseLine", Implemented),
        // heatmap/contour wired end-to-end (density marks,
        // 2026-07-06): both ride the 2D density lowerer's binned grid —
        // heatmap ramps the KDE-smoothed field per cell, contour traces
        // marching-squares iso-lines over it (thresholds = iso-level count,
        // shielded from the SQL bin count at lowerer registration).
        Heatmap => ("heatmap", Implemented),
        Contour => ("contour", Implemented),
        // Binned 2D count heatmap — filled cells coloured (by alpha) per bin
        // count, reusing the 2D density binning. (mark breadth)
        Raster => ("raster", Implemented),
        RasterTile => ("rasterTile", Implemented),
        // Hex — hexbin (pixel-space cube-round binning, self-aggregating fill)
        // and hexgrid (decorative dataless mesh) wired end-to-end in the
        // hexbin follow-up.
        Hexbin => ("hexbin", Implemented),
        Hexgrid => ("hexgrid", Implemented),
        // Waffle
        WaffleX => ("waffleX", Implemented),
        WaffleY => ("waffleY", Implemented),
        // Regression / error
        RegressionY => ("regressionY", Implemented),
        RegressionX => ("regressionX", Implemented),
        ErrorbarX => ("errorbarX", Implemented),
        ErrorbarY => ("errorbarY", Implemented),
        // Frame / axis / grid
        Frame => ("frame", Implemented),
        AxisX => ("axisX", Implemented),
        AxisY => ("axisY", Implemented),
        AxisFx => ("axisFx", Implemented),
        AxisFy => ("axisFy", Implemented),
        GridX => ("gridX", Implemented),
        GridY => ("gridY", Implemented),
        GridFx => ("gridFx", Implemented),
        GridFy => ("gridFy", Implemented),
        // Geo — projected GeoJSON basemap / choropleth (last mark).
        // GeoLowerer (near-clone of SimpleLowerer + ST_AsGeoJSON on a spatial
        // geometry column) feeds a render-side GeoRenderer that projects each
        // vertex client-side (equirectangular / US-tuned Albers) and draws one
        // BezPath per feature. Sphere and graticule are drawn from the plot's
        // projection alone.
        Geo => ("geo", Implemented),
        Sphere => ("sphere", Implemented),
        Graticule => ("graticule", Implemented),
        // Drawn from a triangulation of the mark's points.
        Voronoi => ("voronoi", Implemented),
        VoronoiMesh => ("voronoiMesh", Implemented),
        DelaunayMesh => ("delaunayMesh", Implemented),
        DelaunayLink => ("delaunayLink", Implemented),
        Hull => ("hull", Implemented),
        // Image
        Image => ("image", Implemented),
    }
}

impl MarkKind {
    /// Whether this mark kind computes a **positional** `bin` + `count` pair —
    /// `x: {bin: col}` with `y: {count:}` and its transpose.
    ///
    /// The one list the lift consults, so a spec cannot parse as binned and
    /// then lower as `SELECT *`: the parser lifts the pair only for a kind
    /// named here, and `brightfield-sql` registers `RectLowerer` for both.
    ///
    /// **Plain `rect` is deliberately absent.** `RectLowerer` is *registered*
    /// for it too — every kind needs a lowerer, and it delegates to
    /// `SimpleLowerer` when there is no positional bin — but it must not lift:
    /// the renderer's `RectKind::Xy` needs **both** `x1`/`x2` and `y1`/`y2`,
    /// while a bin+count binds one interval pair only, so the mark returns
    /// before drawing. Listing `Rect` here silenced its uncomputed-transform
    /// diagnostic and put nothing on the page in its place.
    ///
    /// So a kind belongs here only once something downstream **draws** what it
    /// produces. Quieting the diagnostic is the easy half.
    #[must_use]
    pub fn bins_positionally(self) -> bool {
        matches!(self, Self::RectX | Self::RectY)
    }

    /// Whether this kind draws a summary of its rows (a density, a grid of
    /// counts, a fitted line) or reads none (a globe's outline and its lines),
    /// and so nothing that stands for one of them. A
    /// click or a region has no element of it to pick.
    #[must_use]
    pub fn draws_a_summary(self) -> bool {
        matches!(
            self,
            Self::Density
                | Self::DensityX
                | Self::DensityY
                | Self::DenseLine
                | Self::Heatmap
                | Self::Contour
                | Self::Raster
                | Self::Hexbin
                | Self::Hexgrid
                | Self::RegressionX
                | Self::RegressionY
                | Self::RasterTile
                | Self::Frame
                | Self::AxisX
                | Self::AxisY
                | Self::AxisFx
                | Self::AxisFy
                | Self::GridX
                | Self::GridY
                | Self::GridFx
                | Self::GridFy
                | Self::Sphere
                | Self::Graticule
        )
    }

    /// The channels a mark of this kind draws as bands of categories: a bar's
    /// band axis, a tick's band axis and a cell's axes, by wire name.
    ///
    /// Observable Plot puts these channels on a band scale whatever the column
    /// holds, so a number column there (a month, an hour) reads as categories
    /// in ascending order. The render crate's scale inference bands them, and a
    /// plot's `xScale: band` on one of them is a scale this build draws.
    #[must_use]
    pub fn band_channels(self) -> &'static [&'static str] {
        match self {
            Self::BarY | Self::WaffleY | Self::TickY | Self::ErrorbarY => &["x"],
            Self::BarX | Self::WaffleX | Self::TickX | Self::ErrorbarX => &["y"],
            Self::Cell | Self::CellX | Self::CellY => &["x", "y"],
            _ => &[],
        }
    }

    /// The `(value, band)` positional channel pair this mark aggregates over,
    /// or `None` for a kind that has no band axis.
    ///
    /// A `barX` draws horizontal bars: the length is on `x` and the category
    /// runs down `y`, so `x: {sum: gold}` with `y: nationality` is one bar per
    /// nationality whose length is that nationality's total. `barY` is the
    /// transpose. The orientation comes from the KIND rather than from which
    /// channel happens to carry the map, so `mark: barX, x: nationality,
    /// y: {sum: gold}` — an aggregate on the band axis — is refused rather
    /// than silently drawn sideways.
    ///
    /// The same contract as [`Self::bins_positionally`]: this is the one list
    /// the lift consults, and `brightfield-sql` registers `BarLowerer` for
    /// exactly these kinds, so a spec cannot parse as aggregating and then
    /// lower as `SELECT *`. **A kind belongs here only once something
    /// downstream draws what it produces** — quieting the
    /// uncomputed-transform diagnostic is the easy half, and on its own it
    /// trades a true report for a blank frame.
    #[must_use]
    pub fn band_aggregate_axes(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::BarX | Self::WaffleX => Some(("x", "y")),
            Self::BarY | Self::WaffleY => Some(("y", "x")),
            _ => None,
        }
    }

    /// The `(value, group)` positional channel pairs this mark draws a summary
    /// over, or none for a kind that draws no summary on an axis.
    ///
    /// `y: {avg: wind}` with `x: weather` is one shape a weather, drawn at that
    /// weather's average, as Mosaic groups a mark by its other plain channels.
    /// A bar summarises along its length alone
    /// ([`Self::band_aggregate_axes`]), and so do the marks that name an
    /// orientation. A `line` joins its points in x order, so it summarises y alone,
    /// and `lineX` is the line to summarise x on; a `dot` and a `text` take either.
    ///
    /// The parser's lift and `brightfield-sql`'s lowerers both read this list,
    /// so a kind here is one whose rows are grouped before it is drawn.
    #[must_use]
    pub fn summary_axes(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::BarY | Self::WaffleY | Self::Line | Self::LineY | Self::Area | Self::AreaY => {
                &[("y", "x")]
            }
            Self::BarX | Self::WaffleX | Self::LineX | Self::AreaX => &[("x", "y")],
            Self::Dot | Self::Circle | Self::Text => &[("y", "x"), ("x", "y")],
            Self::DotX | Self::TextX => &[("x", "y")],
            Self::DotY | Self::TextY => &[("y", "x")],
            _ => &[],
        }
    }

    /// Whether a mark of this kind places its geometry through the plot's map
    /// projection when the plot names one.
    ///
    /// `dot` reads its `x` and `y` as a longitude and a latitude and places each
    /// point at `Projection::project` of them, and so do the vectors, the
    /// hexagon, the picture and the marks drawn from a triangulation; `geo` projects every
    /// vertex of every ring; `sphere` and `graticule` are drawn from the
    /// projection alone.
    ///
    /// **A kind that is NOT here does not silently draw beside them.** A plot
    /// that names a projection has axes in the projection's planar units, and a
    /// mark drawing raw degrees against those axes is a picture in a second
    /// coordinate system laid over the first. Such a mark is not drawn — held by
    /// `a_mark_that_cannot_project_contributes_no_geometry` (brightfield-render)
    /// — and the author is told by
    /// [`ParseWarning::MarkCannotProject`](crate::parse::ParseWarning::MarkCannotProject),
    /// which `a_mark_that_cannot_project_is_named_rather_than_drawn` holds. The
    /// same contract as [`Self::bins_positionally`]: a kind belongs here once a
    /// renderer projects what it produces, and not before.
    #[must_use]
    pub fn draws_through_a_projection(self) -> bool {
        matches!(
            self,
            Self::Dot
                | Self::DotX
                | Self::DotY
                | Self::Circle
                | Self::Geo
                | Self::Hexagon
                | Self::Image
                | Self::Vector
                | Self::VectorX
                | Self::VectorY
                | Self::Spike
                | Self::Voronoi
                | Self::VoronoiMesh
                | Self::DelaunayMesh
                | Self::DelaunayLink
                | Self::Hull
                | Self::Frame
                | Self::AxisFx
                | Self::AxisFy
                | Self::GridFx
                | Self::GridFy
                | Self::Sphere
                | Self::Graticule
        )
    }
}

vocab_enum! {
    /// Known interactor kinds used as a plot item's `select:` discriminator.
    ///
    /// Note: the same wire key `select:` is also used inside a `params:` entry
    /// to declare a Selection's resolution (`crossfilter`, `intersect`,
    /// `single`, `union`). Those names are modelled by
    /// [`SelectionResolution`], not here.
    pub enum InteractorKind {
        IntervalX => ("intervalX", Implemented),
        IntervalY => ("intervalY", Implemented),
        IntervalXY => ("intervalXY", Implemented),
        Interval => ("interval", Unimplemented),
        // A pointer at rest picks the row nearest it.
        Nearest => ("nearest", Implemented),
        NearestX => ("nearestX", Implemented),
        NearestY => ("nearestY", Implemented),
        // A click on a drawn element picks its values. A `toggle` that names no
        // `channels`, on a plot holding a `geo` mark, is a click on a shape.
        Toggle => ("toggle", Implemented),
        ToggleX => ("toggleX", Implemented),
        ToggleY => ("toggleY", Implemented),
        ToggleZ => ("toggleZ", Implemented),
        ToggleColor => ("toggleColor", Implemented),
        Highlight => ("highlight", Implemented),
        Region => ("region", Implemented),
        // Pan and zoom gestures declared on a plot (`x`, `y`, `xfield`, `yfield`).
        Pan => ("pan", Implemented),
        PanX => ("panX", Implemented),
        PanY => ("panY", Implemented),
        PanZoom => ("panZoom", Implemented),
        PanZoomX => ("panZoomX", Implemented),
        PanZoomY => ("panZoomY", Implemented),
    }
}

impl InteractorKind {
    /// Whether this kind moves the axes themselves: a pan, or a pan and zoom.
    #[must_use]
    pub const fn pans(self) -> bool {
        matches!(
            self,
            Self::Pan | Self::PanX | Self::PanY | Self::PanZoom | Self::PanZoomX | Self::PanZoomY
        )
    }

    /// The kind that does on y what this one does on x, or on x what it does
    /// on y, and `None` for a kind that belongs to neither axis alone.
    #[must_use]
    pub const fn on_the_other_axis(self) -> Option<Self> {
        Some(match self {
            Self::IntervalX => Self::IntervalY,
            Self::IntervalY => Self::IntervalX,
            Self::NearestX => Self::NearestY,
            Self::NearestY => Self::NearestX,
            Self::ToggleX => Self::ToggleY,
            Self::ToggleY => Self::ToggleX,
            Self::PanX => Self::PanY,
            Self::PanY => Self::PanX,
            Self::PanZoomX => Self::PanZoomY,
            Self::PanZoomY => Self::PanZoomX,
            Self::IntervalXY
            | Self::Interval
            | Self::Nearest
            | Self::Toggle
            | Self::ToggleZ
            | Self::ToggleColor
            | Self::Highlight
            | Self::Region
            | Self::Pan
            | Self::PanZoom => return None,
        })
    }
}

vocab_enum! {
    /// Known input widget kinds (the `input:` discriminator).
    pub enum InputKind {
        // Drawn on the chart page via `brightfield_shell::inputs` over
        // `brightfield_model::inputs::{menu, search, slider, table}`.
        Menu => ("menu", Implemented),
        Search => ("search", Implemented),
        Slider => ("slider", Implemented),
        Table => ("table", Implemented),
    }
}

vocab_enum! {
    /// Known composition-level component kinds other than [`MarkKind`] /
    /// [`InteractorKind`] / [`InputKind`]. These are the layout and
    /// legend-as-component forms.
    pub enum ComponentKind {
        // The five layout forms all render end-to-end, and have since the
        // multi-view composite landed. `compute_layout` gives each a rect;
        // `placed_plots` — the one call BOTH the live window (pipeline's
        // `compose`) and the headless composite take — walks that tree, so a
        // plot's position on the page IS the layout implementation. Leaving
        // these Unimplemented made preflight declare every spec in the corpus
        // unrenderable, including the ones the product ships as its own
        // examples, which is the opposite of the honesty the report exists for.
        //
        // Evidence, per form: `examples/dashboard.yaml` (hconcat of two plots)
        // and `examples/param-slider.yaml` (vconcat) compose in
        // `examples_exercise.rs`; `examples/layout-spacer.yaml` places an
        // `hspace: 64` between two plots and `hspace_offsets_subsequent_plot`
        // pins the 64px offset through `placed_plots`;
        // `vspace_offsets_subsequent_plot` pins the vspace twin. A spacer
        // renders no ink by definition — reserving the gap is the whole of its
        // implementation, and the gap is reserved.
        Plot => ("plot", Implemented),
        HConcat => ("hconcat", Implemented),
        VConcat => ("vconcat", Implemented),
        HSpace => ("hspace", Implemented),
        VSpace => ("vspace", Implemented),
        // Standalone `legend:` nodes render end-to-end: resolved to
        // their `for:` plot's colour scale, drawn into the headless composite
        // AND hosted in the window as a display-only LegendElement at the same
        // layout rect.
        Legend => ("legend", Implemented),
    }
}

vocab_enum! {
    /// Selection-resolution kinds as they appear under a `params.<name>:
    /// { select: <resolution> }` declaration. All four are implemented at the
    /// SQL-emit layer — `compile_selection` (brightfield-sql) gives each a
    /// distinct predicate combination (crossfilter self-excludes then ANDs,
    /// intersect ANDs, union ORs, single keeps the most recent) and they are
    /// runtime-tested.
    pub enum SelectionResolution {
        Crossfilter => ("crossfilter", Implemented),
        Intersect => ("intersect", Implemented),
        Single => ("single", Implemented),
        Union => ("union", Implemented),
    }
}

vocab_enum! {
    /// Known legend channels. Keyed to the `legend:` discriminator value.
    pub enum LegendChannel {
        // Each channel's legend is drawn beside or under the plot it is for:
        // swatches or a ramp for colour, a ramp for opacity, and a row for
        // each shape for symbol.
        Color => ("color", Implemented),
        Opacity => ("opacity", Implemented),
        Symbol => ("symbol", Implemented),
    }
}

/// Every mark option key some lowerer or renderer actually reads.
///
/// A Mosaic mark carries an open bag of option keys, and brightfield's
/// pipeline reads a small, nameable subset of it. Anything outside this list
/// is parsed, held in the AST, serialised back out faithfully — and then
/// **silently ignored** at render time. That silence is the defect this list
/// exists to end: a spec that says `curve: monotone-x` and gets straight
/// segments has been lied to, and only the reader could tell.
///
/// The list is hand-maintained against the consumers, ONE ENTRY PER READER,
/// because the readers live in crates this one cannot see (a spec crate that
/// depended on the renderer would be the dependency arrow pointing the wrong
/// way). Adding a consumer means adding its key here, and
/// `every_consumed_mark_option_key_is_named_once` keeps the list from growing
/// duplicates.
///
/// **The two ways this list goes wrong are not symmetric, and the dangerous
/// one is omission.** [`mark_option_is_consumed`] returns `false` for anything
/// not named here, and the parser warns on exactly that — so a key that IS
/// read but is missing from the list produces a diagnostic telling an author
/// their working instruction has no effect. That is a **false** diagnostic,
/// and it is the one failure an honesty channel cannot survive: a reader who
/// catches this channel lying once stops believing the true ones. The other
/// error — a key listed here whose reader was since removed — costs only a
/// missing diagnostic, which is where this list started.
///
/// So: **when in doubt about a key, go and check.** `rg` the key across the
/// lowerers and the renderer, and name the reader in the section below. Do
/// not leave it off "to be safe" — off is the unsafe side.
///
/// Where each is read:
///
/// - `x` `y` `x1` `y1` `x2` `y2` `fill` `stroke` `size` `text` — the visual
///   encoding channels. `brightfield_render::channel::ChannelMap::from_mark`
///   maps each to a column, a numeric literal, or an aggregate output column;
///   `brightfield_sql`'s lowerer additionally projects the positional six
///   when they are bound to a `$param`.
/// - `filterBy` — read by `brightfield_spec::analysis` when a mark declares
///   the filter at mark level rather than inside its `data:` block.
/// - `type` — the density lowerer's kernel/estimator discriminator.
/// - `thresholds` `bins` `binWidth` — the density / hexbin binning knobs, read
///   by the lowerer; a contour's `thresholds` and a hexgrid's `binWidth` are
///   read by their renderers from [`crate::layout::MarkStyle`].
/// - `geometry` — the geo mark's geometry column, resolved in
///   `brightfield_spec::layout`.
/// - `label` — the number a bar prints on itself, read by
///   `brightfield_render::channel::ChannelMap::from_mark` into a
///   `brightfield_render::channel::LabelForm` and drawn by `BarRenderer`.
///   Brightfield's own key, not Mosaic's: upstream has no in-bar label on a
///   bar mark, and the count plots that show one draw it with a template
///   renderer outside the spec language. The word is Mosaic's for the same
///   idea on an input (`input: menu, label: Sport`), which is why it is
///   already in the parser's lift surface.
/// - `sort` — the band channel's order and row cap, read by
///   `brightfield-sql`'s `BarLowerer` for the kinds
///   [`MarkKind::band_aggregate_axes`] names. The `sort:` shapes that lowerer
///   does not compute are reported by
///   [`ParseWarning::UnconsumedSort`](crate::parse::ParseWarning::UnconsumedSort)
///   rather than by this list, for the same reason `x` is listed here while
///   the transforms sitting on it are reported separately.
/// - `opacity` — read by `brightfield_render::channel::ChannelMap::from_mark`
///   into `ChannelMap::opacity` (a constant multiplier in `[0, 1]`) or
///   `ChannelMap::opacity_column` (a numeric data column), and applied to mark
///   paint alpha in `brightfield_render::mark`
///   (`opacity_scales_alpha_across_marks_and_composes_with_highlight`).
/// - `aspectRatio` — read by `brightfield_render::channel::ChannelMap::from_mark`
///   into `ChannelMap::equal_aspect`, and honoured by
///   `brightfield_render::mark::DotRenderer::augment_scales`, which widens the
///   narrower of a `dot` mark's two positional domains until both axes share
///   one px-per-unit. Real Observable Plot's `aspectRatio` is a plot-level
///   option; this build reads it per mark instead, which is a stated deviation
///   and not a claim about Plot. The value `1` is the one read; any other value
///   is left unbound, the same silence an unrecognised `label:` value gets. A
///   mark that asks for it on a plot that names a `projectionType` is refused
///   rather than composed — see
///   [`ParseWarning::AspectRatioWithProjection`](crate::parse::ParseWarning::AspectRatioWithProjection).
///
/// **`projectionType` is deliberately absent.** Mosaic has no mark-level
/// projection key: a projection is a plot attribute, and it replaces the plot's
/// x and y scales. Written on a mark it is therefore a key no lowerer and no
/// renderer reads, and it reports as
/// [`ParseWarning::UnconsumedMarkOption`](crate::parse::ParseWarning::UnconsumedMarkOption),
/// which `a_mark_level_projection_is_a_key_nothing_reads` holds. The plot
/// attribute is delivered to each mark by
/// `brightfield_render::channel::ChannelMap::from_mark_in`.
pub const CONSUMED_MARK_OPTION_KEYS: &[&str] = &[
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "fill",
    "stroke",
    "size",
    "text",
    "filterBy",
    "type",
    "thresholds",
    "bins",
    "binWidth",
    "geometry",
    "sort",
    "label",
    "opacity",
    "aspectRatio",
];

/// The mark option keys one kind of mark reads and the others do not, by the
/// mark's name as a spec writes it: keys [`CONSUMED_MARK_OPTION_KEYS`] leaves
/// out because the other kinds do not read them.
///
/// - `geo`: `tip` — read by `brightfield_shell::pipeline`'s shape layer, and
///   shown by the window as the hovered shape's name and value. No other mark
///   draws a tip, so on them the key is still reported.
/// - `text`, `textX`, `textY`: `TEXT_KEYS` (`dx`, `dy`, `fontSize`,
///   `frameAnchor`, `lineAnchor`, `textAnchor`, `lineHeight`, `lineWidth`,
///   `textOverflow`, `monospace`, `fontWeight`, `fontStyle`, `rotate`, `z`,
///   plus `interval` on `textX`/`textY`) — read by
///   `brightfield_render::channel::ChannelMap::from_mark` and `MarkStyle`, and
///   drawn by `brightfield_render::mark::TextRenderer`.
/// - `barX`, `barY`, `rect`, `rectX`, `rectY`: `STACK_RECT_KEYS` (`inset`,
///   `insetTop`, `insetRight`, `insetBottom`, `insetLeft`, `rx`, `ry`, `z`,
///   `offset`, `order`, `reverse`, `interval`) — read via `ChannelMap::inset`
///   and `MarkStyle`, and applied by `BarRenderer` and `RectRenderer`
///   (`bar_rect_and_cell_inset_shrinks_every_side_and_drops_collapsed_rects`).
/// - `cell`, `cellX`, `cellY`: `RECT_BOX_KEYS` (`inset`, `insetTop`,
///   `insetRight`, `insetBottom`, `insetLeft`, `rx`, `ry`) — read via
///   `ChannelMap::inset` and `MarkStyle` into `mark_side_insets` and
///   `rect_radii`, and applied by `CellRenderer`.
/// - `frame`: `FRAME_KEYS` (`RECT_BOX_KEYS` plus `anchor`) — read by
///   `FrameRenderer` via `mark_side_insets`, `rect_radii` and `MarkStyle::anchor`.
/// - `tickX`, `tickY`: `TICK_X_KEYS` / `TICK_Y_KEYS` (cross-axis insets) —
///   read by `TickRenderer` via `mark_side_insets`.
/// - `ruleX`, `ruleY`: cross-axis insets (`inset` plus `insetTop`/`insetBottom`
///   or `insetLeft`/`insetRight`), `interval`, and rule markers (`marker`,
///   `markerStart`, `markerMid`, `markerEnd`) — read by `RuleRenderer`.
/// - `area`, `areaX`, `areaY`: `offset`, `order`, `reverse`, `sort` — read by
///   `AreaRenderer`.
/// - `line`, `lineX`, `lineY`: `sort`, `reverse` — read by `LineRenderer`.
/// - `arrow`: `ARROW_KEYS` (`inset`, `insetStart`, `insetEnd`, `bend`, `sweep`,
///   `headAngle`, `headLength`) — read by `ArrowRenderer` via
///   `ChannelMap::inset` and `MarkStyle`.
/// - `dot`, `dotX`, `dotY`, `circle`: `DOT_KEYS` (`r`, `symbol`,
///   `rotate`, `frameAnchor`, `z`), `DOT_XY_KEYS` (`r`, `symbol`, `rotate`,
///   `frameAnchor`, `z`, `interval`), and `CIRCLE_KEYS` (`r`, `rotate`,
///   `frameAnchor`, `z`) — read by
///   `brightfield_render::channel::ChannelMap::from_mark` and `MarkStyle`, and
///   drawn by `brightfield_render::mark::DotRenderer`.
///
/// `fx`, `fy` and `facet` are the same three keys on each of the kinds
/// [`crate::layout::mark_kind_splits`] names, and `filter` is read on each of
/// the row-level kinds [`crate::layout::mark_kind_filters`] names, so
/// [`mark_option_is_consumed_by`] asks those rather than listing them here kind
/// by kind.
pub const CONSUMED_MARK_OPTION_KEYS_BY_KIND: &[(&str, &[&str])] = &[
    ("raster", crate::layout::GRID_OPTION_KEYS),
    ("heatmap", crate::layout::GRID_OPTION_KEYS),
    ("contour", crate::layout::GRID_OPTION_KEYS),
    ("density", crate::layout::GRID_OPTION_KEYS),
    ("density", DOT_SHAPE_KEYS),
    ("hexbin", DOT_SHAPE_KEYS),
    ("geo", &["r"]),
    ("densityX", crate::layout::CURVE_OPTION_KEYS),
    ("densityY", crate::layout::CURVE_OPTION_KEYS),
    ("text", TEXT_KEYS),
    ("textX", TEXT_XY_KEYS),
    ("textY", TEXT_XY_KEYS),
    ("area", AREA_KEYS),
    ("areaX", AREA_KEYS),
    ("areaY", AREA_KEYS),
    ("line", LINE_ORDER_KEYS),
    ("lineX", LINE_ORDER_KEYS),
    ("lineY", LINE_ORDER_KEYS),
    ("barX", STACK_RECT_KEYS),
    ("barY", STACK_RECT_KEYS),
    ("rect", STACK_RECT_KEYS),
    ("rectX", STACK_RECT_KEYS),
    ("rectY", STACK_RECT_KEYS),
    ("cell", RECT_BOX_KEYS),
    ("cellX", RECT_BOX_KEYS),
    ("cellY", RECT_BOX_KEYS),
    ("frame", FRAME_KEYS),
    ("axisX", AXIS_X_KEYS),
    ("axisFx", AXIS_X_KEYS),
    ("axisY", AXIS_Y_KEYS),
    ("axisFy", AXIS_Y_KEYS),
    ("gridX", GRID_X_KEYS),
    ("gridFx", GRID_X_KEYS),
    ("gridY", GRID_Y_KEYS),
    ("gridFy", GRID_Y_KEYS),
    ("tickX", TICK_X_KEYS),
    ("tickY", TICK_Y_KEYS),
    ("ruleX", RULE_X_KEYS),
    ("ruleY", RULE_Y_KEYS),
    ("arrow", ARROW_KEYS),
    ("dot", DOT_KEYS),
    ("dotX", DOT_XY_KEYS),
    ("dotY", DOT_XY_KEYS),
    ("circle", CIRCLE_KEYS),
    ("hexagon", HEXAGON_KEYS),
    ("vector", VECTOR_KEYS),
    ("vectorX", VECTOR_KEYS),
    ("vectorY", VECTOR_KEYS),
    ("spike", VECTOR_KEYS),
    ("waffleX", WAFFLE_KEYS),
    ("waffleY", WAFFLE_KEYS),
    ("image", IMAGE_KEYS),
    ("denseLine", DENSE_LINE_KEYS),
    ("rasterTile", RASTER_TILE_KEYS),
    ("voronoi", DELAUNAY_KEYS),
    ("voronoiMesh", DELAUNAY_KEYS),
    ("delaunayMesh", DELAUNAY_KEYS),
    ("delaunayLink", DELAUNAY_KEYS),
    ("hull", DELAUNAY_KEYS),
    ("errorbarX", ERRORBAR_KEYS),
    ("errorbarY", ERRORBAR_KEYS),
    ("regressionX", REGRESSION_KEYS),
    ("regressionY", REGRESSION_KEYS),
];

/// Read by `ErrorbarRenderer` and `ErrorbarLowerer`.
const ERRORBAR_KEYS: &[&str] = &["ci", "marker", "markerStart", "markerMid", "markerEnd", "z"];

/// Read by `RegressionRenderer` and `RegressionLowerer`.
const REGRESSION_KEYS: &[&str] = &["ci", "precision", "z"];

/// Read by the dots a `density` and a `hexbin` draw.
const DOT_SHAPE_KEYS: &[&str] = &["r", "symbol", "rotate", "z"];

/// Read by `DotRenderer` for `dot`.
const DOT_KEYS: &[&str] = &["r", "symbol", "rotate", "frameAnchor", "z"];

/// Read by `DotRenderer` for `dotX` and `dotY`.
const DOT_XY_KEYS: &[&str] = &["r", "symbol", "rotate", "frameAnchor", "z", "interval"];

/// Read by `DotRenderer` for `circle`.
const CIRCLE_KEYS: &[&str] = &["r", "rotate", "frameAnchor", "z"];

/// Read by `TextRenderer` for `text`.
const TEXT_KEYS: &[&str] = &[
    "dx",
    "dy",
    "fontSize",
    "frameAnchor",
    "lineAnchor",
    "textAnchor",
    "lineHeight",
    "lineWidth",
    "textOverflow",
    "monospace",
    "fontWeight",
    "fontStyle",
    "rotate",
    "z",
];

/// Read by `TextRenderer` for `textX` and `textY`.
const TEXT_XY_KEYS: &[&str] = &[
    "dx",
    "dy",
    "fontSize",
    "frameAnchor",
    "lineAnchor",
    "textAnchor",
    "lineHeight",
    "lineWidth",
    "textOverflow",
    "monospace",
    "fontWeight",
    "fontStyle",
    "rotate",
    "z",
    "interval",
];

/// Read by `BarRenderer` and `RectRenderer`: per-side insets, corner radii,
/// series grouping, stack order/offset/reverse, and interval snapping.
const STACK_RECT_KEYS: &[&str] = &[
    "inset",
    "insetTop",
    "insetRight",
    "insetBottom",
    "insetLeft",
    "rx",
    "ry",
    "z",
    "offset",
    "order",
    "reverse",
    "interval",
];

/// Read by `AreaRenderer`: stack order/offset/reverse and row sorting.
const AREA_KEYS: &[&str] = &["offset", "order", "reverse", "sort"];

/// Read by `LineRenderer`: row sorting and reversal.
const LINE_ORDER_KEYS: &[&str] = &["sort", "reverse"];

/// Read by `RuleRenderer` for vertical rules (`ruleX`).
const RULE_X_KEYS: &[&str] = &[
    "inset",
    "insetTop",
    "insetBottom",
    "interval",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
];

/// Read by `RuleRenderer` for horizontal rules (`ruleY`).
const RULE_Y_KEYS: &[&str] = &[
    "inset",
    "insetLeft",
    "insetRight",
    "interval",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
];

/// Read by `CellRenderer`: per-side insets and corner radii.
const RECT_BOX_KEYS: &[&str] = &[
    "inset",
    "insetTop",
    "insetRight",
    "insetBottom",
    "insetLeft",
    "rx",
    "ry",
];

/// Read by `FrameRenderer`: optional single-edge `anchor`, per-side insets and
/// corner radii.
const FRAME_KEYS: &[&str] = &[
    "anchor",
    "inset",
    "insetTop",
    "insetRight",
    "insetBottom",
    "insetLeft",
    "rx",
    "ry",
];

/// Read by `AxisMarkRenderer` for horizontal axes (`axisX`, `axisFx`).
const AXIS_X_KEYS: &[&str] = &[
    "anchor",
    "color",
    "frameAnchor",
    "interval",
    "reverse",
    "z",
    "inset",
    "insetTop",
    "insetBottom",
    "ticks",
    "tickSize",
    "tickPadding",
    "tickRotate",
    "tickSpacing",
    "tickFormat",
    "labelAnchor",
    "labelArrow",
    "labelOffset",
    "fontSize",
    "fontStyle",
    "fontWeight",
    "monospace",
    "lineAnchor",
    "textAnchor",
    "lineHeight",
    "lineWidth",
    "textOverflow",
    "rotate",
    "textStroke",
    "textStrokeOpacity",
    "textStrokeWidth",
];

/// Read by `AxisMarkRenderer` for vertical axes (`axisY`, `axisFy`).
const AXIS_Y_KEYS: &[&str] = &[
    "anchor",
    "color",
    "frameAnchor",
    "interval",
    "reverse",
    "z",
    "inset",
    "insetLeft",
    "insetRight",
    "ticks",
    "tickSize",
    "tickPadding",
    "tickRotate",
    "tickSpacing",
    "tickFormat",
    "labelAnchor",
    "labelArrow",
    "labelOffset",
    "fontSize",
    "fontStyle",
    "fontWeight",
    "monospace",
    "lineAnchor",
    "textAnchor",
    "lineHeight",
    "lineWidth",
    "textOverflow",
    "rotate",
    "textStroke",
    "textStrokeOpacity",
    "textStrokeWidth",
];

/// Read by `AxisMarkRenderer` for vertical grids (`gridX`, `gridFx`).
const GRID_X_KEYS: &[&str] = &[
    "anchor",
    "color",
    "interval",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
    "reverse",
    "z",
    "inset",
    "insetTop",
    "insetBottom",
    "ticks",
    "tickSpacing",
];

/// Read by `AxisMarkRenderer` for horizontal grids (`gridY`, `gridFy`).
const GRID_Y_KEYS: &[&str] = &[
    "anchor",
    "color",
    "interval",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
    "reverse",
    "z",
    "inset",
    "insetLeft",
    "insetRight",
    "ticks",
    "tickSpacing",
];

/// Read by `TickRenderer` for vertical ticks (`tickX`).
const TICK_X_KEYS: &[&str] = &[
    "inset",
    "insetTop",
    "insetBottom",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
];

/// Read by `TickRenderer` for horizontal ticks (`tickY`).
const TICK_Y_KEYS: &[&str] = &[
    "inset",
    "insetLeft",
    "insetRight",
    "marker",
    "markerStart",
    "markerMid",
    "markerEnd",
];

/// Read by `ArrowRenderer`.
const ARROW_KEYS: &[&str] = &[
    "bend",
    "sweep",
    "headAngle",
    "headLength",
    "inset",
    "insetStart",
    "insetEnd",
];

/// Read by `brightfield_render::mark::ImageRenderer`. `crossOrigin` is a
/// browser's rule for reading another site's pictures, and is left out.
const IMAGE_KEYS: &[&str] = &[
    "src",
    "r",
    "width",
    "height",
    "rotate",
    "preserveAspectRatio",
    "imageRendering",
    "frameAnchor",
];

/// Read by `brightfield_render::mark::HexagonRenderer`.
const HEXAGON_KEYS: &[&str] = &["r", "rotate", "frameAnchor"];

/// Read by `brightfield_render::mark::VectorRenderer`.
const VECTOR_KEYS: &[&str] = &["r", "length", "rotate", "shape", "anchor", "frameAnchor"];

/// Read by `brightfield_render::mark::WaffleRenderer`.
const WAFFLE_KEYS: &[&str] = &["unit", "gap", "multiple", "round", "rx", "ry"];

/// Read by `brightfield_sql::pixel_grid::PixelGridLowerer` and
/// `brightfield_render::mark::PixelGridRenderer`.
const DENSE_LINE_KEYS: &[&str] = &[
    "bandwidth",
    "z",
    "normalize",
    "pixelSize",
    "pad",
    "width",
    "height",
    "imageRendering",
];

/// Read as [`DENSE_LINE_KEYS`] are. `dim` says which way a browser fetches
/// tiles ahead of a pan; the whole grid is one query here, so either way is
/// drawn already.
const RASTER_TILE_KEYS: &[&str] = &[
    "bandwidth",
    "weight",
    "origin",
    "dim",
    "interpolate",
    "pixelSize",
    "pad",
    "width",
    "height",
    "imageRendering",
];

/// Read by `brightfield_render::mark::DelaunayRenderer`.
const DELAUNAY_KEYS: &[&str] = &["z", "frameAnchor"];

/// The options that say how a mark is painted, which each drawn mark but `text`
/// reads: [`crate::layout::MarkStyle`] holds them, and the renderers paint
/// through one painter, `brightfield_render`'s `paint.rs`.
pub const PAINT_OPTION_KEYS: &[&str] = &[
    "dx",
    "dy",
    "fillOpacity",
    "mixBlendMode",
    "paintOrder",
    "strokeDasharray",
    "strokeDashoffset",
    "strokeLinecap",
    "strokeLinejoin",
    "strokeMiterlimit",
    "strokeOpacity",
    "strokeWidth",
];

/// The options that shape a line: [`crate::layout::MarkStyle`] holds them.
pub const LINE_OPTION_KEYS: &[&str] = &[
    "curve",
    "marker",
    "markerEnd",
    "markerMid",
    "markerStart",
    "tension",
    "z",
];

/// Whether the drawn mark `kind` reads the paint or line option `key`.
fn mark_reads_style(kind: MarkKind, key: &str) -> bool {
    if kind.status() != ImplStatus::Implemented {
        return false;
    }
    if PAINT_OPTION_KEYS.contains(&key) {
        return true;
    }
    match kind {
        MarkKind::Line | MarkKind::LineX | MarkKind::LineY => LINE_OPTION_KEYS.contains(&key),
        MarkKind::Link => matches!(
            key,
            "curve" | "tension" | "marker" | "markerStart" | "markerMid" | "markerEnd"
        ),
        MarkKind::Area | MarkKind::AreaX | MarkKind::AreaY => {
            matches!(key, "curve" | "tension" | "z")
        }
        _ => false,
    }
}

/// Whether a mark option key reaches a lowerer or a renderer.
///
/// `false` means the key is carried through the AST intact and then dropped
/// on the floor — see [`CONSUMED_MARK_OPTION_KEYS`].
#[must_use]
pub fn mark_option_is_consumed(key: &str) -> bool {
    CONSUMED_MARK_OPTION_KEYS.contains(&key)
}

/// Whether a constant `src` is an address and not a column's name, as Plot tells
/// them apart: a path (`./a.png`, `/a.png`) or one that starts with `blob:`,
/// `data:`, `file:`, `http:` or `https:`.
#[must_use]
pub fn is_picture_address(src: &str) -> bool {
    if src.trim_start_matches('.').starts_with('/') {
        return true;
    }
    src.split_once(':').is_some_and(|(scheme, _)| {
        ["blob", "data", "file", "http", "https"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known))
    })
}

/// The specialist marks painted as pictures.
const PICTURES: [&str; 3] = ["image", "denseLine", "rasterTile"];

/// The specialist marks that are one net of lines.
const MESHES: [&str; 2] = ["voronoiMesh", "delaunayMesh"];

/// Whether the mark named `mark` is drawn from points it works out itself.
fn works_out_points(mark: &str) -> bool {
    MarkKind::from_wire(mark).is_some_and(crate::layout::mark_kind_works_out_points)
}

/// Whether the drawn mark `mark` passes over `key`, one of the keys
/// [`CONSUMED_MARK_OPTION_KEYS`] or [`PAINT_OPTION_KEYS`] says marks read. The
/// author of a file that sets one is told it had no effect.
fn mark_passes_over(mark: &str, key: &str) -> bool {
    match key {
        "sort" => {
            let apart = MarkKind::from_wire(mark)
                .is_some_and(|kind| crate::layout::mark_kind_orders_rows(kind, key));
            !apart
                && !works_out_points(mark)
                && !matches!(
                    mark,
                    "barX"
                        | "barY"
                        | "area"
                        | "areaX"
                        | "areaY"
                        | "line"
                        | "lineX"
                        | "lineY"
                        | "errorbarX"
                        | "errorbarY"
                        | "axisX"
                        | "axisY"
                        | "axisFx"
                        | "axisFy"
                        | "gridX"
                        | "gridY"
                )
        }
        // A `gridFx` or `gridFy` mark draws one line for each panel with rows,
        // whichever of the rows it is.
        "reverse" | "z" => matches!(mark, "gridFx" | "gridFy"),
        "text" => !matches!(
            mark,
            "text" | "textX" | "textY" | "axisX" | "axisY" | "axisFx" | "axisFy"
        ),
        "type" => !matches!(
            mark,
            "regressionX" | "regressionY" | "density" | "densityX" | "densityY" | "hexbin"
        ),
        "stroke" => PICTURES.contains(&mark),
        // A mesh is lines, and takes no fill.
        "fill" | "fillOpacity" | "paintOrder" if MESHES.contains(&mark) => true,
        "fill" => mark == "image",
        "fillOpacity" => mark == "image",
        // A picture has no fill or edge of its own.
        "paintOrder" => PICTURES.contains(&mark),
        _ if key.starts_with("stroke") => PICTURES.contains(&mark),
        // Each rises along the axis it is named for, which the counts make.
        "x" => mark == "densityX",
        "y" => mark == "densityY",
        _ => false,
    }
}

/// Whether a mark option key reaches a lowerer or a renderer on the mark named
/// `mark` (`dot`, `geo`): [`mark_option_is_consumed`], a key that kind reads
/// of its own ([`CONSUMED_MARK_OPTION_KEYS_BY_KIND`]), a key that splits a
/// kind which can be split ([`crate::layout::mark_kind_splits`]), `facetAnchor`
/// on one a split plot can hold ([`crate::layout::mark_kind_takes_facet_anchor`]),
/// `filter` on a row-level kind ([`crate::layout::mark_kind_filters`]), or one
/// the readout under the pointer shows ([`crate::layout::mark_kind_reads_out`]).
#[must_use]
pub fn mark_option_is_consumed_by(mark: &str, key: &str) -> bool {
    if mark_passes_over(mark, key) {
        return false;
    }
    mark_option_is_consumed(key)
        || CONSUMED_MARK_OPTION_KEYS_BY_KIND
            .iter()
            .any(|(kind, keys)| *kind == mark && keys.contains(&key))
        || MarkKind::from_wire(mark).is_some_and(|kind| mark_reads_style(kind, key))
        || (crate::layout::FACET_OPTION_KEYS.contains(&key)
            && MarkKind::from_wire(mark).is_some_and(crate::layout::mark_kind_splits))
        || (key == "facetAnchor"
            && MarkKind::from_wire(mark).is_some_and(crate::layout::mark_kind_takes_facet_anchor))
        || (key == crate::layout::MARK_FILTER_KEY
            && MarkKind::from_wire(mark).is_some_and(crate::layout::mark_kind_filters))
        || (key == "select"
            && MarkKind::from_wire(mark).is_some_and(crate::layout::mark_kind_row_selects))
        || (matches!(key, "sort" | "reverse" | "select") && works_out_points(mark))
        || MarkKind::from_wire(mark)
            .is_some_and(|kind| crate::layout::mark_kind_reads_out(kind, key))
        || MarkKind::from_wire(mark)
            .is_some_and(|kind| crate::layout::mark_kind_orders_rows(kind, key))
        || (key == "clip" && MarkKind::from_wire(mark).is_some_and(crate::layout::mark_kind_clips))
}

/// The CSS Color Module Level 4 named colours **and their sRGB values**, plus
/// the three keywords a spec may write in a colour slot (`none`,
/// `transparent`, `currentColor`). Sorted by name, so [`is_colour_literal`] and
/// [`css_colour_keyword_rgb`] can binary-search it.
///
/// A fixed, standardised vocabulary — it does not grow with brightfield.
///
/// `None` marks the three entries that name **no** sRGB triple:
///
/// - `none` and `transparent` paint nothing. They are a colour-slot value, not
///   a colour, so the byte triple would be a fiction; the caller decides what
///   "paint nothing" means for the channel it is resolving.
/// - `currentColor` resolves against an inherited text colour, which comes out
///   of a CSS cascade. There is no cascade here and no inherited ink to read,
///   so this table has nothing honest to return for it — see
///   [`css_colour_keyword_rgb`].
///
/// Adding the values did not change the name set: it is byte-identical to the
/// one this table carried before.
const CSS_COLOUR_KEYWORDS: &[(&str, Option<[u8; 3]>)] = &[
    ("aliceblue", Some([0xf0, 0xf8, 0xff])),
    ("antiquewhite", Some([0xfa, 0xeb, 0xd7])),
    ("aqua", Some([0x00, 0xff, 0xff])),
    ("aquamarine", Some([0x7f, 0xff, 0xd4])),
    ("azure", Some([0xf0, 0xff, 0xff])),
    ("beige", Some([0xf5, 0xf5, 0xdc])),
    ("bisque", Some([0xff, 0xe4, 0xc4])),
    ("black", Some([0x00, 0x00, 0x00])),
    ("blanchedalmond", Some([0xff, 0xeb, 0xcd])),
    ("blue", Some([0x00, 0x00, 0xff])),
    ("blueviolet", Some([0x8a, 0x2b, 0xe2])),
    ("brown", Some([0xa5, 0x2a, 0x2a])),
    ("burlywood", Some([0xde, 0xb8, 0x87])),
    ("cadetblue", Some([0x5f, 0x9e, 0xa0])),
    ("chartreuse", Some([0x7f, 0xff, 0x00])),
    ("chocolate", Some([0xd2, 0x69, 0x1e])),
    ("coral", Some([0xff, 0x7f, 0x50])),
    ("cornflowerblue", Some([0x64, 0x95, 0xed])),
    ("cornsilk", Some([0xff, 0xf8, 0xdc])),
    ("crimson", Some([0xdc, 0x14, 0x3c])),
    ("currentcolor", None),
    ("cyan", Some([0x00, 0xff, 0xff])),
    ("darkblue", Some([0x00, 0x00, 0x8b])),
    ("darkcyan", Some([0x00, 0x8b, 0x8b])),
    ("darkgoldenrod", Some([0xb8, 0x86, 0x0b])),
    ("darkgray", Some([0xa9, 0xa9, 0xa9])),
    ("darkgreen", Some([0x00, 0x64, 0x00])),
    ("darkgrey", Some([0xa9, 0xa9, 0xa9])),
    ("darkkhaki", Some([0xbd, 0xb7, 0x6b])),
    ("darkmagenta", Some([0x8b, 0x00, 0x8b])),
    ("darkolivegreen", Some([0x55, 0x6b, 0x2f])),
    ("darkorange", Some([0xff, 0x8c, 0x00])),
    ("darkorchid", Some([0x99, 0x32, 0xcc])),
    ("darkred", Some([0x8b, 0x00, 0x00])),
    ("darksalmon", Some([0xe9, 0x96, 0x7a])),
    ("darkseagreen", Some([0x8f, 0xbc, 0x8f])),
    ("darkslateblue", Some([0x48, 0x3d, 0x8b])),
    ("darkslategray", Some([0x2f, 0x4f, 0x4f])),
    ("darkslategrey", Some([0x2f, 0x4f, 0x4f])),
    ("darkturquoise", Some([0x00, 0xce, 0xd1])),
    ("darkviolet", Some([0x94, 0x00, 0xd3])),
    ("deeppink", Some([0xff, 0x14, 0x93])),
    ("deepskyblue", Some([0x00, 0xbf, 0xff])),
    ("dimgray", Some([0x69, 0x69, 0x69])),
    ("dimgrey", Some([0x69, 0x69, 0x69])),
    ("dodgerblue", Some([0x1e, 0x90, 0xff])),
    ("firebrick", Some([0xb2, 0x22, 0x22])),
    ("floralwhite", Some([0xff, 0xfa, 0xf0])),
    ("forestgreen", Some([0x22, 0x8b, 0x22])),
    ("fuchsia", Some([0xff, 0x00, 0xff])),
    ("gainsboro", Some([0xdc, 0xdc, 0xdc])),
    ("ghostwhite", Some([0xf8, 0xf8, 0xff])),
    ("gold", Some([0xff, 0xd7, 0x00])),
    ("goldenrod", Some([0xda, 0xa5, 0x20])),
    ("gray", Some([0x80, 0x80, 0x80])),
    ("green", Some([0x00, 0x80, 0x00])),
    ("greenyellow", Some([0xad, 0xff, 0x2f])),
    ("grey", Some([0x80, 0x80, 0x80])),
    ("honeydew", Some([0xf0, 0xff, 0xf0])),
    ("hotpink", Some([0xff, 0x69, 0xb4])),
    ("indianred", Some([0xcd, 0x5c, 0x5c])),
    ("indigo", Some([0x4b, 0x00, 0x82])),
    ("ivory", Some([0xff, 0xff, 0xf0])),
    ("khaki", Some([0xf0, 0xe6, 0x8c])),
    ("lavender", Some([0xe6, 0xe6, 0xfa])),
    ("lavenderblush", Some([0xff, 0xf0, 0xf5])),
    ("lawngreen", Some([0x7c, 0xfc, 0x00])),
    ("lemonchiffon", Some([0xff, 0xfa, 0xcd])),
    ("lightblue", Some([0xad, 0xd8, 0xe6])),
    ("lightcoral", Some([0xf0, 0x80, 0x80])),
    ("lightcyan", Some([0xe0, 0xff, 0xff])),
    ("lightgoldenrodyellow", Some([0xfa, 0xfa, 0xd2])),
    ("lightgray", Some([0xd3, 0xd3, 0xd3])),
    ("lightgreen", Some([0x90, 0xee, 0x90])),
    ("lightgrey", Some([0xd3, 0xd3, 0xd3])),
    ("lightpink", Some([0xff, 0xb6, 0xc1])),
    ("lightsalmon", Some([0xff, 0xa0, 0x7a])),
    ("lightseagreen", Some([0x20, 0xb2, 0xaa])),
    ("lightskyblue", Some([0x87, 0xce, 0xfa])),
    ("lightslategray", Some([0x77, 0x88, 0x99])),
    ("lightslategrey", Some([0x77, 0x88, 0x99])),
    ("lightsteelblue", Some([0xb0, 0xc4, 0xde])),
    ("lightyellow", Some([0xff, 0xff, 0xe0])),
    ("lime", Some([0x00, 0xff, 0x00])),
    ("limegreen", Some([0x32, 0xcd, 0x32])),
    ("linen", Some([0xfa, 0xf0, 0xe6])),
    ("magenta", Some([0xff, 0x00, 0xff])),
    ("maroon", Some([0x80, 0x00, 0x00])),
    ("mediumaquamarine", Some([0x66, 0xcd, 0xaa])),
    ("mediumblue", Some([0x00, 0x00, 0xcd])),
    ("mediumorchid", Some([0xba, 0x55, 0xd3])),
    ("mediumpurple", Some([0x93, 0x70, 0xdb])),
    ("mediumseagreen", Some([0x3c, 0xb3, 0x71])),
    ("mediumslateblue", Some([0x7b, 0x68, 0xee])),
    ("mediumspringgreen", Some([0x00, 0xfa, 0x9a])),
    ("mediumturquoise", Some([0x48, 0xd1, 0xcc])),
    ("mediumvioletred", Some([0xc7, 0x15, 0x85])),
    ("midnightblue", Some([0x19, 0x19, 0x70])),
    ("mintcream", Some([0xf5, 0xff, 0xfa])),
    ("mistyrose", Some([0xff, 0xe4, 0xe1])),
    ("moccasin", Some([0xff, 0xe4, 0xb5])),
    ("navajowhite", Some([0xff, 0xde, 0xad])),
    ("navy", Some([0x00, 0x00, 0x80])),
    ("none", None),
    ("oldlace", Some([0xfd, 0xf5, 0xe6])),
    ("olive", Some([0x80, 0x80, 0x00])),
    ("olivedrab", Some([0x6b, 0x8e, 0x23])),
    ("orange", Some([0xff, 0xa5, 0x00])),
    ("orangered", Some([0xff, 0x45, 0x00])),
    ("orchid", Some([0xda, 0x70, 0xd6])),
    ("palegoldenrod", Some([0xee, 0xe8, 0xaa])),
    ("palegreen", Some([0x98, 0xfb, 0x98])),
    ("paleturquoise", Some([0xaf, 0xee, 0xee])),
    ("palevioletred", Some([0xdb, 0x70, 0x93])),
    ("papayawhip", Some([0xff, 0xef, 0xd5])),
    ("peachpuff", Some([0xff, 0xda, 0xb9])),
    ("peru", Some([0xcd, 0x85, 0x3f])),
    ("pink", Some([0xff, 0xc0, 0xcb])),
    ("plum", Some([0xdd, 0xa0, 0xdd])),
    ("powderblue", Some([0xb0, 0xe0, 0xe6])),
    ("purple", Some([0x80, 0x00, 0x80])),
    ("rebeccapurple", Some([0x66, 0x33, 0x99])),
    ("red", Some([0xff, 0x00, 0x00])),
    ("rosybrown", Some([0xbc, 0x8f, 0x8f])),
    ("royalblue", Some([0x41, 0x69, 0xe1])),
    ("saddlebrown", Some([0x8b, 0x45, 0x13])),
    ("salmon", Some([0xfa, 0x80, 0x72])),
    ("sandybrown", Some([0xf4, 0xa4, 0x60])),
    ("seagreen", Some([0x2e, 0x8b, 0x57])),
    ("seashell", Some([0xff, 0xf5, 0xee])),
    ("sienna", Some([0xa0, 0x52, 0x2d])),
    ("silver", Some([0xc0, 0xc0, 0xc0])),
    ("skyblue", Some([0x87, 0xce, 0xeb])),
    ("slateblue", Some([0x6a, 0x5a, 0xcd])),
    ("slategray", Some([0x70, 0x80, 0x90])),
    ("slategrey", Some([0x70, 0x80, 0x90])),
    ("snow", Some([0xff, 0xfa, 0xfa])),
    ("springgreen", Some([0x00, 0xff, 0x7f])),
    ("steelblue", Some([0x46, 0x82, 0xb4])),
    ("tan", Some([0xd2, 0xb4, 0x8c])),
    ("teal", Some([0x00, 0x80, 0x80])),
    ("thistle", Some([0xd8, 0xbf, 0xd8])),
    ("tomato", Some([0xff, 0x63, 0x47])),
    ("transparent", None),
    ("turquoise", Some([0x40, 0xe0, 0xd0])),
    ("violet", Some([0xee, 0x82, 0xee])),
    ("wheat", Some([0xf5, 0xde, 0xb3])),
    ("white", Some([0xff, 0xff, 0xff])),
    ("whitesmoke", Some([0xf5, 0xf5, 0xf5])),
    ("yellow", Some([0xff, 0xff, 0x00])),
    ("yellowgreen", Some([0x9a, 0xcd, 0x32])),
];

/// Whether a colour-channel string is a **constant colour** rather than a
/// column name — `fill: steelblue` versus `fill: version`.
///
/// A colour channel is overloaded in this spec language — one spec writes both
/// `fill: steelblue` and `fill: weather` and means different things by them —
/// so the string itself is the only discriminator. No upstream source is
/// vendored here to port a keyword table from, so `CSS_COLOUR_KEYWORDS` is
/// the CSS Level 4 list.
///
/// It decides two things. A rect binding a colour CONSTANT carries no groups, so
/// its `bin` + `count` is a plain histogram and can be lifted (see
/// `parse::transforms::binned_histogram` for why a grouped one may not be); and
/// `brightfield_render::channel::ChannelMap::from_mark` binds such a string as
/// the mark's constant ink instead of as a column name. Unrecognised ⇒ treated
/// as a column, which is the safe direction: a missing column is reported, and
/// a wrong colour is not.
///
/// **Recognising a literal is not the same as being able to paint it.** This
/// answers "is it a colour, or a column"; [`css_colour_keyword_rgb`] answers
/// "what colour", and returns `None` for keywords this build cannot resolve.
#[must_use]
pub fn is_colour_literal(value: &str) -> bool {
    let v = value.trim();
    if let Some(hex) = v.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    // `rgb(…)` / `rgba(…)` / `hsl(…)` / `hwb(…)` / `lab(…)` / `color(…)` …
    if v.ends_with(')') && v.contains('(') {
        return true;
    }
    let lower = v.to_ascii_lowercase();
    CSS_COLOUR_KEYWORDS
        .binary_search_by_key(&lower.as_str(), |(name, _)| *name)
        .is_ok()
}

/// Whether `mark` is the automatic countries backdrop layer behind a geographic
/// map: a `geo` layer reading `countries` filled in a literal colour, or
/// unfilled. A `geo` mark whose fill reads a column, an aggregate, or a
/// `$param` is a data map of its own and not a backdrop.
#[must_use]
pub fn is_countries_backdrop(mark: &crate::ast::Mark) -> bool {
    let literal_fill = match mark.options.get("fill") {
        None => true,
        Some(crate::ast::ValueOrParamRef::Value(crate::ast::SpecValue::String(fill))) => {
            is_colour_literal(fill)
        }
        Some(_) => false,
    };
    mark.kind == MarkKind::Geo
        && literal_fill
        && matches!(
            &mark.data,
            Some(crate::ast::MarkData::From { source, .. }) if source == "countries"
        )
}

/// What a colour-slot **keyword** paints, as straight-alpha sRGB bytes.
///
/// - A named colour → its sRGB triple, opaque.
/// - `none` / `transparent` → `[0, 0, 0, 0]`, i.e. paint nothing. CSS treats
///   both as the fully transparent black, and so does Observable Plot's colour
///   slot; a mark that asks for no ink gets no ink.
/// - Anything else, **including `currentColor`** → `None`. There is no CSS
///   cascade in this renderer and therefore no inherited text colour to be
///   "current", so any value returned for it would be invented. The caller
///   keeps whatever default it already had, which is the honest fallthrough.
///
/// Case-insensitive (`SteelBlue` is `steelblue`) and whitespace-trimmed, so it
/// accepts exactly the strings [`is_colour_literal`] accepts as keywords.
/// **Hex and functional notation are not handled here** — hex is parsed by
/// `brightfield_render::mark::parse_css_hex`, and `rgb(…)`/`hsl(…)` are
/// unresolved in this build.
#[must_use]
pub fn css_colour_keyword_rgb(value: &str) -> Option<[u8; 4]> {
    let lower = value.trim().to_ascii_lowercase();
    match CSS_COLOUR_KEYWORDS.binary_search_by_key(&lower.as_str(), |(name, _)| *name) {
        Ok(i) => match CSS_COLOUR_KEYWORDS[i] {
            (_, Some([r, g, b])) => Some([r, g, b, 0xff]),
            // `none` and `transparent` paint nothing; `currentColor` has no
            // value here at all and must NOT be confused with them.
            ("none" | "transparent", None) => Some([0, 0, 0, 0]),
            (_, None) => None,
        },
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`is_colour_literal`] binary-searches the keyword table, so an
    /// out-of-order entry would make some colours invisible — and the failure
    /// would look like a stacking bug in a chart, three crates away.
    #[test]
    fn the_colour_keyword_table_is_sorted_and_unique() {
        for pair in CSS_COLOUR_KEYWORDS.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "CSS_COLOUR_KEYWORDS must be sorted and duplicate-free, but \
                 {:?} precedes {:?}",
                pair[0].0,
                pair[1].0
            );
        }
    }

    /// The keyword table is the CSS list and nothing else: exactly three
    /// entries carry no triple, and they are the three colour-slot keywords
    /// that are not colours. A named colour silently landing a `None` here
    /// would make that ONE colour unpaintable while every other keyword worked
    /// — the kind of gap `is_colour_literal` cannot see, because it only asks
    /// whether the name is in the table.
    #[test]
    fn only_the_three_non_colour_keywords_carry_no_value() {
        let valueless: Vec<&str> = CSS_COLOUR_KEYWORDS
            .iter()
            .filter(|(_, rgb)| rgb.is_none())
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(valueless, vec!["currentcolor", "none", "transparent"]);
        assert_eq!(
            CSS_COLOUR_KEYWORDS.len(),
            148 + 3,
            "the CSS Level 4 named-colour list is 148 entries; the other three \
             are `none`, `transparent` and `currentColor`"
        );
    }

    /// The values, spot-checked against the CSS specification — including the
    /// two the corpus actually writes. A transposed or mistyped byte here is
    /// invisible to every other test in this crate, because nothing else in
    /// `brightfield-spec` looks at a colour VALUE.
    #[test]
    fn keywords_resolve_to_their_css_values() {
        for (name, want) in [
            ("steelblue", [0x46, 0x82, 0xb4, 0xff]),
            ("SteelBlue", [0x46, 0x82, 0xb4, 0xff]),
            ("  steelblue  ", [0x46, 0x82, 0xb4, 0xff]),
            ("crimson", [0xdc, 0x14, 0x3c, 0xff]),
            ("gold", [0xff, 0xd7, 0x00, 0xff]),
            ("rebeccapurple", [0x66, 0x33, 0x99, 0xff]),
            ("black", [0x00, 0x00, 0x00, 0xff]),
            ("white", [0xff, 0xff, 0xff, 0xff]),
            // Paints nothing — a colour-slot value, not a colour.
            ("none", [0, 0, 0, 0]),
            ("transparent", [0, 0, 0, 0]),
        ] {
            assert_eq!(
                css_colour_keyword_rgb(name),
                Some(want),
                "`{name}` must resolve to its CSS value"
            );
        }

        // `currentColor` is recognised as a literal and has NO value here: it
        // reads an inherited text colour out of a cascade this renderer does
        // not have. Returning `[0,0,0,0]` for it would silently blank the mark;
        // returning black would invent a colour the spec never named.
        assert!(is_colour_literal("currentColor"));
        assert_eq!(css_colour_keyword_rgb("currentColor"), None);

        // Not keywords. Hex is the hex parser's job and functional notation is
        // unresolved; both must fall through rather than land on a neighbour.
        for other in ["#4682b4", "rgb(70, 130, 180)", "version", "steel blue", ""] {
            assert_eq!(
                css_colour_keyword_rgb(other),
                None,
                "`{other}` is not a colour keyword"
            );
        }
    }

    /// The distinction the binned-rect lift turns on: a colour CONSTANT is not
    /// a grouping, a bare word that is not a colour is a column name.
    #[test]
    fn colour_constants_are_told_from_column_names() {
        for constant in [
            "steelblue",
            "black",
            "SteelBlue",
            "#ccc",
            "#4682b4",
            "#4682b4ff",
            "rgb(70, 130, 180)",
            "currentColor",
            "transparent",
            "none",
        ] {
            assert!(is_colour_literal(constant), "{constant} is a colour");
        }
        for column in ["version", "weather", "delay", "count", "#zzz", "#12345"] {
            assert!(
                !is_colour_literal(column),
                "{column} is not a colour, so a fill bound to it may carry groups"
            );
        }
    }

    /// The list is the two oriented rect kinds, and **`rect` is deliberately
    /// absent** — pinning that is the point of the second assertion. It was
    /// listed once, and drew nothing while its uncomputed-transform diagnostic
    /// was silenced; see [`MarkKind::bins_positionally`] for why.
    #[test]
    fn only_the_oriented_rect_kinds_bin_positionally() {
        let binning: Vec<&str> = MarkKind::all()
            .iter()
            .filter(|k| k.bins_positionally())
            .map(|k| k.wire_name())
            .collect();
        assert_eq!(binning, vec!["rectX", "rectY"]);
        assert!(
            !MarkKind::Rect.bins_positionally(),
            "plain `rect` needs BOTH interval pairs; binning it removes the \
             diagnostic and draws nothing in its place"
        );
    }

    /// The consumed-key list is a registry, and a registry with a duplicate
    /// in it is a registry someone edited without reading.
    #[test]
    fn every_consumed_mark_option_key_is_named_once() {
        let mut seen: Vec<&str> = Vec::new();
        for key in CONSUMED_MARK_OPTION_KEYS {
            assert!(
                !seen.contains(key),
                "{key} is listed twice in CONSUMED_MARK_OPTION_KEYS"
            );
            seen.push(key);
        }
        // The channels the renderer maps are all present — the one subset
        // whose absence would silence a diagnostic on every spec at once.
        for channel in [
            "x", "y", "x1", "y1", "x2", "y2", "fill", "stroke", "size", "text",
        ] {
            assert!(
                mark_option_is_consumed(channel),
                "{channel} is a rendered channel and must be listed as consumed"
            );
        }
        // `sort` joined the list with `BarLowerer`; `limit` did not, and that
        // is not an oversight. A `limit:` brightfield reads is the one nested
        // inside a `sort:` map, never a mark-level key of its own, so listing
        // it here would silence a top-level `limit:` nothing reads.
        assert!(
            mark_option_is_consumed("sort"),
            "`sort` has a reader and must be listed, or its authors are told a \
             working instruction has no effect"
        );
        // And the keys the corpus proved unconsumed stay unconsumed globally.
        for ignored in [
            "limit",
            "curve",
            "fillOpacity",
            "r",
            "dx",
            "dy",
            "fontSize",
            "inset",
        ] {
            assert!(
                !mark_option_is_consumed(ignored),
                "{ignored} is not consumed by every mark; listing it globally would hide a real diagnostic"
            );
        }
        assert!(
            mark_option_is_consumed("opacity"),
            "`opacity` is drawn by every mark renderer"
        );
    }

    /// Per-kind consumed options are read only on the marks that draw them, so
    /// other mark kinds still report them honestly.
    #[test]
    fn an_option_is_read_only_on_the_marks_that_draw_it() {
        assert!(mark_option_is_consumed_by("geo", "strokeWidth"));
        assert!(mark_option_is_consumed_by("dot", "strokeWidth"));
        assert!(mark_option_is_consumed_by("text", "strokeWidth"));
        assert!(mark_option_is_consumed_by("text", "stroke"));
        assert!(mark_option_is_consumed_by("textX", "text"));
        assert!(mark_option_is_consumed_by("textY", "interval"));
        assert!(mark_option_is_consumed_by("dotX", "symbol"));
        assert!(mark_option_is_consumed_by("dotY", "interval"));
        assert!(!mark_option_is_consumed_by("circle", "symbol"));
        assert!(mark_option_is_consumed_by("circle", "rotate"));
        assert!(mark_option_is_consumed_by("voronoi", "strokeWidth"));
        assert!(!mark_option_is_consumed_by("image", "strokeWidth"));
        assert!(mark_option_is_consumed_by("lineY", "curve"));
        assert!(!mark_option_is_consumed_by("dot", "curve"));
        assert!(!mark_option_is_consumed("strokeWidth"));
        assert!(mark_option_is_consumed_by("dot", "fill"));
        assert!(mark_option_is_consumed_by("dot", "r"));
        assert!(mark_option_is_consumed_by("dot", "channels"));
        assert!(!mark_option_is_consumed_by("line", "r"));
        for (mark, key) in [
            ("line", "channels"),
            ("geo", "tip"),
            ("barX", "title"),
            ("axisFx", "title"),
        ] {
            assert!(mark_option_is_consumed_by(mark, key), "{mark} {key}");
        }
        for (mark, key) in [("image", "tip"), ("density", "channels")] {
            assert!(!mark_option_is_consumed_by(mark, key), "{mark} {key}");
        }
        for key in ["dx", "dy", "fontSize", "frameAnchor"] {
            assert!(mark_option_is_consumed_by("text", key));
        }
        assert!(!mark_option_is_consumed_by("dot", "fontSize"));
        for key in ["dx", "dy"] {
            assert!(mark_option_is_consumed_by("dot", key));
        }
        for mark in [
            "barX", "barY", "rect", "rectX", "rectY", "cell", "cellX", "cellY", "frame", "tickX",
            "tickY", "ruleX", "ruleY", "arrow",
        ] {
            assert!(mark_option_is_consumed_by(mark, "inset"), "{mark}");
        }
        assert!(!mark_option_is_consumed_by("dot", "inset"));
        assert!(mark_option_is_consumed_by("rectY", "x1"));
        assert!(mark_option_is_consumed_by("rectY", "y1"));
        assert!(mark_option_is_consumed_by("barX", "sort"));
        assert!(mark_option_is_consumed_by("dot", "sort"));
        assert!(!mark_option_is_consumed_by("frame", "sort"));
    }

    /// verification: every variant of every Kind enum exposes an
    /// `ImplStatus` via a `status()` method.
    #[test]
    fn every_kind_has_status() {
        for k in MarkKind::all() {
            let _ = k.status();
        }
        for k in InteractorKind::all() {
            let _ = k.status();
        }
        for k in InputKind::all() {
            let _ = k.status();
        }
        for k in ComponentKind::all() {
            let _ = k.status();
        }
        for k in SelectionResolution::all() {
            let _ = k.status();
        }
        for k in LegendChannel::all() {
            let _ = k.status();
        }
    }

    /// Input-widget status: `Menu`, `Search`, `Slider`, and `Table` are
    /// implemented and drawn on the chart page.
    #[test]
    fn input_kind_slider_implemented_when_wired() {
        for kind in [
            InputKind::Menu,
            InputKind::Search,
            InputKind::Slider,
            InputKind::Table,
        ] {
            assert_eq!(
                kind.status(),
                ImplStatus::Implemented,
                "{kind:?} is wired end-to-end"
            );
        }
        let implemented: Vec<InputKind> = InputKind::all()
            .iter()
            .copied()
            .filter(|k| k.status() == ImplStatus::Implemented)
            .collect();
        assert_eq!(
            implemented,
            vec![
                InputKind::Menu,
                InputKind::Search,
                InputKind::Slider,
                InputKind::Table,
            ],
            "all four input kinds are implemented"
        );
    }

    /// The six Pan/PanZoom variants are implemented and bind declared pan and
    /// zoom axes and selections on a plot.
    #[test]
    fn pan_variants_implemented() {
        for variant in [
            InteractorKind::Pan,
            InteractorKind::PanX,
            InteractorKind::PanY,
            InteractorKind::PanZoom,
            InteractorKind::PanZoomX,
            InteractorKind::PanZoomY,
        ] {
            assert_eq!(
                variant.status(),
                ImplStatus::Implemented,
                "{variant:?} should be Implemented"
            );
        }
    }

    #[test]
    fn wire_lookup_round_trips() {
        for k in MarkKind::all() {
            assert_eq!(MarkKind::from_wire(k.wire_name()), Some(*k));
        }
        assert!(MarkKind::from_wire("fooBar").is_none());
    }

    /// Each legend channel is drawn: colour as swatches or a ramp, opacity as
    /// a ramp, and symbol as a row for each shape.
    #[test]
    fn each_legend_channel_is_implemented() {
        for channel in LegendChannel::all() {
            assert_eq!(channel.status(), ImplStatus::Implemented, "{channel:?}");
        }
    }

    /// Heatmap, Contour, Cell, CellX, CellY plus Hexbin and Hexgrid are
    /// Implemented; `rule`, which Mosaic's published file format does not have,
    /// stays Unimplemented.
    #[test]
    fn density_mark_promotions_and_non_promotions() {
        for promoted in [
            MarkKind::Heatmap,
            MarkKind::Contour,
            MarkKind::Cell,
            MarkKind::CellX,
            MarkKind::CellY,
            MarkKind::Hexbin,
            MarkKind::Hexgrid,
        ] {
            assert_eq!(
                promoted.status(),
                ImplStatus::Implemented,
                "{promoted:?} is wired end-to-end — promoted"
            );
        }
        assert_eq!(
            MarkKind::Rule.status(),
            ImplStatus::Unimplemented,
            "Rule stays deferred — it must NOT ride this promotion"
        );
    }

    /// Geo mark. `MarkKind::Geo` is promoted to
    /// Implemented — it parses with no `ParseWarning::Unimplemented` and renders
    /// end-to-end. `Rule` is the mark the tests use for one that is not drawn: a
    /// name this vocabulary knows and Mosaic's published file format does not.
    #[test]
    fn geo_is_drawn_and_rule_is_not() {
        assert_eq!(
            MarkKind::Geo.status(),
            ImplStatus::Implemented,
            "geo renders end-to-end — promoted"
        );
        assert_eq!(
            MarkKind::Rule.status(),
            ImplStatus::Unimplemented,
            "rule stands for a mark that is not drawn"
        );
    }

    /// Every composition-level component renders.
    ///
    /// `Legend` was promoted when standalone legends started rendering in the
    /// headless composite AND as hosted window elements at their layout rects.
    /// The five layout forms carry the status their shipped layout
    /// implementation warrants: each is positioned by `compute_layout` and
    /// consumed through `placed_plots`, the call the live window and the
    /// headless composite share. Pinned as a whole list so a new component
    /// kind cannot be added at `Implemented` without someone saying so here.
    #[test]
    fn every_component_kind_is_implemented() {
        assert_eq!(
            ComponentKind::Legend.status(),
            ImplStatus::Implemented,
            "legend is hosted in the window"
        );
        let implemented: Vec<ComponentKind> = ComponentKind::all()
            .iter()
            .copied()
            .filter(|k| k.status() == ImplStatus::Implemented)
            .collect();
        assert_eq!(
            implemented,
            vec![
                ComponentKind::Plot,
                ComponentKind::HConcat,
                ComponentKind::VConcat,
                ComponentKind::HSpace,
                ComponentKind::VSpace,
                ComponentKind::Legend,
            ],
            "all six composition components render"
        );
    }
}
