//! What the legends of the opacity and symbol channels say, what a legend's
//! own options ask of its block, the legends of a plot that holds no mark, and
//! what a drawn legend reports of where it stands.
//!
//! An opacity legend is a ramp, as a number column's colour legend is, so it is
//! one: [`LegendSpec::Sequential`], [`LegendSpec::Log`] or [`LegendSpec::Steps`]
//! whose colours are the legend's ink at the opacity each value is drawn at.
//! A symbol legend is a list, as a categorical colour legend is, with a shape
//! where that one has a swatch ([`LegendSpec::Symbols`]).

use brightfield_render::ink::ChartInk;
use brightfield_render::opacity::OpacityScale;
use brightfield_render::scale::{
    apply_colour_override, apply_ramp_settings, diverging_stops, ColourOverride, DivergingEnds,
    Scale, ScaleSet, SequentialScheme,
};
use brightfield_render::symbol::{symbol_path, Symbol};
use brightfield_spec::ast::{
    Component, LegendNode, ParamNode, PlotNode, SpecValue, ValueOrParamRef,
};
use brightfield_spec::edit::plot_at_path;
use brightfield_spec::layout::{
    collect_legend_nodes, literal_attribute, page_legends_with, read_ramp_settings,
    resolve_colour_label, resolve_colour_pivot, resolve_colour_reverse,
    resolve_colour_scale_diverging, resolve_colour_scale_log, resolve_colour_scale_quantile,
    resolve_colour_scheme_name, resolve_colour_steps, resolve_opacity_label, AxisFormat, AxisTitle,
    Rect, DEFAULT_QUANTILE_STEPS,
};
use brightfield_spec::number_format::NumberFormat;
use brightfield_spec::vocab::LegendChannel;
use brightfield_spec::Spec;
use indexmap::IndexMap;
use meridian_design::semantic;
use meridian_egui::Mode;

use super::{legend_label_of, LegendSpec};
use brightfield_render::channel::Channel;

/// One row of a symbol legend: a name of the symbol scale's domain and the
/// shape its dots are drawn as.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolEntry {
    /// The name, as the domain spells it.
    pub label: String,
    /// The shape.
    pub symbol: Symbol,
    /// The colour the name has on the plot's colour scale, straight-alpha
    /// RGBA, when the column that picks the shape picks the colour too. `None`
    /// draws the shape in the legend's ink.
    pub colour: Option<[f32; 4]>,
    /// Whether the shape is filled in. A shape made of lines is outlined
    /// whatever the marks are.
    pub filled: bool,
}

/// What a legend's own options ask of its block, beside its `label:`.
///
/// `columns` lays a list of swatches or shapes out in that many columns,
/// wherever the legend is drawn. `width` and `height` are the box the legend
/// is drawn in, the margins are taken off that box's sides, and `tick_size`
/// is the length of the tick drawn from a ramp or a row of steps to each of
/// its values. A legend drawn along the page, under its plot or standing by
/// itself, has its box centred on the band's height ([`Self::boxed`]); one at
/// a plot's right has it at the top of its share of the band
/// ([`Self::at_right`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LegendOptions {
    /// `columns:`, at least one.
    pub columns: Option<usize>,
    /// `width:`, in points.
    pub width: Option<f32>,
    /// `height:`, in points.
    pub height: Option<f32>,
    /// `tickSize:`, in points.
    pub tick_size: Option<f32>,
    /// `marginLeft:`, in points.
    pub margin_left: Option<f32>,
    /// `marginRight:`, in points.
    pub margin_right: Option<f32>,
    /// `marginTop:`, in points.
    pub margin_top: Option<f32>,
    /// `marginBottom:`, in points.
    pub margin_bottom: Option<f32>,
    /// How the plot has the legend's values written.
    pub words: LegendWords,
}

/// How a ramp's or steps' values are written: what the plot's `colorPercent` and
/// `colorTickFormat`, or its `opacityPercent` and `opacityTickFormat`, say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LegendWords {
    /// A value of 0.5 reads 50.
    pub percent: bool,
    /// The number format, in place of whole numbers bare and the rest to two
    /// places.
    pub format: Option<NumberFormat>,
}

impl LegendWords {
    /// What `plot` says of the values on its legend for `channel`. A format for
    /// dates has no date to write on a ramp of numbers and is passed over.
    #[must_use]
    pub fn of(
        plot: &PlotNode,
        params: &IndexMap<String, ParamNode>,
        channel: LegendChannel,
    ) -> Self {
        let prefix = match channel {
            LegendChannel::Color => "color",
            LegendChannel::Opacity => "opacity",
            LegendChannel::Symbol => return Self::default(),
        };
        let settings = read_ramp_settings(plot, params, prefix);
        Self {
            percent: settings.scale.percent,
            format: match settings.tick_format {
                Some(AxisFormat::Number(format)) => Some(format),
                _ => None,
            },
        }
    }

    /// `value` as the legend writes it.
    #[must_use]
    pub fn text(&self, value: f64) -> String {
        // Times a hundred and no further: 0.07 reads 7, not 7.00.
        let value = if self.percent {
            (value * 1e12).round() / 1e10
        } else {
            value
        };
        match &self.format {
            Some(format) => format.format(value),
            None => super::format_domain(value),
        }
    }

    /// `name`, the legend's own for a column, with `(%)` after it in percent.
    pub(super) fn named(&self, name: &str) -> String {
        if self.percent {
            format!("{name} (%)")
        } else {
            name.to_string()
        }
    }
}

impl LegendOptions {
    /// The options `legend` writes. A value that is no number, a negative one
    /// and a `$param` are read as not written.
    #[must_use]
    pub fn of(legend: &LegendNode) -> Self {
        let number = |key: &str| match legend.options.get(key) {
            Some(ValueOrParamRef::Value(SpecValue::Integer(n))) => Some(*n as f32),
            Some(ValueOrParamRef::Value(SpecValue::Float(f))) if f.is_finite() => Some(*f as f32),
            _ => None,
        };
        let positive = |key: &str| number(key).filter(|v| *v > 0.0);
        let unsigned = |key: &str| number(key).filter(|v| *v >= 0.0);
        Self {
            columns: positive("columns").map(|n| (n as usize).max(1)),
            width: positive("width"),
            height: positive("height"),
            tick_size: unsigned("tickSize"),
            margin_left: unsigned("marginLeft"),
            margin_right: unsigned("marginRight"),
            margin_top: unsigned("marginTop"),
            margin_bottom: unsigned("marginBottom"),
            words: LegendWords::default(),
        }
    }

    /// `rect` as the box the options ask for: no wider than `width` and no
    /// taller than `height`, kept at `rect`'s left and centred on its height,
    /// with each margin taken off its side. With none of them written it is
    /// `rect`.
    #[must_use]
    pub fn boxed(&self, rect: egui::Rect) -> egui::Rect {
        let sides = [
            self.width,
            self.height,
            self.margin_left,
            self.margin_right,
            self.margin_top,
            self.margin_bottom,
        ];
        if sides.iter().all(Option::is_none) {
            return rect;
        }
        let width = self.width.map_or(rect.width(), |w| w.min(rect.width()));
        let height = self.height.map_or(rect.height(), |h| h.min(rect.height()));
        let top = rect.center().y - height / 2.0;
        let left = rect.left() + self.margin_left.unwrap_or(0.0);
        let right = rect.left() + width - self.margin_right.unwrap_or(0.0);
        let top_in = top + self.margin_top.unwrap_or(0.0);
        let bottom = top + height - self.margin_bottom.unwrap_or(0.0);
        egui::Rect::from_min_max(
            egui::pos2(left, top_in),
            egui::pos2(right.max(left), bottom.max(top_in)),
        )
    }

    /// `share`, the part of the band at a plot's right a legend is offered,
    /// as the box the options ask for: no wider than `width` and no taller
    /// than `height`, kept at `share`'s top left, with each margin taken off
    /// its side. With none of them written it is `share`.
    #[must_use]
    pub fn at_right(&self, share: egui::Rect) -> egui::Rect {
        let sides = [
            self.width,
            self.height,
            self.margin_left,
            self.margin_right,
            self.margin_top,
            self.margin_bottom,
        ];
        if sides.iter().all(Option::is_none) {
            return share;
        }
        let width = self.width.map_or(share.width(), |w| w.min(share.width()));
        let height = self
            .height
            .map_or(share.height(), |h| h.min(share.height()));
        let left = share.left() + self.margin_left.unwrap_or(0.0);
        let top = share.top() + self.margin_top.unwrap_or(0.0);
        let right = share.left() + width - self.margin_right.unwrap_or(0.0);
        let bottom = share.top() + height - self.margin_bottom.unwrap_or(0.0);
        egui::Rect::from_min_max(
            egui::pos2(left.min(share.right()), top.min(share.bottom())),
            egui::pos2(
                right.max(left).min(share.right()),
                bottom.max(top).min(share.bottom()),
            ),
        )
    }
}

/// One legend a plot draws: the channel it is for, the legend of the file that
/// governs it, what it shows and what it is named.
#[derive(Clone, Debug, PartialEq)]
pub struct PlotLegend {
    /// The channel.
    pub channel: LegendChannel,
    /// The component path of the legend that governs this one: its `label:`
    /// and options are the ones read. One in a plot has the path of the plot's
    /// item (`<plot>/plot[<index>]`), which is the path a legend's binding to a
    /// selection carries.
    pub path: Option<String>,
    /// What the legend shows.
    pub spec: LegendSpec,
    /// The name drawn over or beside it, when it has one.
    pub name: Option<String>,
    /// The legend's own options.
    pub options: LegendOptions,
}

/// What a plot's handle holds of its legends beside the colour legend's
/// placement: the legend of the file that governs the colour legend, the
/// opacity and symbol legends the plot draws at its right, and what its rows
/// say of the opacity and symbol channels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlotLegends {
    /// The component path of the legend that governs the plot's colour legend.
    pub colour_path: Option<String>,
    /// That legend's options.
    pub colour_options: LegendOptions,
    /// The opacity and symbol legends the plot draws at its right, in that
    /// order. Set by `declare_legends`, empty until then.
    pub others: Vec<PlotLegend>,
    /// The opacity column of the first mark drawn that has one, and the two
    /// values its marks are clear and solid at. Read when the file holds an
    /// opacity legend that could be the plot's (`could_govern`).
    pub opacity_data: Option<(String, (f64, f64))>,
    /// The different values of the plot's symbol column over the rows drawn,
    /// when the rows hold that column. Read when the file holds a symbol
    /// legend that could be the plot's.
    pub symbol_data: Option<Vec<String>>,
}

/// A legend drawn where it stands on the page, in a box of its own: one of a
/// plot that holds no mark, which has no band beside it or under it.
#[derive(Clone, Debug, PartialEq)]
pub struct PageLegend {
    /// The legend.
    pub legend: PlotLegend,
    /// The component path of the plot whose scale it shows.
    pub plot_path: String,
    /// Its box on the page plane.
    pub rect: Rect,
}

/// A part of a drawn legend a pointer can be over.
#[derive(Clone, Debug, PartialEq)]
pub enum LegendPart {
    /// One row of a list: the swatch or shape and its label. `index` is the
    /// row's place in the legend's entries.
    Entry {
        /// The entry's index.
        index: usize,
        /// What the row covers.
        rect: egui::Rect,
    },
    /// A ramp. The domain's low end is at the ramp's left when `horizontal`
    /// and at its foot otherwise.
    Ramp {
        /// What of the ramp a pointer can be over: the ramp, cut at the room
        /// it was drawn in.
        rect: egui::Rect,
        /// The whole ramp, which its values are read along, however much of
        /// it the room shows.
        whole: egui::Rect,
        /// Whether the ramp runs along the page.
        horizontal: bool,
    },
    /// One block of a stepped legend. `index` counts from the lowest step.
    Step {
        /// The step's index.
        index: usize,
        /// The block.
        rect: egui::Rect,
    },
}

/// One legend as it was drawn: which legend of which plot, where, and the
/// parts of it a pointer can be over.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawnLegend {
    /// The index of the plot in the composition's plots, `None` for the legend
    /// of a plot that holds no mark, which the composition places no chart for.
    pub plot: Option<usize>,
    /// The plot's component path.
    pub plot_path: String,
    /// The legend, with the path of the legend of the file that governs it.
    pub legend: PlotLegend,
    /// What the block covers, cut at the room it was drawn in.
    pub rect: egui::Rect,
    /// The rows, ramp or steps drawn, each cut at the same room. A part that
    /// was not drawn, or that the room cut away whole, is not listed.
    pub parts: Vec<LegendPart>,
}

/// The ink an opacity ramp is drawn in and a shape with no colour of its own
/// wears: the ink of the legend's own labels, for the mode the page is in.
#[must_use]
pub fn legend_ink(mode: Mode) -> [f32; 4] {
    let ink = crate::design::to_color32(semantic(mode.is_dark()).text.secondary);
    let part = |v: u8| f32::from(v) / 255.0;
    [part(ink.r()), part(ink.g()), part(ink.b()), part(ink.a())]
}

/// The opacity legend of `plot`: a ramp of `ink` from the opacity the domain's
/// low end is drawn at to the one its high end is.
///
/// The legend is the plot's own opacity scale ([`OpacityScale`]), which its
/// marks are drawn through, over the plot's `opacityDomain` and otherwise
/// over `data`, the two values the rows drawn are clear and solid at. The
/// opacities are the plot's `opacityRange`, and 0 to 1 without one.
/// `opacityScale: log` gives a ramp with a label at each power of ten,
/// `quantize` gives steps, a scale the plot's other settings bend gives that
/// scale's ramp, and any other gives the ramp with its two ends. `None` for a
/// plot with neither a domain nor rows to read one from.
#[must_use]
pub fn opacity_legend(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    data: Option<(f64, f64)>,
    ink: [f32; 4],
) -> Option<LegendSpec> {
    let written = OpacityScale::of_plot(plot, params);
    let (min, max) = written.domain().or(data)?;
    let scale = written.over((min, max), ink);
    match &scale {
        Scale::LogSequential { stops, .. } => Some(LegendSpec::Log {
            min,
            max,
            ticks: scale.log_decades(),
            stops: stops.clone(),
        }),
        Scale::Ramp(ramp) => Some(LegendSpec::curved(ramp)),
        Scale::Quantized { colours, .. } => Some(LegendSpec::Steps {
            colours: colours.clone(),
            edges: scale.step_edges()?,
        }),
        Scale::Sequential { stops, .. } => Some(LegendSpec::Sequential {
            min,
            max,
            stops: stops.clone(),
        }),
        _ => None,
    }
}

/// Whether the dots of `plot` that take a shape are filled in: whether the
/// first mark that sets `symbol:` fills its shape, as the renderer that draws
/// it decides ([`brightfield_render::mark::mark_is_filled`]): it does unless
/// it names a stroke and no fill. A plot with no mark among them has the
/// outlined shapes, as in Observable Plot.
fn symbols_filled(plot: &PlotNode, params: &IndexMap<String, ParamNode>) -> bool {
    plot.items
        .iter()
        .find_map(|item| match item {
            Component::Mark(mark) if mark.options.contains_key("symbol") => {
                let map = brightfield_render::channel::ChannelMap::from_mark_in_spec(
                    mark,
                    Some(plot),
                    params,
                );
                Some(brightfield_render::mark::mark_is_filled(
                    &map,
                    brightfield_render::ink::ChartInk::LIGHT,
                ))
            }
            _ => None,
        })
        .unwrap_or(false)
}

/// The symbol legend of `plot`: a row for each name of the symbol scale's
/// domain, with the shape that name's dots are drawn as.
///
/// The domain is the plot's `symbolDomain`, and otherwise `data`, the
/// different values of its symbol column. The shapes are the plot's
/// `symbolRange` when each of its entries names one, and otherwise Observable
/// Plot's own: its filled shapes when the marks are filled and its outlined
/// ones when they are not ([`Symbol::FILLED`], [`Symbol::OUTLINED`]), each
/// taken in turn and started again when the names outnumber them. `colours` is
/// the plot's colour scale when the column that picks the shape picks the
/// colour too, and gives each row its colour. `None` for a plot with no
/// domain and no values.
#[must_use]
pub fn symbol_legend(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    data: Option<&[String]>,
    colours: Option<&Scale>,
) -> Option<LegendSpec> {
    let written = match literal_attribute(plot, params, "symbolDomain") {
        Some(SpecValue::Array(items)) => items
            .iter()
            .map(|item| match item {
                SpecValue::String(name) => Some(name.clone()),
                SpecValue::Integer(n) => Some(n.to_string()),
                SpecValue::Float(f) => Some(f.to_string()),
                SpecValue::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .collect::<Option<Vec<String>>>(),
        _ => None,
    };
    if read_ramp_settings(plot, params, "symbol").identity {
        // The column names its own shapes, so each stands beside its name, and
        // one that is no shape is not drawn.
        let filled = symbols_filled(plot, params);
        let entries: Vec<_> = data?
            .iter()
            .filter_map(|name| {
                let symbol = Symbol::from_wire(name)?;
                Some(SymbolEntry {
                    colour: colours.and_then(|scale| scale.map_colour(name)),
                    symbol,
                    filled: filled && !symbol.is_lines(),
                    label: name.clone(),
                })
            })
            .collect();
        return (!entries.is_empty()).then_some(LegendSpec::Symbols { entries });
    }
    let names = written
        .or_else(|| data.map(<[String]>::to_vec))
        .filter(|names| !names.is_empty())?;
    let filled = symbols_filled(plot, params);
    let own: &[Symbol] = if filled {
        &Symbol::FILLED
    } else {
        &Symbol::OUTLINED
    };
    let written_shapes = match literal_attribute(plot, params, "symbolRange") {
        Some(SpecValue::Array(items)) => items
            .iter()
            .map(|item| match item {
                SpecValue::String(name) => Symbol::from_wire(name),
                _ => None,
            })
            .collect::<Option<Vec<Symbol>>>()
            .filter(|shapes| !shapes.is_empty()),
        _ => None,
    };
    let shapes = written_shapes.as_deref().unwrap_or(own);
    Some(LegendSpec::Symbols {
        entries: names
            .into_iter()
            .enumerate()
            .map(|(i, label)| {
                let symbol = shapes[i % shapes.len()];
                SymbolEntry {
                    colour: colours.and_then(|scale| scale.map_colour(&label)),
                    symbol,
                    filled: filled && !symbol.is_lines(),
                    label,
                }
            })
            .collect(),
    })
}

/// Whether the file holds a legend on `channel` that could be `plot`'s: one in
/// the plot's own list, or one standing by itself, which may name the plot by
/// `for:` or mean the file's one plot. `standalone` is the file's legends that
/// stand by themselves ([`collect_legend_nodes`]).
///
/// The composition asks before it reads a plot's rows for what a legend on
/// the channel would show, and `declare_legends` then decides which legend,
/// if any, is the plot's. A page that passes here and is given no legend has
/// read rows it did not need; one that fails here has no legend to give.
pub(crate) fn could_govern(
    plot: Option<&PlotNode>,
    standalone: &[(String, &LegendNode)],
    channel: LegendChannel,
) -> bool {
    standalone
        .iter()
        .any(|(_, legend)| legend.channel == channel)
        || plot.is_some_and(|plot| {
            plot.items
                .iter()
                .any(|item| matches!(item, Component::Legend(legend) if legend.channel == channel))
        })
}

/// The colour scale a plot's own keys describe, with no rows read: its
/// `colorDomain` on the scale its `colorScale` names, in its `colorScheme` or
/// `colorRange`. A list of names is a categorical scale in the page's palette,
/// and two numbers are the ends of a ramp: about a pivot for `diverging`,
/// along the logarithm for `log`, in steps for `quantize` and `quantile`, and
/// straight for any other name, as a plot with rows draws them. A
/// `colorRange` gives a `quantile` scale's steps their colours in place of the
/// scheme's. `None` for a plot whose `colorDomain` is neither.
fn declared_colour_scales(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    ink: ChartInk,
) -> Option<ScaleSet> {
    let written = ColourOverride::of_plot(plot, params);
    let scheme = resolve_colour_scheme_name(plot, params).and_then(SequentialScheme::from_wire);
    let ramp = scheme.unwrap_or_default().stops();
    let seed = if let Some(categories) = &written.categories {
        Scale::Colour {
            categories: categories.clone(),
            palette: ink.categorical.to_vec(),
        }
    } else {
        let (lo, hi) = written.domain?;
        if resolve_colour_scale_diverging(plot, params) {
            DivergingEnds::of(&written.ramp).scale(
                &[lo, hi],
                resolve_colour_pivot(plot, params).map(|pivot| pivot / written.ramp.shown()),
                diverging_stops(scheme, &ink),
            )?
        } else if resolve_colour_scale_log(plot, params) {
            Scale::log_sequential(&[lo, hi], ramp)?
        } else if resolve_colour_scale_quantile(plot, params) {
            // A written `colorRange` gives the steps their colours, sampled at
            // as many as there are steps, as it does for a plot with rows.
            // The override below has nothing to set on a stepped scale.
            let range = written.range.as_deref().filter(|range| range.len() >= 2);
            Scale::quantized(
                lo,
                hi,
                range.unwrap_or(&ramp),
                resolve_colour_steps(plot, params).unwrap_or(DEFAULT_QUANTILE_STEPS),
            )
        } else {
            Scale::Sequential {
                domain_min: lo,
                domain_max: hi,
                stops: ramp,
            }
        }
    };
    let mut scales = ScaleSet::in_ink(ink);
    scales.insert(Channel::Fill, seed);
    apply_colour_override(&mut scales, &written);
    apply_ramp_settings(&mut scales, &written);
    if resolve_colour_reverse(plot, params) {
        if let Some(reversed) = scales.get(Channel::Fill).map(Scale::colour_reversed) {
            scales.insert(Channel::Fill, reversed);
        }
    }
    Some(scales)
}

/// The colour legend a plot's own keys describe, with no rows read
/// (`declared_colour_scales`). How a plot that holds no mark shows a colour
/// scale it sets the domain of.
#[must_use]
pub fn declared_colour_legend(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    ink: ChartInk,
) -> Option<LegendSpec> {
    LegendSpec::from_scales(&declared_colour_scales(plot, params, ink)?)
}

/// The legends of `spec` that are drawn where they stand: those of each plot
/// that holds legends and no mark, and each standalone legend for such a plot
/// ([`page_legends_with`]), with what each shows read from the plot's own
/// keys. A legend whose plot sets no domain for its channel shows nothing and
/// is left out.
///
/// A legend's name is its `label:`, and for a colour legend without one the
/// plot's `colorLabel`, for an opacity legend its `opacityLabel`. There is no column to name it after.
#[must_use]
pub(crate) fn page_legends(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
    mode: Mode,
) -> Vec<PageLegend> {
    let placed = page_legends_with(spec, viewport, title_height);
    if placed.is_empty() {
        return Vec::new();
    }
    let standalone = collect_legend_nodes(spec);
    let ink = ChartInk::for_mode(mode.is_dark());
    placed
        .into_iter()
        .filter_map(|at| {
            let plot = plot_at_path(spec, &at.plot_path)?;
            let node = match standalone.iter().find(|(path, _)| *path == at.path) {
                Some((_, node)) => *node,
                None => {
                    let index: usize = at
                        .path
                        .strip_prefix(at.plot_path.as_str())?
                        .strip_prefix("/plot[")?
                        .strip_suffix(']')?
                        .parse()
                        .ok()?;
                    match plot.items.get(index)? {
                        Component::Legend(node) => node,
                        _ => return None,
                    }
                }
            };
            let shown = match node.channel {
                LegendChannel::Color => declared_colour_legend(plot, &spec.params, ink),
                LegendChannel::Opacity => {
                    opacity_legend(plot, &spec.params, None, legend_ink(mode))
                }
                LegendChannel::Symbol => symbol_legend(plot, &spec.params, None, None),
            }?;
            let name = match legend_label_of(node) {
                AxisTitle::Override(label) => Some(label),
                AxisTitle::Suppress => None,
                AxisTitle::Derive if node.channel == LegendChannel::Color => {
                    match resolve_colour_label(plot) {
                        AxisTitle::Override(label) => Some(label),
                        _ => None,
                    }
                }
                AxisTitle::Derive if node.channel == LegendChannel::Opacity => {
                    match resolve_opacity_label(plot) {
                        AxisTitle::Override(label) => Some(label),
                        _ => None,
                    }
                }
                AxisTitle::Derive => None,
            };
            Some(PageLegend {
                legend: PlotLegend {
                    channel: node.channel,
                    path: Some(at.path),
                    spec: shown,
                    name,
                    options: LegendOptions {
                        words: LegendWords::of(plot, &spec.params, node.channel),
                        ..LegendOptions::of(node)
                    },
                },
                plot_path: at.plot_path,
                rect: at.rect,
            })
        })
        .collect()
}

/// The stroke an outlined shape is drawn with, in points: Observable Plot's
/// own for a dot.
const SYMBOL_STROKE: f32 = 1.5;

/// Draw `symbol` centred in `cell`, a swatch's square, in `colour`: filled in
/// when `filled`, and outlined otherwise.
///
/// The shape is the one a dot of that symbol takes
/// ([`brightfield_render::symbol::symbol_path`]), at a radius that keeps an
/// outline inside the square. A filled shape is laid down as triangles about
/// its centre, which every one of the shapes can be seen whole from, so a
/// star or a cross fills without a hole.
pub(crate) fn paint_symbol(
    painter: &egui::Painter,
    cell: egui::Rect,
    symbol: Symbol,
    filled: bool,
    colour: egui::Color32,
) {
    let centre = cell.center();
    let radius = f64::from(cell.width().min(cell.height())) * 0.375;
    let mut outlines: Vec<(Vec<egui::Pos2>, bool)> = Vec::new();
    let at = |p: kurbo::Point| egui::pos2(centre.x + p.x as f32, centre.y + p.y as f32);
    kurbo::flatten(symbol_path(symbol, radius), 0.05, |el| match el {
        kurbo::PathEl::MoveTo(p) => outlines.push((vec![at(p)], false)),
        kurbo::PathEl::LineTo(p) => {
            if let Some((points, _)) = outlines.last_mut() {
                points.push(at(p));
            }
        }
        kurbo::PathEl::ClosePath => {
            if let Some((_, closed)) = outlines.last_mut() {
                *closed = true;
            }
        }
        kurbo::PathEl::QuadTo(..) | kurbo::PathEl::CurveTo(..) => {}
    });
    for (mut points, closed) in outlines {
        if closed && points.len() > 1 && points.first() == points.last() {
            points.pop();
        }
        if filled && closed && points.len() >= 3 {
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(centre, colour);
            for point in &points {
                mesh.colored_vertex(*point, colour);
            }
            let count = points.len() as u32;
            for i in 0..count {
                mesh.add_triangle(0, 1 + i, 1 + (i + 1) % count);
            }
            painter.add(egui::Shape::mesh(mesh));
            // A hairline round the fill, which the triangles leave unsmoothed.
            painter.add(egui::Shape::closed_line(
                points,
                egui::Stroke::new(0.5, colour),
            ));
        } else if closed {
            painter.add(egui::Shape::closed_line(
                points,
                egui::Stroke::new(SYMBOL_STROKE, colour),
            ));
        } else {
            painter.add(egui::Shape::line(
                points,
                egui::Stroke::new(SYMBOL_STROKE, colour),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        block_width_of, draw_page_legends, draw_right_legends, right_band_width_of,
        right_legends_of,
    };
    use super::*;
    use crate::pipeline::{compose_spec_str, Composed};
    use brightfield_spec::parse::{parse_spec, Format};

    const INK: [f32; 4] = [0.2, 0.4, 0.6, 1.0];

    /// The first plot of `source`, parsed, with the file's params.
    fn first_plot(source: &str) -> (PlotNode, IndexMap<String, ParamNode>) {
        let spec = parse_spec(source, Format::Yaml)
            .expect("the spec parses")
            .spec;
        let plot = brightfield_spec::layout::collect_plot_nodes(&spec)
            .first()
            .map(|(_, plot)| (*plot).clone())
            .expect("a plot");
        (plot, spec.params)
    }

    /// A plot with no mark and these attributes.
    fn bare(attributes: &str) -> (PlotNode, IndexMap<String, ParamNode>) {
        first_plot(&format!("plot:\n  - legend: opacity\n{attributes}"))
    }

    fn opacity(attributes: &str, data: Option<(f64, f64)>) -> Option<LegendSpec> {
        let (plot, params) = bare(attributes);
        opacity_legend(&plot, &params, data, INK)
    }

    fn alphas(stops: &[[f32; 4]]) -> Vec<f32> {
        stops
            .iter()
            .map(|stop| {
                assert_eq!(stop[..3], INK[..3], "the ramp is the ink's colour");
                stop[3]
            })
            .collect()
    }

    /// An opacity legend is a ramp of the ink over the plot's domain, clear at
    /// the low end and solid at the high one: the domain the plot writes, and
    /// the one its rows give when it writes none.
    #[test]
    fn an_opacity_legend_is_a_ramp_of_ink_over_the_plots_domain() {
        let Some(LegendSpec::Sequential { min, max, stops }) =
            opacity("opacityDomain: [0, 100]\n", None)
        else {
            panic!("a written domain draws a ramp");
        };
        assert_eq!((min, max), (0.0, 100.0));
        assert_eq!(alphas(&stops), vec![0.0, 1.0]);

        // The rows give the domain when the plot writes none, and the plot's
        // own wins when it writes one.
        assert_eq!(
            opacity("", Some((0.0, 7.5))),
            Some(LegendSpec::Sequential {
                min: 0.0,
                max: 7.5,
                stops,
            })
        );
        let Some(LegendSpec::Sequential { min, max, .. }) =
            opacity("opacityDomain: [0, 100]\n", Some((0.0, 7.5)))
        else {
            panic!("a written domain draws a ramp");
        };
        assert_eq!((min, max), (0.0, 100.0));

        // Neither a domain nor rows: nothing to show.
        assert_eq!(opacity("", None), None);
        // A domain that is no two numbers low first is no domain.
        assert_eq!(opacity("opacityDomain: [5, 1]\n", None), None);
    }

    /// The ramp runs between the opacities `opacityRange` writes.
    #[test]
    fn an_opacity_legend_runs_between_the_opacities_the_plot_writes() {
        let Some(LegendSpec::Sequential { stops, .. }) = opacity(
            "opacityDomain: [0, 100]\nopacityRange: [0.25, 0.75]\n",
            None,
        ) else {
            panic!("a ramp");
        };
        assert_eq!(alphas(&stops), vec![0.25, 0.75]);
    }

    /// `opacityScale: log` labels each power of ten, `quantize` draws steps,
    /// and a domain a param holds is read as the param stands.
    #[test]
    fn an_opacity_legend_follows_the_scale_the_plot_names() {
        let Some(LegendSpec::Log {
            min, max, ticks, ..
        }) = opacity("opacityScale: log\nopacityDomain: [1, 1000]\n", None)
        else {
            panic!("a log ramp");
        };
        assert_eq!((min, max), (1.0, 1000.0));
        assert_eq!(ticks, vec![10.0, 100.0]);

        let Some(LegendSpec::Steps { colours, edges }) =
            opacity("opacityScale: quantize\nopacityDomain: [0, 100]\n", None)
        else {
            panic!("steps");
        };
        assert_eq!(alphas(&colours), vec![0.0, 0.25, 0.5, 0.75, 1.0]);
        assert_eq!(edges, vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);

        let (plot, params) = first_plot(
            "params:\n  ends: [0, 50]\nplot:\n  - legend: opacity\nopacityDomain: $ends\n",
        );
        let Some(LegendSpec::Sequential { max, .. }) = opacity_legend(&plot, &params, None, INK)
        else {
            panic!("a ramp");
        };
        assert_eq!(max, 50.0);
    }

    /// How solid `legend` shows `value`, 0 to 1: the alpha of its ramp or its
    /// step there, over the ink's own.
    fn legend_alpha(legend: &LegendSpec, value: f64) -> f32 {
        let scale = match legend.clone() {
            LegendSpec::Sequential { min, max, stops } => Scale::Sequential {
                domain_min: min,
                domain_max: max,
                stops,
            },
            LegendSpec::Log {
                min, max, stops, ..
            } => Scale::LogSequential {
                domain_min: min,
                domain_max: max,
                stops,
            },
            LegendSpec::Steps { colours, edges } => Scale::Quantized {
                domain_min: edges[0],
                domain_max: edges[edges.len() - 1],
                colours,
            },
            other => panic!("not an opacity legend: {other:?}"),
        };
        scale.map_continuous(value)[3] / INK[3]
    }

    /// A plot's opacity legend and its marks read one scale: at each value a
    /// row holds, the legend's ramp is as solid as the mark is drawn, whichever
    /// of `opacity`, `fillOpacity` and `strokeOpacity` holds the column. That
    /// holds with no key written, and with a domain that is not the rows'
    /// own, a range, a logarithm and steps.
    #[test]
    fn an_opacity_legend_is_as_solid_at_a_value_as_the_mark_drawn_there() {
        use arrow::array::Float64Array;
        use arrow::datatypes::{DataType, Field, Schema};
        use arrow::record_batch::RecordBatch;
        use brightfield_render::channel::ChannelMap;
        use std::sync::Arc;

        let weights = [0.5, 5.0, 12.5, 25.0, 60.0, 100.0];
        let batch = RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("w", DataType::Float64, false)])),
            vec![Arc::new(Float64Array::from(weights.to_vec()))],
        )
        .expect("a batch");
        for keys in [
            "",
            "opacityDomain: [0, 25]\n",
            "opacityDomain: [0, 200]\nopacityRange: [0.25, 0.75]\n",
            "opacityRange: [0.1, 0.9]\n",
            "opacityDomain: [0.1, 1000]\nopacityScale: log\n",
            "opacityScale: log\n",
            "opacityDomain: [0, 100]\nopacityScale: quantize\n",
            "opacityDomain: [0, 100]\nopacityRange: [0.2, 0.5, 1]\nopacityScale: quantize\n",
            "params:\n  ends: [0, 50]\nopacityDomain: $ends\n",
        ] {
            for option in ["opacity", "fillOpacity", "strokeOpacity"] {
                let spec = parse_spec(
                &format!(
                    "data:\n  t: {{ file: t.csv }}\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    x: w\n    y: w\n    {option}: w\n  - legend: opacity\n{keys}"
                ),
                Format::Yaml,
            )
            .expect("the spec parses")
            .spec;
                let plot = brightfield_spec::layout::collect_plot_nodes(&spec)[0].1;
                let Component::Mark(mark) = &plot.items[0] else {
                    panic!("a mark");
                };
                let map = ChannelMap::from_mark_in_spec(mark, Some(plot), &spec.params);
                // What the composition hands the legend, and what the dots wear.
                let data = brightfield_render::mark::opacity_extent(&map, &batch);
                let legend =
                    opacity_legend(plot, &spec.params, data, INK).expect("an opacity legend");
                let drawn = brightfield_render::mark::opacity_alphas(&map, &batch)
                    .expect("the dots read an opacity column");
                for (value, alpha) in weights.iter().zip(drawn) {
                    let alpha = alpha.expect("a number");
                    let shown = legend_alpha(&legend, *value);
                    assert!(
                    (shown - alpha).abs() < 1e-5,
                    "{option} {keys:?} at {value}: the legend shows {shown}, the dot is drawn at {alpha}"
                );
                }
            }
        }
    }

    fn shapes(legend: &Option<LegendSpec>) -> Vec<(&str, Symbol, bool)> {
        let Some(LegendSpec::Symbols { entries }) = legend else {
            panic!("no symbol legend: {legend:?}");
        };
        entries
            .iter()
            .map(|e| (e.label.as_str(), e.symbol, e.filled))
            .collect()
    }

    /// A symbol legend gives each name of the domain its shape: the outlined
    /// shapes in turn for a plot with no filled mark, the filled ones for a
    /// plot whose marks are filled, and the plot's own when it writes them.
    #[test]
    fn a_symbol_legend_gives_each_name_its_shape() {
        let (plot, params) =
            first_plot("plot:\n  - legend: symbol\nsymbolDomain: [a, b, c, d, e, f, g, h]\n");
        let legend = symbol_legend(&plot, &params, None, None);
        let got = shapes(&legend);
        let names: Vec<&str> = got.iter().map(|(name, _, _)| *name).collect();
        assert_eq!(names, ["a", "b", "c", "d", "e", "f", "g", "h"]);
        let drawn: Vec<Symbol> = got.iter().map(|(_, symbol, _)| *symbol).collect();
        // Seven outlined shapes, then the first again.
        assert_eq!(drawn[..7], Symbol::OUTLINED);
        assert_eq!(drawn[7], Symbol::OUTLINED[0]);
        assert!(got.iter().all(|(_, _, filled)| !filled));

        let marked = |paint: &str| {
            first_plot(&format!(
                "data:\n  t: {{ file: t.csv }}\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    {paint}\n    symbol: k\n  - legend: symbol\n"
            ))
        };
        let values = ["p".to_string(), "q".to_string()];
        let (plot, params) = marked("fill: k");
        let legend = symbol_legend(&plot, &params, Some(&values), None);
        assert_eq!(
            shapes(&legend),
            vec![
                ("p", Symbol::FILLED[0], true),
                ("q", Symbol::FILLED[1], true)
            ]
        );
        let (plot, params) = marked("stroke: k");
        let legend = symbol_legend(&plot, &params, Some(&values), None);
        assert_eq!(
            shapes(&legend),
            vec![
                ("p", Symbol::OUTLINED[0], false),
                ("q", Symbol::OUTLINED[1], false)
            ]
        );

        // A dot that names no stroke is drawn filled in, with or without a
        // fill of its own, and one that names a stroke and no fill is a ring.
        for (paint, filled) in [("r: 3", true), ("fill: none\n    stroke: black", false)] {
            let (plot, params) = marked(paint);
            let legend = symbol_legend(&plot, &params, Some(&values), None);
            let own = if filled {
                Symbol::FILLED
            } else {
                Symbol::OUTLINED
            };
            assert_eq!(
                shapes(&legend),
                vec![("p", own[0], filled), ("q", own[1], filled)],
                "{paint}"
            );
        }

        // The plot's own shapes, and a shape made of lines is never filled in.
        let (plot, params) = first_plot(
            "data:\n  t: { file: t.csv }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    fill: k\n    symbol: k\n  - legend: symbol\nsymbolRange: [star, plus]\n",
        );
        let legend = symbol_legend(&plot, &params, Some(&values), None);
        assert_eq!(
            shapes(&legend),
            vec![("p", Symbol::Star, true), ("q", Symbol::Plus, false)]
        );

        // No domain and no values: nothing to show.
        let (plot, params) = first_plot("plot:\n  - legend: symbol\n");
        assert_eq!(symbol_legend(&plot, &params, None, None), None);
    }

    /// A row takes the colour its name has on the colour scale handed in, and
    /// none when there is no such scale.
    #[test]
    fn a_symbol_row_wears_its_names_colour() {
        let (plot, params) = first_plot("plot:\n  - legend: symbol\nsymbolDomain: [a, b]\n");
        let scale = Scale::Colour {
            categories: vec!["a".into(), "b".into()],
            palette: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]],
        };
        let Some(LegendSpec::Symbols { entries }) =
            symbol_legend(&plot, &params, None, Some(&scale))
        else {
            panic!("a symbol legend");
        };
        assert_eq!(entries[0].colour, Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(entries[1].colour, Some([0.0, 1.0, 0.0, 1.0]));
        let Some(LegendSpec::Symbols { entries }) = symbol_legend(&plot, &params, None, None)
        else {
            panic!("a symbol legend");
        };
        assert!(entries.iter().all(|e| e.colour.is_none()));
    }

    /// A legend's options are read off its node, and a value that is no
    /// number is read as not written.
    #[test]
    fn a_legends_options_are_read_off_its_node() {
        let spec = parse_spec(
            "plot:\n  - legend: color\n    columns: 2\n    width: 200\n    height: 30\n    tickSize: 4\n    marginLeft: 5\n    marginRight: 6\n    marginTop: 1\n    marginBottom: 2\n  - legend: opacity\n    columns: many\n    width: -4\n",
            Format::Yaml,
        )
        .expect("the spec parses")
        .spec;
        let plot = brightfield_spec::layout::collect_plot_nodes(&spec)[0].1;
        let options: Vec<LegendOptions> = plot
            .items
            .iter()
            .filter_map(|item| match item {
                Component::Legend(legend) => Some(LegendOptions::of(legend)),
                _ => None,
            })
            .collect();
        assert_eq!(
            options[0],
            LegendOptions {
                columns: Some(2),
                width: Some(200.0),
                height: Some(30.0),
                tick_size: Some(4.0),
                margin_left: Some(5.0),
                margin_right: Some(6.0),
                margin_top: Some(1.0),
                margin_bottom: Some(2.0),
                words: LegendWords::default(),
            }
        );
        assert_eq!(options[1], LegendOptions::default());

        // The box the options ask for: the width and height, centred on the
        // band's height, less each margin. With none written, the band.
        let band = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(300.0, 44.0));
        assert_eq!(LegendOptions::default().boxed(band), band);
        assert_eq!(
            options[0].boxed(band),
            egui::Rect::from_min_max(egui::pos2(15.0, 28.0), egui::pos2(204.0, 55.0))
        );
    }

    /// Mosaic's own page of legends, cut to one of each kind: plots that hold
    /// a legend and no mark, each setting a domain, with a second legend
    /// beside each plot and for it.
    const DOMAINS_ALONE: &str = "\
params:
  names: [foo, bar, baz]
plotDefaults:
  margin: 0
  width: 0
  height: 20
vconcat:
- hconcat:
  - plot:
    - legend: color
      label: Swatches
    name: swatches
    colorScale: categorical
    colorDomain: $names
  - hspace: 35
  - legend: color
    for: swatches
    label: Swatches (External)
- hconcat:
  - plot:
    - legend: symbol
      label: Shapes
    name: shapes
    symbolDomain: $names
  - hspace: 35
  - legend: symbol
    for: shapes
- hconcat:
  - plot:
    - legend: opacity
      label: Opacity
    name: opacity
    opacityDomain: [0, 100]
  - hspace: 35
  - legend: opacity
    for: opacity
- hconcat:
  - plot:
    - legend: color
    name: ramp
    colorDomain: [0, 100]
  - hspace: 35
  - legend: color
    for: ramp
    label: Ramp (External)
";

    fn frame() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        }
    }

    fn overlap(a: egui::Rect, b: egui::Rect) -> bool {
        a.intersect(b).is_positive()
    }

    /// A plot that holds legends and no mark draws them from the domain it
    /// sets, with no rows read: the colour legend's names in the page's
    /// palette or its ramp over the two ends, the symbol legend's shapes, the
    /// opacity legend's ramp. Each legend, in its plot or beside it, has a box
    /// of its own that no other overlaps, and is drawn in it.
    #[test]
    fn a_plot_with_no_mark_draws_its_legends_from_its_domain() {
        let composed = compose_spec_str(DOMAINS_ALONE, None).expect("the page composes");
        assert!(
            composed.plots.is_empty(),
            "no chart is placed for a plot with no mark"
        );
        let shown: Vec<(LegendChannel, Option<&str>, &str)> = composed
            .page_legends
            .iter()
            .map(|page| {
                (
                    page.legend.channel,
                    page.legend.name.as_deref(),
                    page.plot_path.as_str(),
                )
            })
            .collect();
        use LegendChannel::{Color, Opacity, Symbol as Shape};
        assert_eq!(
            shown,
            vec![
                (Color, Some("Swatches"), "root/vconcat[0]/hconcat[0]"),
                (
                    Color,
                    Some("Swatches (External)"),
                    "root/vconcat[0]/hconcat[0]"
                ),
                (Shape, Some("Shapes"), "root/vconcat[1]/hconcat[0]"),
                (Shape, None, "root/vconcat[1]/hconcat[0]"),
                (Opacity, Some("Opacity"), "root/vconcat[2]/hconcat[0]"),
                (Opacity, None, "root/vconcat[2]/hconcat[0]"),
                (Color, None, "root/vconcat[3]/hconcat[0]"),
                (Color, Some("Ramp (External)"), "root/vconcat[3]/hconcat[0]"),
            ]
        );
        let paths: Vec<Option<&str>> = composed
            .page_legends
            .iter()
            .map(|page| page.legend.path.as_deref())
            .collect();
        assert_eq!(paths[0], Some("root/vconcat[0]/hconcat[0]/plot[0]"));
        assert_eq!(paths[1], Some("root/vconcat[0]/hconcat[2]"));

        let palette = ChartInk::for_mode(composed.mode.is_dark()).categorical;
        let LegendSpec::Categorical { entries } = &composed.page_legends[0].legend.spec else {
            panic!("a list of names is a list of swatches");
        };
        let rows: Vec<(&str, [f32; 4])> = entries
            .iter()
            .map(|e| (e.label.as_str(), e.colour))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("foo", palette[0]),
                ("bar", palette[1]),
                ("baz", palette[2])
            ]
        );
        assert_eq!(
            composed.page_legends[2].legend.spec.labels(),
            ["foo", "bar", "baz"]
        );
        assert!(matches!(
            composed.page_legends[4].legend.spec,
            LegendSpec::Sequential { min, max, .. } if min == 0.0 && max == 100.0
        ));
        assert!(matches!(
            composed.page_legends[6].legend.spec,
            LegendSpec::Sequential { min, max, .. } if min == 0.0 && max == 100.0
        ));

        // The page holds each box, and no two overlap.
        let boxes: Vec<Rect> = composed.page_legends.iter().map(|page| page.rect).collect();
        for (i, a) in boxes.iter().enumerate() {
            assert!(a.width > 0.0 && a.height > 0.0, "box {i} is empty");
            assert!(
                a.x + a.width <= f64::from(composed.width)
                    && a.y + a.height <= f64::from(composed.height),
                "box {i} is off the page"
            );
            for (j, b) in boxes.iter().enumerate().skip(i + 1) {
                let apart = a.x + a.width <= b.x
                    || b.x + b.width <= a.x
                    || a.y + a.height <= b.y
                    || b.y + b.height <= a.y;
                assert!(apart, "boxes {i} and {j} overlap: {a:?} {b:?}");
            }
        }

        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        let _ = ctx.run_ui(frame(), |ui| {
            drawn = draw_page_legends(ui, egui::Pos2::ZERO, &composed);
        });
        assert_eq!(drawn.len(), 8);
        for (legend, page) in drawn.iter().zip(&composed.page_legends) {
            assert_eq!(legend.plot, None);
            assert_eq!(legend.legend, page.legend);
            assert!(
                !legend.parts.is_empty(),
                "{:?} drew nothing",
                page.legend.name
            );
            for part in &legend.parts {
                let (LegendPart::Entry { rect, .. }
                | LegendPart::Ramp { rect, .. }
                | LegendPart::Step { rect, .. }) = part;
                assert!(
                    legend.rect.contains_rect(*rect),
                    "a part lies outside its box"
                );
            }
        }
        // A list reports a row for each name, and a ramp reports itself.
        assert_eq!(drawn[0].parts.len(), 3);
        assert!(matches!(
            drawn[4].parts[..],
            [LegendPart::Ramp {
                horizontal: true,
                ..
            }]
        ));
    }

    /// A plot of dots that names one column for its colour, another for its
    /// opacity and the first again for its shape, with a legend for each.
    fn three_legends(legends: &str) -> (tempfile::TempDir, Composed) {
        let dir = tempfile::tempdir().expect("a temp directory");
        let mut csv = String::from("k,x,y,w\n");
        for (i, name) in ["Adelie", "Chinstrap", "Gentoo"].iter().enumerate() {
            for x in 0..4 {
                csv.push_str(&format!("{name},{x},{},{}\n", x + i, 10 * (x + i)));
            }
        }
        std::fs::write(dir.path().join("t.csv"), csv).expect("the data writes");
        let spec = format!(
            "data:\n  t: {{ file: t.csv }}\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    fill: k\n    opacity: w\n    symbol: k\n{legends}width: 640\nheight: 400\n"
        );
        let composed = compose_spec_str(&spec, Some(dir.path())).expect("the plot composes");
        (dir, composed)
    }

    /// A plot with a colour, an opacity and a symbol legend draws all three
    /// in its band, colour first, one under the other: no block overlaps
    /// another, each is inside the band, and each reports its own rows or
    /// ramp. The opacity ramp runs over the values the dots are clear and
    /// solid at, and each shape wears the colour its name has on the plot.
    #[test]
    fn the_legends_of_one_band_stand_one_under_the_other() {
        let (_dir, composed) =
            three_legends("  - legend: color\n  - legend: opacity\n  - legend: symbol\n");
        let plot = &composed.plots[0];
        let legends = right_legends_of(plot);
        let channels: Vec<LegendChannel> = legends.iter().map(|l| l.channel).collect();
        assert_eq!(
            channels,
            [
                LegendChannel::Color,
                LegendChannel::Opacity,
                LegendChannel::Symbol
            ]
        );
        let names: Vec<Option<&str>> = legends.iter().map(|l| l.name.as_deref()).collect();
        assert_eq!(names, [Some("k"), Some("w"), Some("k")]);
        let paths: Vec<Option<&str>> = legends.iter().map(|l| l.path.as_deref()).collect();
        assert_eq!(
            paths,
            [
                Some("root/plot[1]"),
                Some("root/plot[2]"),
                Some("root/plot[3]")
            ]
        );
        assert!(matches!(
            legends[1].spec,
            LegendSpec::Sequential { min, max, .. } if min == 0.0 && max == 50.0
        ));
        let colour = plot.scales.get(Channel::Fill).expect("a fill scale");
        let LegendSpec::Symbols { entries } = &legends[2].spec else {
            panic!("a symbol legend");
        };
        assert_eq!(entries.len(), 3);
        for (entry, shape) in entries.iter().zip(Symbol::FILLED) {
            assert_eq!(entry.symbol, shape);
            assert!(entry.filled);
            assert_eq!(
                entry.colour,
                colour.map_colour(&entry.label),
                "{}",
                entry.label
            );
        }

        let band = plot.legend_right.expect("the plot gave up a band");
        let band = egui::Rect::from_min_size(
            egui::pos2(band.x as f32, band.y as f32),
            egui::vec2(band.width as f32, band.height as f32),
        );
        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        let _ = ctx.run_ui(frame(), |ui| {
            drawn = draw_right_legends(ui, egui::Pos2::ZERO, &composed);
        });
        assert_eq!(drawn.len(), 3);
        for (i, a) in drawn.iter().enumerate() {
            assert_eq!(a.plot, Some(0));
            assert!(a.rect.is_positive(), "block {i} is empty");
            assert!(band.contains_rect(a.rect), "block {i} leaves the band");
            assert!(!a.parts.is_empty(), "block {i} reports nothing drawn");
            for b in &drawn[i + 1..] {
                assert!(!overlap(a.rect, b.rect), "{:?} over {:?}", a.rect, b.rect);
                assert!(
                    a.rect.bottom() <= b.rect.top(),
                    "the blocks are out of order"
                );
            }
        }
        assert_eq!(drawn[0].parts.len(), 3, "a row for each category");
        assert!(matches!(
            drawn[1].parts[..],
            [LegendPart::Ramp {
                horizontal: false,
                ..
            }]
        ));
        assert_eq!(drawn[2].parts.len(), 3, "a row for each shape");
    }

    /// A band too short for three blocks cuts each at its share and reports
    /// nothing outside the band.
    #[test]
    fn a_short_band_keeps_each_legend_inside_it() {
        let (_dir, mut composed) =
            three_legends("  - legend: color\n  - legend: opacity\n  - legend: symbol\n");
        let band = composed.plots[0]
            .legend_right
            .as_mut()
            .expect("the plot gave up a band");
        band.height = 60.0;
        let band = egui::Rect::from_min_size(
            egui::pos2(band.x as f32, band.y as f32),
            egui::vec2(band.width as f32, band.height as f32),
        );
        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        let _ = ctx.run_ui(frame(), |ui| {
            drawn = draw_right_legends(ui, egui::Pos2::ZERO, &composed);
        });
        assert!(!drawn.is_empty());
        for (i, a) in drawn.iter().enumerate() {
            assert!(band.contains_rect(a.rect), "block {i} leaves the band");
            for part in &a.parts {
                let (LegendPart::Entry { rect, .. }
                | LegendPart::Ramp { rect, .. }
                | LegendPart::Step { rect, .. }) = part;
                assert!(
                    band.contains_rect(*rect),
                    "a part of block {i} leaves the band"
                );
            }
            for b in &drawn[i + 1..] {
                assert!(!overlap(a.rect, b.rect));
            }
        }
    }

    /// A plot with a colour legend and no other is laid out as it was before
    /// a band could hold more: the band is as wide as that legend's own, and
    /// the one block drawn is the block that legend draws at the band's top
    /// in the band's whole room.
    #[test]
    fn a_plot_with_one_colour_legend_keeps_its_band_and_its_block() {
        let (_dir, composed) = three_legends("  - legend: color\n");
        let plot = &composed.plots[0];
        let legends = right_legends_of(plot);
        assert_eq!(legends.len(), 1);
        assert_eq!(legends[0].channel, LegendChannel::Color);
        let own = LegendSpec::of_plot(plot).expect("a colour legend");
        assert_eq!(legends[0].spec, own);
        let band = plot.legend_right.expect("the plot gave up a band");
        let gap = f64::from(meridian_design::spacing::CONTROL_GAP);
        assert_eq!(
            band.width + gap,
            f64::from(right_band_width_of(&own, Some("k"))),
            "the band is the colour legend's own"
        );
        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        let _ = ctx.run_ui(frame(), |ui| {
            drawn = draw_right_legends(ui, egui::Pos2::ZERO, &composed);
        });
        assert_eq!(drawn.len(), 1);
        assert_eq!(
            drawn[0].rect.min,
            egui::pos2(band.x as f32, band.y as f32),
            "the block starts at the band's corner"
        );
        assert_eq!(drawn[0].rect.width(), block_width_of(&own, Some("k")));
        // Three rows of a swatch under the name: the list is as tall as it
        // was, and nothing is drawn under it.
        assert_eq!(drawn[0].parts.len(), 3);
        assert!(drawn[0].rect.bottom() < band.y as f32 + band.height as f32);
    }

    /// The band a plot gave up at its right and the one legend drawn in it.
    fn band_and_block(composed: &Composed) -> (egui::Rect, DrawnLegend) {
        let band = composed.plots[0]
            .legend_right
            .expect("the plot gave up a band");
        let band = egui::Rect::from_min_size(
            egui::pos2(band.x as f32, band.y as f32),
            egui::vec2(band.width as f32, band.height as f32),
        );
        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        let _ = ctx.run_ui(frame(), |ui| {
            drawn = draw_right_legends(ui, egui::Pos2::ZERO, composed);
        });
        assert_eq!(drawn.len(), 1);
        (band, drawn.remove(0))
    }

    fn ramp_of(drawn: &DrawnLegend) -> egui::Rect {
        match drawn.parts[..] {
            [LegendPart::Ramp { rect, .. }] => rect,
            ref other => panic!("not one ramp: {other:?}"),
        }
    }

    /// A legend at a plot's right reads its own options, as one under a plot
    /// does: `width:` is the width of its block and of the band, `height:` is
    /// how far down the band it reaches and lets its ramp run that far, the
    /// margins move it in from the band's sides and widen the band when no
    /// width is written, and `tickSize:` stands its values that much further
    /// from the ramp. A legend with none of them is drawn as it was.
    #[test]
    fn a_legend_at_a_plots_right_reads_its_own_size_ticks_and_margins() {
        use meridian_design::spacing;
        let (_dir, plain) = three_legends("  - legend: opacity\n");
        let (plain_band, plain_block) = band_and_block(&plain);
        let own = right_legends_of(&plain.plots[0])[0].spec.clone();
        let natural = block_width_of(&own, Some("w"));
        assert_eq!(plain_band.width(), natural);
        assert_eq!(plain_block.rect.min, plain_band.min);
        assert_eq!(plain_block.rect.width(), natural);
        assert_eq!(ramp_of(&plain_block).height(), super::super::RAMP_HEIGHT);

        // A width and a height: the band is the width, the block fills it,
        // and the ramp runs past the height it stops at by default.
        let (_dir, sized) = three_legends("  - legend: opacity\n    width: 150\n    height: 220\n");
        let (band, block) = band_and_block(&sized);
        assert_eq!(band.width(), 150.0);
        assert_eq!(block.rect.min, band.min);
        assert_eq!(block.rect.width(), 150.0);
        let ramp = ramp_of(&block);
        assert!(ramp.height() > super::super::RAMP_HEIGHT, "{ramp:?}");
        assert!(
            block.rect.bottom() <= band.top() + 220.0,
            "{:?}",
            block.rect
        );

        // A height under the default cuts the ramp short.
        let (_dir, short) = three_legends("  - legend: opacity\n    height: 80\n");
        let (band, block) = band_and_block(&short);
        assert_eq!(band.width(), natural);
        assert!(block.rect.bottom() <= band.top() + 80.0, "{:?}", block.rect);
        assert!(ramp_of(&block).height() < super::super::RAMP_HEIGHT);

        // Margins move the block in from the band's left and top, and the
        // band is wider by the two at its sides.
        let (_dir, inset) = three_legends(
            "  - legend: opacity\n    marginLeft: 10\n    marginRight: 6\n    marginTop: 8\n    marginBottom: 4\n",
        );
        let (band, block) = band_and_block(&inset);
        assert_eq!(band.width(), natural + 16.0);
        assert_eq!(block.rect.min, band.min + egui::vec2(10.0, 8.0));
        assert_eq!(block.rect.width(), natural);
        assert!(block.rect.bottom() <= band.bottom() - 4.0);

        // A tick stands the values further from the ramp, so the block and
        // the band are wider by what the tick adds to the gap.
        let (_dir, ticked) = three_legends("  - legend: opacity\n    tickSize: 12\n");
        let (band, block) = band_and_block(&ticked);
        let added = 12.0 + spacing::SPACE_1 - spacing::ICON_LABEL_GAP;
        assert!(added > 0.0);
        assert_eq!(band.width(), natural + added);
        assert_eq!(block.rect.width(), natural + added);
        assert_eq!(ramp_of(&block).size(), ramp_of(&plain_block).size());
    }

    /// The horizontal lines and the texts the legends at the plots' right
    /// paint: each line as its two ends, left first, and each text as where
    /// it starts and what it says.
    fn painted_at_right(composed: &Composed) -> (Vec<[egui::Pos2; 2]>, Vec<(egui::Pos2, String)>) {
        let ctx = egui::Context::default();
        let out = ctx.run_ui(frame(), |ui| {
            draw_right_legends(ui, egui::Pos2::ZERO, composed);
        });
        let mut lines = Vec::new();
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            match &clipped.shape {
                egui::Shape::LineSegment { points, .. } if points[0].y == points[1].y => {
                    let mut ends = *points;
                    ends.sort_by(|a, b| a.x.total_cmp(&b.x));
                    lines.push(ends);
                }
                egui::Shape::Text(text) => texts.push((text.pos, text.galley.text().to_string())),
                _ => {}
            }
        }
        (lines, texts)
    }

    /// A legend at a plot's right that writes a `tickSize:` draws a tick that
    /// long from its ramp to each value it names, and starts the value that
    /// far and a gap from the ramp. One that writes none draws no tick and
    /// keeps its values a label's gap from the ramp. A stepped legend draws a
    /// tick from its steps to each value it names, and runs a `height:` it
    /// writes.
    #[test]
    fn a_tick_runs_from_a_ramp_at_a_plots_right_to_each_value() {
        use meridian_design::spacing;
        let (_dir, plain) = three_legends("  - legend: opacity\n");
        let (_, block) = band_and_block(&plain);
        let ramp = ramp_of(&block);
        let (lines, texts) = painted_at_right(&plain);
        assert!(lines.is_empty(), "a legend with no tickSize drew a tick");
        let values: Vec<&(egui::Pos2, String)> =
            texts.iter().filter(|(_, text)| text != "w").collect();
        assert_eq!(values.len(), 2, "{texts:?}");
        for (at, _) in &values {
            assert_eq!(at.x, ramp.right() + spacing::ICON_LABEL_GAP);
        }

        let (_dir, ticked) = three_legends("  - legend: opacity\n    tickSize: 12\n");
        let (_, block) = band_and_block(&ticked);
        let ramp = ramp_of(&block);
        let (lines, texts) = painted_at_right(&ticked);
        assert_eq!(lines.len(), 2, "a tick for each end: {lines:?}");
        for [from, to] in &lines {
            assert_eq!(from.x, ramp.right());
            assert_eq!(to.x, ramp.right() + 12.0);
            assert!(from.y >= ramp.top() && from.y <= ramp.bottom());
        }
        let values: Vec<&(egui::Pos2, String)> =
            texts.iter().filter(|(_, text)| text != "w").collect();
        assert_eq!(values.len(), 2, "{texts:?}");
        for (at, _) in &values {
            assert_eq!(at.x, ramp.right() + 12.0 + spacing::SPACE_1);
        }

        // Steps: a tick to each value named, and a stack taller than the
        // default ramp under a height that allows it.
        let stepped = |options: &str| {
            let (dir, composed) = three_legends(&format!(
                "  - legend: opacity\n{options}opacityScale: quantize\n"
            ));
            let (_, block) = band_and_block(&composed);
            let steps: Vec<egui::Rect> = block
                .parts
                .iter()
                .map(|part| match part {
                    LegendPart::Step { rect, .. } => *rect,
                    other => panic!("not a step: {other:?}"),
                })
                .collect();
            let (lines, texts) = painted_at_right(&composed);
            drop(dir);
            (steps, lines, texts)
        };
        let (steps, lines, _) = stepped("");
        assert_eq!(steps.len(), 5);
        assert!(lines.is_empty(), "steps with no tickSize drew a tick");
        let plain_height: f32 = steps.iter().map(|step| step.height()).sum();
        let (steps, lines, texts) = stepped("    tickSize: 8\n    height: 260\n");
        assert_eq!(steps.len(), 5);
        let height: f32 = steps.iter().map(|step| step.height()).sum();
        assert!(height > plain_height, "{height} is not over {plain_height}");
        let edge = steps[0].right();
        let values = texts.iter().filter(|(_, text)| text != "w").count();
        assert!(values >= 2, "{texts:?}");
        assert_eq!(lines.len(), values, "a tick for each value named");
        for [from, to] in &lines {
            assert_eq!((from.x, to.x), (edge, edge + 8.0));
        }
    }

    /// A legend the file does not put on the plot is not drawn, whatever the
    /// plot's rows could show: an opacity column with no `legend: opacity`
    /// gives up no band.
    #[test]
    fn a_channel_with_no_legend_declared_draws_none() {
        let (_dir, composed) = three_legends("");
        assert!(right_legends_of(&composed.plots[0]).is_empty());
        assert_eq!(composed.plots[0].legend_right, None);
        let (_dir, composed) = three_legends("  - legend: opacity\n");
        let legends = right_legends_of(&composed.plots[0]);
        assert_eq!(legends.len(), 1);
        assert_eq!(legends[0].channel, LegendChannel::Opacity);
        assert!(composed.plots[0].legend_right.is_some());
    }

    /// The rows are read for a channel only when the file holds a legend on
    /// it that could be the plot's: with no legend nothing is read, with an
    /// opacity legend in the plot the opacity column alone is, and a symbol
    /// legend standing by itself has the symbol column read.
    #[test]
    fn a_plots_rows_are_read_only_for_a_channel_a_legend_is_on() {
        let (_dir, composed) = three_legends("");
        let read = &composed.plots[0].legends;
        assert_eq!((&read.opacity_data, &read.symbol_data), (&None, &None));

        let (_dir, composed) = three_legends("  - legend: color\n  - legend: opacity\n");
        let read = &composed.plots[0].legends;
        assert_eq!(read.opacity_data, Some(("w".to_string(), (0.0, 50.0))));
        assert_eq!(read.symbol_data, None);

        let dir = tempfile::tempdir().expect("a temp directory");
        std::fs::write(dir.path().join("t.csv"), "k,x,y\na,1,2\nb,2,3\n").expect("the data");
        let spec = "data:\n  t: { file: t.csv }\nhconcat:\n  - plot:\n    - mark: dot\n      data: { from: t }\n      x: x\n      y: y\n      symbol: k\n    width: 400\n    height: 300\n  - legend: symbol\n";
        let composed = compose_spec_str(spec, Some(dir.path())).expect("the plot composes");
        let read = &composed.plots[0].legends;
        assert_eq!(read.opacity_data, None);
        assert_eq!(
            read.symbol_data,
            Some(vec!["a".to_string(), "b".to_string()])
        );
    }

    /// A symbol legend over a column of numbers lists a row for each
    /// different number, lowest first.
    #[test]
    fn a_symbol_legend_over_a_number_column_lists_each_number() {
        let dir = tempfile::tempdir().expect("a temp directory");
        let mut csv = String::from("cylinders,x,y\n");
        for (i, cylinders) in [8, 4, 6, 4, 10, 8].iter().enumerate() {
            csv.push_str(&format!("{cylinders},{i},{}\n", i * 2));
        }
        std::fs::write(dir.path().join("t.csv"), csv).expect("the data writes");
        let spec = "data:\n  t: { file: t.csv }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    symbol: cylinders\n  - legend: symbol\nwidth: 640\nheight: 400\n";
        let composed = compose_spec_str(spec, Some(dir.path())).expect("the plot composes");
        let legends = right_legends_of(&composed.plots[0]);
        assert_eq!(legends.len(), 1, "the symbol legend is drawn");
        assert_eq!(legends[0].channel, LegendChannel::Symbol);
        assert_eq!(legends[0].name.as_deref(), Some("cylinders"));
        assert_eq!(legends[0].spec.labels(), ["4", "6", "8", "10"]);
        assert!(composed.plots[0].legend_right.is_some());
    }

    /// A plot with no mark that names `colorScale: quantile` draws its steps
    /// in the colours its `colorRange` writes, the first step the first colour
    /// and the last step the last, and in its scheme's without one.
    #[test]
    fn a_quantile_legend_of_a_plot_with_no_mark_wears_its_colour_range() {
        let steps = |attributes: &str| {
            let (plot, params) = first_plot(&format!(
                "plot:\n  - legend: color\ncolorScale: quantile\ncolorDomain: [0, 100]\n\
                 colorN: 3\n{attributes}"
            ));
            match declared_colour_legend(&plot, &params, ChartInk::for_mode(false)) {
                Some(LegendSpec::Steps { colours, edges }) => (colours, edges),
                other => panic!("steps, not {other:?}"),
            }
        };
        let (red, blue) = ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);

        let (written, edges) = steps("colorRange: ['#ff0000', '#0000ff']\n");
        assert_eq!(edges.len(), 4);
        assert_eq!(written.len(), 3);
        assert_eq!((written[0], written[2]), (red, blue));

        let (scheme, _) = steps("");
        let viridis = SequentialScheme::default().stops();
        assert_eq!(scheme.len(), 3);
        assert_eq!(Some(&scheme[0]), viridis.first());
        assert_eq!(Some(&scheme[2]), viridis.last());
        assert_ne!(scheme, written);
    }

    /// `columns:` lays a list out in that many columns: with two, the third
    /// row of three starts a second column level with the first row.
    #[test]
    fn columns_lay_a_list_out_side_by_side() {
        let (_dir, composed) = three_legends("  - legend: symbol\n    columns: 2\n");
        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        let _ = ctx.run_ui(frame(), |ui| {
            drawn = draw_right_legends(ui, egui::Pos2::ZERO, &composed);
        });
        let rows: Vec<egui::Rect> = drawn[0]
            .parts
            .iter()
            .map(|part| match part {
                LegendPart::Entry { rect, .. } => *rect,
                other => panic!("not a row: {other:?}"),
            })
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].left(), rows[1].left());
        assert!(rows[1].top() > rows[0].top());
        assert!(rows[2].left() > rows[0].left());
        assert_eq!(rows[2].top(), rows[0].top());
    }
}
