//! The chart legend as a native egui **margin panel** — outside the data,
//! always.
//!
//! # The rule this module mechanises
//!
//! A legend never sits inside the plot rect, never obstructs a mark, and never
//! exists twice. The in-scene legend the compose pipeline used to bake into
//! the top-right corner of the plot broke all three at once: it was drawn *on*
//! the data (over whatever marks happened to live in that corner), and the one
//! attempt to supplement it natively — a hardcoded "Series A/B/C" swatch block
//! in the controls rail — was a second legend, fixed at three series, that
//! mislabelled every chart that was not the fixture it was written against.
//!
//! So the pipeline now composes with its inline legend **off**
//! ([`crate::pipeline`] passes `draw_inline_legend = false`), and this module
//! is the only legend there is: one block per chart, derived from the
//! [`ScaleSet`] that chart was *actually drawn against* — the same value, not
//! a re-inference — placed in a band at the right of the plot it is for. Accuracy
//! is structural: the swatch colours are the palette the marks were painted
//! with, byte for byte, and the labels are the scale's own categories.
//!
//! The plot gives that band up out of its own box ([`carve_right`]): the
//! composition draws the plot in what is left and records the band on its
//! handle ([`PlotHandle::legend_right`]). So the band is outside every plot's
//! rect by construction, which is what makes "no legend overlaps data" a
//! property a headless test can hold over every example spec rather than a hope
//! about pixel placement. And it stands beside its own plot, wherever that plot
//! is on the page: on a generated dashboard, beside the hero rather than past
//! the column of tiles.
//!
//! # The second placement: under the plot
//!
//! A file can put the legend under its plot instead: a `vconcat` of the named
//! plot and a standalone `legend: color` whose `for:` names it. The layout owns
//! that arrangement ([`brightfield_spec::layout::below_legends`]): it gives the
//! legend a band [`brightfield_spec::layout::BELOW_LEGEND_HEIGHT`] high, as wide
//! as the plot, and lays the plot out in the height above it, so the band is
//! carved from the pane's height and the window the shell asks for is the one it
//! asks for with no legend. [`below_blocks`] lists those legends, [`blocks`] and
//! [`right_blocks`] leave them out — a plot's legend is drawn once, in one place —
//! and [`draw_below`] draws each into its rect, the ramp running left to right
//! with its values under it, or the swatches in a row.

use brightfield_render::channel::Channel;
use brightfield_render::scale::{ramp_at, Ramp, RampCurve, Scale, ScaleSet};
use brightfield_spec::analysis::plot_legend_column;
use brightfield_spec::ast::{Component, LegendNode, SpecValue, ValueOrParamRef};
use brightfield_spec::edit::{colour_legend_covers, plot_at_path};
use brightfield_spec::layout::{
    below_legends_with, collect_legend_nodes, resolve_colour_label, resolve_opacity_label,
    AxisTitle, Rect,
};
use brightfield_spec::vocab::{LegendChannel, MarkKind};
use brightfield_spec::Spec;
use meridian_design::{control, semantic, spacing, typography};
use meridian_egui::Mode;

use crate::pipeline::{Composed, PlotHandle};
use crate::text_ink;

mod act;
mod channels;

pub use act::{
    dimmed, entry_click, ramp_brush, ramp_click, ramp_fraction, ramp_span, value_text, LegendAct,
    LegendHeld, RampDrawn, RampScale, CLICK_SLOP, UNCHOSEN_OPACITY,
};
pub(crate) use channels::{could_govern, page_legends};
pub use channels::{
    declared_colour_legend, legend_ink, opacity_legend, symbol_legend, DrawnLegend, LegendOptions,
    LegendPart, LegendWords, PageLegend, PlotLegend, PlotLegends, SymbolEntry,
};

/// What one chart's legend says: the derivation from its displayed scales,
/// with no egui type in it, so accuracy can be asserted in a unit test.
#[derive(Clone, Debug, PartialEq)]
pub enum LegendSpec {
    /// A categorical colour scale: one swatch per category, in scale order.
    Categorical {
        /// The entries, in the scale's own order.
        entries: Vec<LegendEntry>,
    },
    /// A continuous colour ramp: a vertical ramp with its domain ends, the
    /// maximum at the top.
    Sequential {
        /// Domain minimum.
        min: f64,
        /// Domain maximum.
        max: f64,
        /// The ramp's control points, low → high, straight-alpha RGBA.
        stops: Vec<[f32; 4]>,
    },
    /// A colour ramp that runs along the logarithm (`colorScale: log`): the same
    /// vertical ramp as a sequential one, its two ends named, with a label at each
    /// power of ten between them that stands clear of the others.
    Log {
        /// Domain minimum: the smallest positive value drawn.
        min: f64,
        /// Domain maximum.
        max: f64,
        /// The ramp's control points, low → high, straight-alpha RGBA.
        stops: Vec<[f32; 4]>,
        /// The powers of ten strictly between the ends, low first.
        ticks: Vec<f64>,
    },
    /// A colour ramp about a pivot: a vertical ramp from the high pole at the
    /// top through the midpoint colour to the low pole, with the pivot named at
    /// the middle.
    Diverging {
        /// Domain minimum — the same distance below the pivot as `max` is above.
        min: f64,
        /// Domain maximum.
        max: f64,
        /// The value the middle of the ramp stands for.
        pivot: f64,
        /// The ramp's control points, low pole → midpoint → high pole,
        /// straight-alpha RGBA.
        stops: Vec<[f32; 4]>,
    },
    /// A ramp the plot's own settings bend, along a power or a symmetric
    /// logarithm, or with its ends, its colours or its base its own: its two ends
    /// named, with a diverging one's pivot at the middle and a logarithmic one's
    /// powers between.
    Curved {
        /// How a value is carried onto the ramp, which a brush along it reads
        /// back.
        curve: RampCurve,
        /// The ramp's control points, low → high, straight-alpha RGBA.
        stops: Vec<[f32; 4]>,
    },
    /// A stepped colour scale (`colorScale: quantize` or `quantile`): one flat block for each
    /// step, the highest step at the top, with the value each block begins and
    /// ends at beside it.
    Steps {
        /// The colour of each step, lowest step first, straight-alpha RGBA.
        colours: Vec<[f32; 4]>,
        /// The values that bound the steps, lowest first: one more than there are
        /// steps. The scale's own [`Scale::step_edges`], so a block's labels
        /// bound the points that wear its colour.
        edges: Vec<f64>,
    },
    /// A symbol scale: one row for each name of its domain, in the domain's
    /// order, with the shape that name's dots are drawn as.
    Symbols {
        /// The rows, in the domain's order.
        entries: Vec<SymbolEntry>,
    },
}

/// One categorical legend entry: the category and the ink its marks wear.
#[derive(Clone, Debug, PartialEq)]
pub struct LegendEntry {
    /// The category label, exactly as the scale spells it, except on the
    /// row a Harbour scale folds its overflow into: that one is "Other" (or
    /// "Other (2)" beside a real "Other") and stands for several categories.
    pub label: String,
    /// The mark colour, straight-alpha RGBA — the palette value itself, so
    /// the swatch cannot drift from the raster.
    pub colour: [f32; 4],
    /// Whether the row stands for several categories, as the "Other" row
    /// does. Such a row names no one value, so a click on it chooses nothing.
    pub several: bool,
}

impl LegendSpec {
    /// The legend `scales` calls for, or `None` when nothing on the plot maps
    /// colour. Reads the **fill** channel — what a legend over the plot would
    /// show — or the **stroke** channel when nothing is filled, which is how a
    /// line is coloured. Whether the page draws it is the file's to say, and
    /// [`Self::of_plot`] is the one that answers for it.
    #[must_use]
    pub fn from_scales(scales: &ScaleSet) -> Option<Self> {
        match scales
            .get(Channel::Fill)
            .or_else(|| scales.get(Channel::Stroke))?
        {
            colour @ Scale::Colour { .. } => Some(Self::Categorical {
                // The scale's own rows, so each wears what its marks wear: past
                // Harbour's hues the rest share one "Other" row, and a palette
                // the plot writes cycles with a row for every category
                // (`a_legend_folds_the_categories_past_the_seventh_into_other`).
                entries: {
                    let rows = colour.colour_entries();
                    // A scale that lists fewer rows than it has categories
                    // has folded the rest into its last row.
                    let folded = match colour {
                        Scale::Colour { categories, .. } if rows.len() < categories.len() => {
                            Some(rows.len() - 1)
                        }
                        _ => None,
                    };
                    rows.into_iter()
                        .enumerate()
                        .map(|(i, (label, colour))| LegendEntry {
                            label: label.into_owned(),
                            colour,
                            several: folded == Some(i),
                        })
                        .collect()
                },
            }),
            Scale::Sequential {
                domain_min,
                domain_max,
                stops,
            } => Some(Self::Sequential {
                min: *domain_min,
                max: *domain_max,
                stops: stops.clone(),
            }),
            log @ Scale::LogSequential {
                domain_min,
                domain_max,
                stops,
            } => Some(Self::Log {
                min: *domain_min,
                max: *domain_max,
                stops: stops.clone(),
                ticks: log.log_decades(),
            }),
            Scale::Diverging {
                domain_min,
                domain_max,
                pivot,
                stops,
            } => Some(Self::Diverging {
                min: *domain_min,
                max: *domain_max,
                pivot: *pivot,
                stops: stops.clone(),
            }),
            Scale::Ramp(ramp) => Some(Self::curved(ramp)),
            quantized @ (Scale::Quantized { colours, .. } | Scale::Quantile { colours, .. }) => {
                Some(Self::Steps {
                    colours: colours.clone(),
                    edges: quantized.step_edges()?,
                })
            }
            _ => None,
        }
    }

    /// The legend of a ramp the plot's own settings bend.
    fn curved(ramp: &Ramp) -> Self {
        Self::Curved {
            curve: ramp.curve,
            stops: ramp.strip(),
        }
    }

    /// The legend `plot` draws: the one its scales call for, when its file
    /// puts a legend on it ([`PlotHandle::legend_declared`]), and `None`
    /// otherwise. [`Self::from_scales`] says what a legend would show; this
    /// says whether the page draws one, and is what the band and its blocks
    /// read.
    #[must_use]
    pub fn of_plot(plot: &PlotHandle) -> Option<Self> {
        if plot.legend_declared {
            Self::from_scales(&plot.scales)
        } else {
            None
        }
    }

    /// The name a click on row `index` of a list chooses: the row's label, as
    /// the scale spells it. `None` for a row that stands for several
    /// categories, which names no one value, and for a legend that is no
    /// list.
    #[must_use]
    pub fn name_at(&self, index: usize) -> Option<&str> {
        match self {
            Self::Categorical { entries } => entries
                .get(index)
                .filter(|entry| !entry.several)
                .map(|entry| entry.label.as_str()),
            Self::Symbols { entries } => entries.get(index).map(|entry| entry.label.as_str()),
            _ => None,
        }
    }

    /// The labels this legend shows, in order — the test hook behind
    /// "accurate to the series actually shown".
    #[must_use]
    pub fn labels(&self) -> Vec<&str> {
        match self {
            Self::Categorical { entries } => entries.iter().map(|e| e.label.as_str()).collect(),
            Self::Symbols { entries } => entries.iter().map(|e| e.label.as_str()).collect(),
            Self::Sequential { .. }
            | Self::Log { .. }
            | Self::Diverging { .. }
            | Self::Curved { .. }
            | Self::Steps { .. } => Vec::new(),
        }
    }
}

/// The label column a legend row reserves beside its swatch, in logical
/// points. Declared rather than measured because the *band* has to be a fact
/// before any frame exists — the window is sized around it — and a band sized
/// to its longest label would resize the window every time a category renamed.
/// A label longer than the column truncates; the swatch and the scale order
/// still identify the entry.
pub const LABEL_COLUMN: f32 = 96.0;

/// The default width of one legend block: swatch, gap, label column. A list of
/// categories takes at least this width, and a number legend's value column is
/// bounded by it; a wider legend title can grow the block up to
/// [`MAX_BLOCK_WIDTH`] ([`block_width_of`]).
#[must_use]
pub fn block_width() -> f32 {
    control::ICON_XS + spacing::ICON_LABEL_GAP + LABEL_COLUMN
}

/// The widest block a right-hand legend may take when its title is wider than
/// [`block_width`], in logical points: twice [`LABEL_COLUMN`] and a multiple of
/// [`spacing::SPACE_2`], so real column names and legend labels (such as
/// `median_house_value`) fit whole without letting a runaway title swallow the
/// plot. A legend under a plot uses the same ceiling, bounded by half its band.
pub const MAX_BLOCK_WIDTH: f32 = 2.0 * LABEL_COLUMN;

/// The width of the block `legend` draws at a plot's right, under `name`, in
/// logical points.
///
/// A list of categories takes at least [`block_width`] whatever its category
/// labels say, for the reason [`LABEL_COLUMN`] is declared: a category renamed
/// would otherwise move the plot. A number legend's labels are the values its
/// ramp or steps run between, which change with the domain, and they are a
/// handful of digits, so its value column is the ramp, the gap and the widest
/// of those labels, capped at [`block_width`]. That is about half
/// [`block_width`] for most columns, and the rest goes back to the plot: a map
/// in a portrait pane is limited by its width, so the points the band does not
/// take draw it larger.
///
/// Both legend kinds widen to hold `name` up to [`MAX_BLOCK_WIDTH`] when the
/// title is wider than the value or swatch column, so column names like
/// `median_house_value` are drawn whole rather than cut short at
/// [`block_width`]. A title wider than [`MAX_BLOCK_WIDTH`] is cut short with an
/// ellipsis inside [`MAX_BLOCK_WIDTH`].
///
/// The labels and title are measured in the face and size the block draws them
/// in ([`typography::UI_SIZE`]), outside any frame, since the band is carved
/// before one exists. Each measured width is rounded up to the next
/// [`spacing::SPACE_2`] with that much again to spare, so a rasteriser's
/// rounding cannot cut a label's last glyph and a domain that moves by a
/// digit's sliver does not move the plot
/// (`a_number_legends_block_holds_its_values_and_is_narrower_than_a_lists`).
#[must_use]
pub fn block_width_of(legend: &LegendSpec, name: Option<&str>) -> f32 {
    block_width_in(legend, name, &LegendWords::default())
}

/// [`block_width_of`] for a legend whose values are written in `words`.
fn block_width_in(legend: &LegendSpec, name: Option<&str>, words: &LegendWords) -> f32 {
    let measure =
        |text: &str| brightfield_render::text::measure_width(text, typography::UI_SIZE) as f32;
    let step = spacing::SPACE_2;
    let round_up = |w: f32| (w / step).ceil() * step + step;
    let title_width = name
        .filter(|n| !n.is_empty())
        .map_or(0.0, |n| round_up(measure(n)).min(MAX_BLOCK_WIDTH));
    let values: Vec<f64> = match legend {
        LegendSpec::Categorical { .. } | LegendSpec::Symbols { .. } => {
            return block_width().max(title_width)
        }
        LegendSpec::Sequential { min, max, .. } => vec![*min, *max],
        LegendSpec::Log {
            min, max, ticks, ..
        } => [*min, *max]
            .into_iter()
            .chain(ticks.iter().copied())
            .collect(),
        LegendSpec::Diverging {
            min, max, pivot, ..
        } => vec![*min, *max, *pivot],
        LegendSpec::Curved { curve, .. } => curve_values(curve).iter().map(|(_, v)| *v).collect(),
        LegendSpec::Steps { edges, .. } => edges.clone(),
    };
    let widest = values
        .iter()
        .map(|v| measure(&words.text(*v)))
        .fold(0.0_f32, f32::max);
    let column = control::ICON_XS + spacing::ICON_LABEL_GAP + widest;
    let value_width = round_up(column).min(block_width());
    value_width.max(title_width)
}

/// Resolve a legend node's optional `label:` option into an override,
/// explicit suppression (`null` or empty string), or derivation from the plot's
/// encoded column or transform.
pub(crate) fn legend_label_of(legend: &LegendNode) -> AxisTitle {
    match legend.options.get("label") {
        Some(ValueOrParamRef::Value(SpecValue::String(s))) if !s.is_empty() => {
            AxisTitle::Override(s.clone())
        }
        Some(ValueOrParamRef::Value(SpecValue::String(_) | SpecValue::Null)) => AxisTitle::Suppress,
        _ => AxisTitle::Derive,
    }
}

/// Find the legend node on `channel` governing `plot_path`, with its
/// component path (matching the placement order of [`declare_legends`]): a
/// below legend targeting it, an inline legend item inside the plot, a
/// standalone legend whose `for:` names the plot, or an unnamed standalone
/// legend when this plot is the sole one that calls for a legend on the
/// channel. `standalone` is the file's standalone legends on `channel`.
fn governing_legend<'a>(
    spec: &'a Spec,
    plot_path: &str,
    channel: LegendChannel,
    below_path: Option<&str>,
    standalone: &[&(String, &'a LegendNode)],
    is_sole: bool,
) -> Option<(String, &'a LegendNode)> {
    if let Some(legend_path) = below_path {
        if let Some((path, legend)) = standalone.iter().find(|(path, _)| path == legend_path) {
            return Some((path.clone(), *legend));
        }
    }
    if let Some(plot) = plot_at_path(spec, plot_path) {
        if let Some(found) = plot
            .items
            .iter()
            .enumerate()
            .find_map(|(i, item)| match item {
                Component::Legend(legend) if legend.channel == channel => {
                    Some((format!("{plot_path}/plot[{i}]"), legend))
                }
                _ => None,
            })
        {
            return Some(found);
        }
        if let Some(SpecValue::String(name)) = plot.attributes.get("name") {
            if let Some((path, legend)) = standalone.iter().find(|(_, legend)| {
                matches!(
                    legend.options.get("for"),
                    Some(ValueOrParamRef::Value(SpecValue::String(named))) if named == name
                )
            }) {
                return Some((path.clone(), *legend));
            }
        }
    }
    if is_sole {
        return standalone
            .iter()
            .find(|(_, legend)| !legend.options.contains_key("for"))
            .map(|(path, legend)| (path.clone(), *legend));
    }
    None
}

/// What `plot` would show on `channel`, opacity or symbol, were the file to
/// put a legend there: [`opacity_legend`] over the plot's own keys and the
/// rows its first opacity column drew, or [`symbol_legend`] over its keys and
/// the values of its symbol column. A symbol column that is also the plot's
/// colour column takes each name's colour from the colour scale, and its
/// names too when no drawn rows hold the column.
fn channel_legend(
    spec: &Spec,
    plot: &PlotHandle,
    channel: LegendChannel,
    ink: [f32; 4],
) -> Option<LegendSpec> {
    let node = plot_at_path(spec, &plot.path)?;
    match channel {
        LegendChannel::Color => None,
        LegendChannel::Opacity => opacity_legend(
            node,
            &spec.params,
            plot.legends.opacity_data.as_ref().map(|(_, ends)| *ends),
            ink,
        ),
        LegendChannel::Symbol => {
            let column = plot_legend_column(node, LegendChannel::Symbol);
            let colours = plot
                .scales
                .get(Channel::Fill)
                .or_else(|| plot.scales.get(Channel::Stroke))
                .filter(|scale| matches!(scale, Scale::Colour { .. }))
                .filter(|_| column.is_some() && column == plot.fill_column);
            let from_colours = match colours {
                Some(Scale::Colour { categories, .. }) => Some(categories.as_slice()),
                _ => None,
            };
            symbol_legend(
                node,
                &spec.params,
                plot.legends.symbol_data.as_deref().or(from_colours),
                colours,
            )
        }
    }
}

/// Mark each plot of `plots` that the file puts a colour legend on.
///
/// A plot has one when its own items hold a `legend: color`, or a standalone
/// colour legend names it by `for:` (both read by
/// [`colour_legend_covers`]), or a standalone colour legend with no `for:`
/// stands in a file with exactly one plot whose scales call for a legend — the
/// plot such a legend can mean. A `for:` that is a `$param` names no plot, as
/// it does for the shelf's writer. The test for "calls for a legend" is the
/// scales' own ([`LegendSpec::from_scales`]), so a legend item over a plot with
/// no colour scale marks nothing and reserves no band.
///
/// Also records, for each plot, the band its legend is drawn in when the file
/// puts the legend under it ([`PlotHandle::legend_below`]): the layout's own
/// answer for `viewport`, the box the composition was laid out in.
///
/// An opacity or a symbol legend is put on a plot the same three ways, and is
/// recorded with what it shows ([`PlotLegends::others`]) when the plot has
/// something to show on that channel: an opacity column or an `opacityDomain`,
/// a symbol column or a `symbolDomain`. `mode` is the page's, which gives an
/// opacity ramp its ink.
///
/// Called once by the composition, after the plots are placed: the no-`for:`
/// case counts the plots beside the one it marks.
pub(crate) fn declare_legends(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
    mode: Mode,
    plots: &mut [PlotHandle],
) {
    let below = below_legends_with(spec, viewport, title_height);
    let all_standalone = collect_legend_nodes(spec);
    let colour_standalone: Vec<&(String, &LegendNode)> = all_standalone
        .iter()
        .filter(|(_, legend)| legend.channel == LegendChannel::Color)
        .collect();
    let unnamed_standalone = colour_standalone
        .iter()
        .any(|(_, legend)| !legend.options.contains_key("for"));
    let mut coloured = plots
        .iter()
        .enumerate()
        .filter(|(_, p)| LegendSpec::from_scales(&p.scales).is_some())
        .map(|(i, _)| i);
    let sole = match (coloured.next(), coloured.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    };
    for (i, plot) in plots.iter_mut().enumerate() {
        let is_sole = sole == Some(i);
        let below_entry = below.iter().find(|b| b.plot_path == plot.path);
        plot.legend_declared =
            colour_legend_covers(spec, &plot.path) || (unnamed_standalone && is_sole);
        plot.legend_below = below_entry.map(|b| b.rect);
        let governing = governing_legend(
            spec,
            &plot.path,
            LegendChannel::Color,
            below_entry.map(|b| b.legend_path.as_str()),
            &colour_standalone,
            is_sole,
        );
        let from_legend = governing
            .as_ref()
            .map_or(AxisTitle::Derive, |(_, legend)| legend_label_of(legend));
        plot.legends.colour_options = governing
            .as_ref()
            .map(|(_, legend)| LegendOptions::of(legend))
            .unwrap_or_default();
        plot.legends.colour_options.words = plot_at_path(spec, &plot.path)
            .map(|node| LegendWords::of(node, &spec.params, LegendChannel::Color))
            .unwrap_or_default();
        plot.legends.colour_path = governing.map(|(path, _)| path);
        plot.legend_label = match from_legend {
            AxisTitle::Derive => {
                plot_at_path(spec, &plot.path).map_or(AxisTitle::Derive, resolve_colour_label)
            }
            explicit => explicit,
        };
        plot.legends.others.clear();
    }
    let ink = legend_ink(mode);
    for channel in [LegendChannel::Opacity, LegendChannel::Symbol] {
        let standalone: Vec<&(String, &LegendNode)> = all_standalone
            .iter()
            .filter(|(_, legend)| legend.channel == channel)
            .collect();
        let shown: Vec<Option<LegendSpec>> = plots
            .iter()
            .map(|plot| channel_legend(spec, plot, channel, ink))
            .collect();
        let mut showing = shown
            .iter()
            .enumerate()
            .filter(|(_, legend)| legend.is_some())
            .map(|(i, _)| i);
        let sole = match (showing.next(), showing.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        };
        for (i, (plot, shown)) in plots.iter_mut().zip(shown).enumerate() {
            let Some(shown) = shown else { continue };
            let Some((path, legend)) = governing_legend(
                spec,
                &plot.path,
                channel,
                None,
                &standalone,
                sole == Some(i),
            ) else {
                continue;
            };
            let node = plot_at_path(spec, &plot.path);
            let words = node
                .map(|node| LegendWords::of(node, &spec.params, channel))
                .unwrap_or_default();
            let label = match (legend_label_of(legend), node) {
                (AxisTitle::Derive, Some(node)) if channel == LegendChannel::Opacity => {
                    resolve_opacity_label(node)
                }
                (label, _) => label,
            };
            let name = match label {
                AxisTitle::Override(label) => Some(label),
                AxisTitle::Suppress => None,
                AxisTitle::Derive => match channel {
                    LegendChannel::Opacity => plot
                        .legends
                        .opacity_data
                        .as_ref()
                        .map(|(column, _)| words.named(plot.column_label(column))),
                    _ => plot_at_path(spec, &plot.path)
                        .and_then(|node| plot_legend_column(node, channel)),
                },
            };
            plot.legends.others.push(PlotLegend {
                channel,
                path: Some(path),
                spec: shown,
                name,
                options: LegendOptions {
                    words,
                    ..LegendOptions::of(legend)
                },
            });
        }
    }
}

/// The legends `plot` draws in the band at its right, top to bottom: its
/// colour legend, unless the file puts that one under the plot, then its
/// opacity legend and its symbol legend. A plot with a colour legend alone
/// lists that one, as it is drawn without the others
/// (`a_plot_with_one_colour_legend_keeps_its_band_and_its_block`).
#[must_use]
pub fn right_legends_of(plot: &PlotHandle) -> Vec<PlotLegend> {
    let colour = LegendSpec::of_plot(plot)
        .filter(|_| plot.legend_below.is_none())
        .map(|spec| PlotLegend {
            channel: LegendChannel::Color,
            path: plot.legends.colour_path.clone(),
            name: colour_legend_name(plot, &spec),
            spec,
            options: plot.legends.colour_options.clone(),
        });
    colour
        .into_iter()
        .chain(plot.legends.others.iter().cloned())
        .collect()
}

/// Whether the page draws a legend anywhere: at a plot's right, under one, or
/// standing by itself.
#[must_use]
pub fn any(composed: &Composed) -> bool {
    !composed.page_legends.is_empty()
        || composed
            .plots
            .iter()
            .any(|plot| LegendSpec::of_plot(plot).is_some() || !plot.legends.others.is_empty())
}

/// The colour legend blocks the page draws at the plot's right, as `(plot index,
/// legend)`, in plot order: one for each plot the file puts a legend on whose
/// scales call for one, and whose legend the file does not put under it
/// ([`below_blocks`] lists those).
///
/// The composition keeps the same plots, each with the width of its band
/// (`right_legend_bands`), and carves a band that wide out of each plot listed
/// here and out of no other; [`right_blocks`] pairs each with its band, and
/// `legend_declared.rs` reads the same list.
#[must_use]
pub fn blocks(composed: &Composed) -> Vec<(usize, LegendSpec)> {
    composed
        .plots
        .iter()
        .enumerate()
        .filter(|(_, plot)| plot.legend_below.is_none())
        .filter_map(|(i, plot)| LegendSpec::of_plot(plot).map(|legend| (i, legend)))
        .collect()
}

/// The legend blocks the page draws in a band under their plot, as `(plot
/// index, legend, band)`, in plot order: one for each plot whose file puts its
/// legend there ([`PlotHandle::legend_below`]) and whose scales call for one.
/// The band is on the page plane, the layout's own rect.
#[must_use]
pub fn below_blocks(composed: &Composed) -> Vec<(usize, LegendSpec, Rect)> {
    composed
        .plots
        .iter()
        .enumerate()
        .filter_map(|(i, plot)| {
            let band = plot.legend_below?;
            LegendSpec::of_plot(plot).map(|legend| (i, legend, band))
        })
        .collect()
}

/// How far the bands under the plots reach below the raster, in logical points:
/// `0.0` when no plot has one, or when each stands inside the page because
/// something else extends past it.
///
/// The raster is the plots' bounding box and a legend is not a plot, so a band
/// under the lowest plot is outside the raster, in room the pane has to leave
/// for it. It is already part of the height the layout was offered, so this is
/// what the pane allocates under the raster and not a bite out of the offer.
/// It is deliberately not a term of the window's size
/// ([`crate::window::chart_window_size`] reads the raster alone), which is why
/// a legend under its plot asks for the window the plot asks for alone.
#[must_use]
pub fn below_overhang(composed: &Composed) -> f32 {
    composed
        .plots
        .iter()
        .filter_map(|plot| plot.legend_below)
        .map(|band| (band.y + band.height) as f32 - composed.height as f32)
        .fold(0.0, f32::max)
}

/// The default band a plot gives up at its right for a legend drawn there, in
/// logical points: the gap between the plot and the block, and [`block_width`],
/// which is a list of categories' band for a short title. A number legend with
/// a short title takes less, and either kind with a wider title can grow up to
/// [`max_right_band_width`] ([`right_band_width_of`]).
#[must_use]
pub fn right_band_width() -> f32 {
    spacing::CONTROL_GAP + block_width()
}

/// The widest band a plot gives up at its right when a legend's title widens
/// the block past [`block_width`], in logical points: the gap between the plot
/// and the block plus [`MAX_BLOCK_WIDTH`]. This is the ceiling for a legend
/// that writes no `width:`, `tickSize:` or side margin. A legend's own
/// `width:` stands in place of it, and a `tickSize:` or a side margin adds to
/// it (`right_block_width`).
#[must_use]
pub fn max_right_band_width() -> f32 {
    spacing::CONTROL_GAP + MAX_BLOCK_WIDTH
}

/// What a plot gives up at its right for `legend`, drawn there under `name`, in
/// logical points: the gap between the plot and the block, and the block's own
/// width ([`block_width_of`]). This is the band of a legend that writes no
/// `width:`, `tickSize:` or side margin; one that does takes the gap and
/// `right_block_width`, which is what the composition carves.
#[must_use]
pub fn right_band_width_of(legend: &LegendSpec, name: Option<&str>) -> f32 {
    spacing::CONTROL_GAP + block_width_of(legend, name)
}

/// Split a plot's box into the rect the plot is drawn in and the band at its
/// right that its legend is drawn in, both on the page plane.
///
/// The band comes out of the plot's own box, as the band under a plot comes out
/// of its column's height, so a legend stands beside the plot it is for and
/// nothing else on the page moves to make room for it. That is what keeps a
/// generated dashboard's legend beside its hero rather than past the column of
/// tiles. `width` is what the plot gives up, the gap included: the gap and the
/// legend's own `right_block_width`. In a box less than twice `width` wide the band takes
/// half the box and the plot the other half, so both stay inside it; the
/// block's painter cuts the legend at the band's edge.
#[must_use]
pub fn carve_right(rect: Rect, width: f32) -> (Rect, Rect) {
    let band = f64::from(width).min(rect.width / 2.0);
    let gap = f64::from(spacing::CONTROL_GAP).min(band);
    let width = rect.width - band;
    let plot = Rect::new(rect.x, rect.y, width, rect.height);
    let legend = Rect::new(rect.x + width + gap, rect.y, band - gap, rect.height);
    (plot, legend)
}

/// The band at a titled plot's right, moved down to start level with the top of
/// the plot's frame: `top` points below the box's top, the plot's top margin,
/// which holds the title row.
///
/// A plot's title is drawn from the frame's left edge with no width limit, so a
/// long one runs past the narrowed plot into the columns the band stands in. A
/// band that started at the box's top would draw its legend over the end of the
/// title; one that starts below the title's row cannot. A plot with no title
/// keeps its band level with its box, which is why this is applied only to a
/// titled plot. The band never moves past its own foot.
#[must_use]
pub fn below_title(band: Rect, top: f64) -> Rect {
    let drop = top.clamp(0.0, band.height);
    Rect::new(band.x, band.y + drop, band.width, band.height - drop)
}

/// How far below its box's top a projected plot's map begins, in points: the
/// highest the north or south edge of the map's data reaches through the
/// plot's projection and its fitted y scale. `None` for a plot with no
/// projection or no projected data.
///
/// A projected plot keeps the shape of its map, so in a box taller than the
/// map needs the map is centred and the box's top is empty space. A legend
/// started at the box's top stood by itself there, well above the map it
/// describes, so the band at a map's right starts level with the map instead
/// ([`below_title`] moves it). The edges are sampled along their length because
/// a curved projection bows them, and both are read because a projection may
/// draw north at the bottom.
#[must_use]
pub fn map_top(scales: &ScaleSet) -> Option<f64> {
    map_span(scales).map(|(top, _)| top)
}

/// How far below its box's top a projected plot's map begins and ends, in
/// points: [`map_top`], and the lowest the same two edges reach; for a plot of
/// shapes, such as a choropleth, the rows the box its shapes were fitted round
/// spans ([`ScaleSet::shape_frame`]). `None` for a plot with neither.
///
/// The picture Share hands over keeps these rows whole and closes up the empty
/// space a portrait box leaves above and below them
/// ([`crate::chart_picture::render_plot`]).
#[must_use]
pub fn map_span(scales: &ScaleSet) -> Option<(f64, f64)> {
    /// Points along each edge; enough to find where a conic's parallel peaks.
    const SAMPLES: u32 = 16;
    let y = scales.get(Channel::Y)?;
    let Some(data) = scales.geo_extent() else {
        // A plot of shapes: the box its shapes were fitted round, already in
        // projected units.
        let (_, _, v0, v1) = scales.shape_frame()?;
        let (a, b) = (y.map_f64(v0), y.map_f64(v1));
        return (a.is_finite() && b.is_finite()).then(|| (a.min(b), a.max(b)));
    };
    let projection = scales.projection()?;
    (0..=SAMPLES)
        .flat_map(|i| {
            let lon = data.lon_min + data.lon_span() * f64::from(i) / f64::from(SAMPLES);
            [data.lat_min, data.lat_max].map(|lat| projection.project(lon, lat))
        })
        .flatten()
        .map(|(_, v)| y.map_f64(v))
        .filter(|v| v.is_finite())
        .fold(None, |span, v| match span {
            None => Some((v, v)),
            Some((top, bottom)) => Some((f64::min(top, v), f64::max(bottom, v))),
        })
}

/// A band a plot gave up at its right for its legend: the plot's path, the
/// name its legend carries ([`legend_name`]), whether it was measured against
/// resolved scales (as opposed to an unmeasured pre-scale guess), and the width
/// the plot gave up, the gap included.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RightBand {
    /// The plot's path.
    pub(crate) path: String,
    /// The name the legend carries, `None` when the heading is suppressed or
    /// for an unmeasured guess.
    pub(crate) name: Option<String>,
    /// `true` once measured from the plot's scales, `false` for a pre-scale
    /// guess so suppressed-label legends still retain their high-water width.
    pub(crate) measured: bool,
    /// What the plot gives up, the gap included.
    pub(crate) width: f32,
}

/// The plots whose legend is drawn at their right, each with the band it takes
/// (the gap and `right_block_width`): the plots the file puts a legend on, whose scales
/// call for one, and whose legend the file does not put under them. The
/// composition carves a band that wide out of each of these plots
/// ([`carve_right`]) and draws them again if what it guessed is not this.
///
/// `before` is the last composition's bands. A plot whose legend names the
/// column it named there keeps a band at least as wide as it had: a number
/// legend's width follows its domain, and a brush that filters the rows moves
/// the domain, so a band sized afresh on each composition would move the plot
/// under the gesture and draw it twice each time. A band grows and does not
/// shrink while its column stays the same, a step of [`spacing::SPACE_2`] at a
/// time, and is measured afresh for a new column
/// (`a_band_keeps_its_width_for_the_same_column_and_is_measured_afresh_for_another`).
#[must_use]
pub(crate) fn right_legend_bands(plots: &[PlotHandle], before: &[RightBand]) -> Vec<RightBand> {
    let fresh = plots
        .iter()
        .filter_map(|plot| {
            let legends = right_legends_of(plot);
            let first = legends.first()?;
            // The band holds each block, so it is as wide as the widest. With
            // more than one, the heading that decides whether the band keeps
            // its width is all of their names.
            let width = legends
                .iter()
                .map(|legend| spacing::CONTROL_GAP + right_block_width(legend))
                .fold(0.0_f32, f32::max);
            let name = if legends.len() == 1 {
                first.name.clone()
            } else {
                Some(
                    legends
                        .iter()
                        .map(|legend| legend.name.as_deref().unwrap_or_default())
                        .collect::<Vec<_>>()
                        .join("\u{1f}"),
                )
            };
            Some(RightBand {
                path: plot.path.clone(),
                name,
                measured: true,
                width,
            })
        })
        .collect();
    keep_wider(fresh, before)
}

/// How far a ramp's or a stack of steps' values stand from it at a plot's
/// right, in logical points: [`spacing::ICON_LABEL_GAP`], or for a legend that
/// writes a `tickSize:` the tick and [`spacing::SPACE_1`] after it, as
/// [`value_gap`] is under a plot.
fn side_gap(tick: Option<f32>) -> f32 {
    tick.map_or(spacing::ICON_LABEL_GAP, |tick| tick + spacing::SPACE_1)
}

/// The width of the block `legend` draws at a plot's right, in logical
/// points: its own `width:` when it writes one, and otherwise
/// [`block_width_of`] with the room its `tickSize:` and its left and right
/// margins take beside it. A legend that writes none of them takes
/// [`block_width_of`] alone
/// (`a_plot_with_one_colour_legend_keeps_its_band_and_its_block`).
fn right_block_width(legend: &PlotLegend) -> f32 {
    let options = &legend.options;
    if let Some(width) = options.width {
        return width;
    }
    block_width_in(&legend.spec, legend.name.as_deref(), &options.words)
        + tick_room(&legend.spec, options)
        + options.margin_left.unwrap_or(0.0)
        + options.margin_right.unwrap_or(0.0)
}

/// What a `tickSize:` adds to the width of a ramp's or a stack of steps' block
/// at a plot's right: how much further its values stand from it
/// ([`side_gap`]). Nothing for a list, which draws no tick.
fn tick_room(legend: &LegendSpec, options: &LegendOptions) -> f32 {
    match legend {
        LegendSpec::Categorical { .. } | LegendSpec::Symbols { .. } => 0.0,
        _ => (side_gap(options.tick_size) - spacing::ICON_LABEL_GAP).max(0.0),
    }
}

/// The bands `fresh` measured, each widened to the band `before` gave the same
/// plot when its legend carried the same heading. An unmeasured band in
/// `before` (`measured == false`) is a guess made before the scales existed and
/// keeps nothing, while a measured suppressed-label legend (`measured == true,
/// name == None`) retains its high-water width across brushes.
fn keep_wider(fresh: Vec<RightBand>, before: &[RightBand]) -> Vec<RightBand> {
    fresh
        .into_iter()
        .map(|mut band| {
            let kept = before
                .iter()
                .find(|old| old.path == band.path && old.measured && old.name == band.name)
                .map_or(0.0, |old| old.width);
            band.width = band.width.max(kept);
            band
        })
        .collect()
}

/// Whether two lists of bands carve the same plots by the same widths: what
/// decides whether the composition draws its plots again. The names are left
/// out, since a guess made before the scales existed has none and carves what
/// a named band of the same width carves.
#[must_use]
pub(crate) fn same_carving(a: &[RightBand], b: &[RightBand]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.path == b.path && a.width == b.width)
}

/// The reserved column a counting aggregate lands in. `fill: { count: }` binds
/// a fill channel to it, since no column of the author's holds a count, so a
/// plot whose fill is this column is a fill the transform produced. Matched as a
/// literal because the constant is private to `brightfield-render` (its title
/// code matches the same literal); the legend tests over a hexbin go red if the
/// alias is renamed.
const COUNT_COLUMN: &str = "__bf_count";

/// What a legend over a count is named: the word vgplot gives a counting
/// aggregate, which `exprLabel` in its `plot-renderer.js` makes of `count(*)`.
const COUNT_NAME: &str = "count";

/// What a legend over a heatmap is named: the name vgplot gives the grid a
/// heatmap smooths, `DENSITY` in its `Grid2DMark.js`.
const DENSITY_NAME: &str = "density";

/// The name the page draws over `plot`'s colour legend: [`legend_name`], with
/// `(%)` after a column's or a transform's on a scale of numbers in percent, as
/// on an axis.
fn colour_legend_name(plot: &PlotHandle, spec: &LegendSpec) -> Option<String> {
    let name = legend_name(plot)?;
    Some(match plot.legend_label {
        _ if matches!(spec, LegendSpec::Categorical { .. }) => name.to_string(),
        AxisTitle::Override(_) => name.to_string(),
        _ => plot.legends.colour_options.words.named(name),
    })
}

/// The name the legend over `plot`'s fill carries over its ramp or its swatches.
///
/// An explicit `label:` on the plot's `legend: color` takes precedence (and
/// `label: null` or `label: ""` suppresses the name); otherwise the plot's own
/// `colorLabel` attribute applies (`colorLabel: null` or `colorLabel: ""`
/// suppresses the name). Otherwise a fill that is a column is named for the
/// column, and a fill the transform produced has no column of the author's to
/// name, so it is named for the transform: `density` for a heatmap, a dense line
/// or a raster tile, and `count`
/// for a hexbin coloured by `fill: { count: }`, a raster, or any other mark
/// whose fill is the count. A raster and a heatmap set no fill channel and
/// colour by their bins all the same, so a plot with none is named for them.
/// The first such mark in draw order gives the word. `None` when the label is
/// suppressed or neither a column nor a transform names it.
#[must_use]
pub fn legend_name(plot: &PlotHandle) -> Option<&str> {
    match &plot.legend_label {
        AxisTitle::Override(label) => return Some(label.as_str()),
        AxisTitle::Suppress => return None,
        AxisTitle::Derive => {}
    }
    let column = plot.fill_column.as_deref();
    if let Some(column) = column.filter(|column| *column != COUNT_COLUMN) {
        return Some(plot.column_label(column));
    }
    let transform = plot.marks.iter().find_map(|kind| match kind {
        MarkKind::Heatmap | MarkKind::DenseLine | MarkKind::RasterTile => Some(DENSITY_NAME),
        MarkKind::Hexbin | MarkKind::Raster => Some(COUNT_NAME),
        _ => None,
    });
    transform.or(column.map(|_| COUNT_NAME))
}

/// The legend blocks the page draws in a band at their plot's right, as `(plot
/// index, legend, band)`, in plot order: [`blocks`] with the band each plot gave
/// up for its legend ([`PlotHandle::legend_right`]). The band is on the page
/// plane, beside the plot's rect.
#[must_use]
pub fn right_blocks(composed: &Composed) -> Vec<(usize, LegendSpec, Rect)> {
    blocks(composed)
        .into_iter()
        .filter_map(|(i, legend)| {
            let band = composed.plots[i].legend_right?;
            Some((i, legend, band))
        })
        .collect()
}

/// Draw every plot's legends that sit at its right, into the band the plot
/// gave up for them: beside the chart they describe. The band is level with the
/// plot's top, or for a titled plot with the top of its frame, under the title
/// row ([`below_title`]).
///
/// `origin` is the raster rect's top-left in window-space coordinates, so a band
/// on the page plane lands where the composition put it. The band runs from that
/// top to the plot's foot, so that is the room a block has. A number legend's ramp gives way
/// to that room, and its value labels do not (`draw_block` says how).
///
/// A plot with more than one legend ([`right_legends_of`]) stacks them down
/// the band. Each is offered an even share of the room that is left, and one
/// that takes less leaves the rest to those under it, so no block is drawn
/// over another (`the_legends_of_one_band_stand_one_under_the_other`). Each is
/// cut at the foot of its share, and one the band has no room left for is not
/// drawn and not reported.
///
/// A legend's own `width:`, `height:` and margins give it a box in its share
/// ([`LegendOptions::at_right`]) and a `height:` lets its ramp or steps run
/// that box's height
/// (`a_legend_at_a_plots_right_reads_its_own_size_ticks_and_margins`). A
/// `tickSize:` draws a tick from the ramp or steps to each value
/// (`a_tick_runs_from_a_ramp_at_a_plots_right_to_each_value`).
///
/// The ink is the page's ([`Composed::mode`]) rather than the chrome's, because
/// the band is part of the page: the block is drawn on the page's background,
/// beside the plot.
///
/// Returns each legend drawn, with the rect its block covers and the rows,
/// ramp or steps in it.
pub fn draw_right_legends(
    ui: &egui::Ui,
    origin: egui::Pos2,
    composed: &Composed,
) -> Vec<DrawnLegend> {
    let mode = composed.mode;
    let mut drawn = Vec::new();
    for (i, plot) in composed.plots.iter().enumerate() {
        let Some(rect) = plot.legend_right else {
            continue;
        };
        let band = egui::Rect::from_min_size(
            origin + egui::vec2(rect.x as f32, rect.y as f32),
            egui::vec2(rect.width as f32, rect.height as f32),
        );
        let legends = right_legends_of(plot);
        let count = legends.len();
        let mut top = band.top();
        for (k, legend) in legends.into_iter().enumerate() {
            if k > 0 && top >= band.bottom() {
                break;
            }
            let bottom = if k + 1 == count {
                band.bottom()
            } else {
                top + (band.bottom() - top) / (count - k) as f32
            };
            let share = egui::Rect::from_min_max(
                egui::pos2(band.left(), top),
                egui::pos2(band.right(), bottom),
            );
            // The legend's own box in its share: the share itself for a
            // legend that writes no size and no margin.
            let room = legend.options.at_right(share);
            let mut parts = Vec::new();
            let block = draw_block(
                &ui.painter_at(room),
                room.min,
                room.width(),
                room.bottom(),
                &BlockLegend {
                    legend: &legend.spec,
                    name: legend.name.as_deref(),
                    options: &legend.options,
                    held: act_of(composed, &legend, &plot.path).and_then(|act| act.held.as_ref()),
                },
                mode,
                &mut parts,
            );
            top =
                block.bottom() + legend.options.margin_bottom.unwrap_or(0.0) + spacing::CONTROL_GAP;
            // The painter cuts the block at its room, and so does what it
            // reports, so the ring round it stands its gap off what the band
            // holds rather than off a whole block a narrow band could not hold.
            drawn.push(DrawnLegend {
                plot: Some(i),
                plot_path: plot.path.clone(),
                legend,
                rect: block.intersect(room),
                parts: parts_within(parts, room),
            });
        }
    }
    drawn
}

/// [`draw_right_legends`], as the rect each block drew with the index of the
/// plot it describes.
pub fn draw_right(
    ui: &egui::Ui,
    origin: egui::Pos2,
    composed: &Composed,
) -> Vec<(usize, egui::Rect)> {
    draw_right_legends(ui, origin, composed)
        .into_iter()
        .filter_map(|drawn| Some((drawn.plot?, drawn.rect)))
        .collect()
}

/// `parts` cut at `room`, without those the room cut away whole.
fn parts_within(parts: Vec<LegendPart>, room: egui::Rect) -> Vec<LegendPart> {
    parts
        .into_iter()
        .filter_map(|part| {
            let cut = |rect: egui::Rect| Some(rect.intersect(room)).filter(|r| r.is_positive());
            Some(match part {
                LegendPart::Entry { index, rect } => LegendPart::Entry {
                    index,
                    rect: cut(rect)?,
                },
                // The ramp's own extent is kept, so a value is read along
                // the ramp as it was laid out and not along what is left of it.
                LegendPart::Ramp {
                    rect,
                    whole,
                    horizontal,
                } => LegendPart::Ramp {
                    rect: cut(rect)?,
                    whole,
                    horizontal,
                },
                LegendPart::Step { index, rect } => LegendPart::Step {
                    index,
                    rect: cut(rect)?,
                },
            })
        })
        .collect()
}

/// Draw every plot's colour legend that sits in a band under it, each into the
/// rect the layout reserved for it.
///
/// `origin` is the raster rect's top-left in window-space coordinates, so a band
/// on the page plane lands where the layout put it. The painter is clipped to
/// the band, so a long list of categories is cut at the band's right edge and
/// never drawn over the plot or past the tile.
///
/// Returns each legend drawn, with the band it was drawn in and the rows, ramp
/// or steps in it.
pub fn draw_below_legends(
    ui: &egui::Ui,
    origin: egui::Pos2,
    composed: &Composed,
    mode: Mode,
) -> Vec<DrawnLegend> {
    let mut drawn = Vec::new();
    for (i, legend, rect) in below_blocks(composed) {
        let plot = &composed.plots[i];
        let band = egui::Rect::from_min_size(
            origin + egui::vec2(rect.x as f32, rect.y as f32),
            egui::vec2(rect.width as f32, rect.height as f32),
        );
        let legend = PlotLegend {
            channel: LegendChannel::Color,
            path: plot.legends.colour_path.clone(),
            name: colour_legend_name(plot, &legend),
            spec: legend,
            options: plot.legends.colour_options.clone(),
        };
        let mut parts = Vec::new();
        below_block(
            &ui.painter_at(band),
            band,
            &BlockLegend {
                legend: &legend.spec,
                name: legend.name.as_deref(),
                options: &legend.options,
                held: act_of(composed, &legend, &plot.path).and_then(|act| act.held.as_ref()),
            },
            mode,
            &mut parts,
        );
        drawn.push(DrawnLegend {
            plot: Some(i),
            plot_path: plot.path.clone(),
            legend,
            rect: band,
            parts: parts_within(parts, band),
        });
    }
    drawn
}

/// [`draw_below_legends`], as the band each block was drawn in with the index
/// of its plot.
pub fn draw_below(
    ui: &egui::Ui,
    origin: egui::Pos2,
    composed: &Composed,
    mode: Mode,
) -> Vec<(usize, egui::Rect)> {
    draw_below_legends(ui, origin, composed, mode)
        .into_iter()
        .filter_map(|drawn| Some((drawn.plot?, drawn.rect)))
        .collect()
}

/// Draw the legends that stand on the page by themselves
/// ([`Composed::page_legends`]), each into its own box, as a legend under a
/// plot is drawn: its name, then its ramp, its steps or its row of swatches or
/// shapes. The painter is clipped to the box.
///
/// `origin` is the raster rect's top-left in window-space coordinates. The ink
/// is the page's ([`Composed::mode`]).
///
/// Returns each legend drawn, with its box and the rows, ramp or steps in it.
pub fn draw_page_legends(
    ui: &egui::Ui,
    origin: egui::Pos2,
    composed: &Composed,
) -> Vec<DrawnLegend> {
    composed
        .page_legends
        .iter()
        .map(|page| {
            let band = egui::Rect::from_min_size(
                origin + egui::vec2(page.rect.x as f32, page.rect.y as f32),
                egui::vec2(page.rect.width as f32, page.rect.height as f32),
            );
            let mut parts = Vec::new();
            below_block(
                &ui.painter_at(band),
                band,
                &BlockLegend {
                    legend: &page.legend.spec,
                    name: page.legend.name.as_deref(),
                    options: &page.legend.options,
                    held: act_of(composed, &page.legend, &page.plot_path)
                        .and_then(|act| act.held.as_ref()),
                },
                composed.mode,
                &mut parts,
            );
            DrawnLegend {
                plot: None,
                plot_path: page.plot_path.clone(),
                legend: page.legend.clone(),
                rect: band,
                parts: parts_within(parts, band),
            }
        })
        .collect()
}

/// What a block draws: the legend, the name over or beside it, and the
/// legend's own options.
struct BlockLegend<'a> {
    legend: &'a LegendSpec,
    name: Option<&'a str>,
    options: &'a LegendOptions,
    /// What the legend's selection holds of its column: the names chosen,
    /// whose rows stay whole while the rest dim, or the range brushed, which
    /// is drawn on the ramp. `None` for a legend with no selection to
    /// publish to and for one whose selection is empty.
    held: Option<&'a LegendHeld>,
}

/// The legend that publishes as `legend` of the plot at `plot_path`, among
/// those `composed` was composed with: the one bound at the legend's own path
/// to that plot, on the legend's channel.
#[must_use]
pub fn act_of<'a>(
    composed: &'a Composed,
    legend: &PlotLegend,
    plot_path: &str,
) -> Option<&'a LegendAct> {
    let path = legend.path.as_deref()?;
    composed.legend_acts.iter().find(|act| {
        act.binding.legend_path.0 == path
            && act.binding.plot_path.0 == plot_path
            && act.binding.channel == legend.channel
    })
}

/// The range a legend's selection holds, drawn on the ramp among `parts` in
/// the ink a brush on a plot is drawn in. Nothing is drawn for a legend with
/// no ramp or no range held.
fn paint_held_span(
    painter: &egui::Painter,
    parts: &[LegendPart],
    legend: &LegendSpec,
    held: Option<&LegendHeld>,
    mode: Mode,
) {
    let Some(LegendHeld::Span(lo, hi)) = held else {
        return;
    };
    let Some(ramp) = ramp_among(parts, legend) else {
        return;
    };
    paint_span(painter, ramp.span_rect(*lo, *hi), mode);
}

/// The ramp among a legend's `parts`, with the scale `legend` gives it.
fn ramp_among(parts: &[LegendPart], legend: &LegendSpec) -> Option<RampDrawn> {
    let scale = RampScale::of(legend)?;
    parts.iter().find_map(|part| match part {
        LegendPart::Ramp {
            whole, horizontal, ..
        } => Some(RampDrawn {
            rect: *whole,
            horizontal: *horizontal,
            scale,
        }),
        _ => None,
    })
}

/// A brushed span of a ramp, in the ink of a brush on a plot.
pub fn paint_span(painter: &egui::Painter, span: egui::Rect, mode: Mode) {
    let tokens = match mode {
        Mode::Light => &meridian_design::chrome::OVERLAY_LIGHT,
        Mode::Dark => &meridian_design::chrome::OVERLAY_DARK,
    };
    painter.rect_filled(span, 0.0, crate::design::to_color32(tokens.brush_fill));
    painter.rect_stroke(
        span,
        0.0,
        egui::Stroke::new(1.0, crate::design::to_color32(tokens.brush_border)),
        egui::StrokeKind::Inside,
    );
}

impl DrawnLegend {
    /// The legend's ramp as it was drawn, when it has one a brush reads.
    #[must_use]
    pub fn ramp(&self) -> Option<RampDrawn> {
        ramp_among(&self.parts, &self.legend.spec)
    }

    /// This legend with its block and its parts cut at `clip`, without the
    /// parts the clip cuts away whole, so a part a pane hides takes no
    /// pointer.
    #[must_use]
    pub fn within(mut self, clip: egui::Rect) -> Self {
        self.rect = self.rect.intersect(clip);
        self.parts = parts_within(self.parts, clip);
        self
    }
}

/// One row of a list of swatches or shapes: its label, its ink, and its shape
/// with whether that is filled in, or `None` for a swatch.
struct ListRow<'a> {
    label: &'a str,
    ink: egui::Color32,
    symbol: Option<(brightfield_render::symbol::Symbol, bool)>,
    /// Whether the row is drawn dimmed: its legend's selection holds names,
    /// and not this one.
    dim: bool,
}

impl ListRow<'_> {
    /// `ink` as this row wears it: at [`UNCHOSEN_OPACITY`] on a dimmed row.
    fn faded(&self, ink: egui::Color32) -> egui::Color32 {
        if self.dim {
            ink.gamma_multiply(UNCHOSEN_OPACITY)
        } else {
            ink
        }
    }

    /// Draw the row's swatch or shape in `cell`, a swatch's square.
    fn paint(&self, painter: &egui::Painter, cell: egui::Rect) {
        match self.symbol {
            None => {
                painter.rect_filled(cell, 0.0, self.faded(self.ink));
            }
            Some((symbol, filled)) => {
                channels::paint_symbol(painter, cell, symbol, filled, self.faded(self.ink))
            }
        }
    }
}

/// The rows of a legend that is a list: a categorical colour legend's swatches
/// or a symbol legend's shapes. A shape with no colour of its own wears `ink`.
/// Empty for a legend that is a ramp or steps. A row whose name `held` does
/// not hold is dimmed while it holds names ([`dimmed`]).
fn list_rows<'a>(
    legend: &'a LegendSpec,
    ink: egui::Color32,
    held: Option<&LegendHeld>,
) -> Vec<ListRow<'a>> {
    let dim = dimmed(&legend.labels(), held);
    let dim = |i: usize| dim.get(i).copied().unwrap_or(false);
    match legend {
        LegendSpec::Categorical { entries } => entries
            .iter()
            .enumerate()
            .map(|(i, entry)| ListRow {
                label: &entry.label,
                ink: chart_ink(entry.colour),
                symbol: None,
                dim: dim(i),
            })
            .collect(),
        LegendSpec::Symbols { entries } => entries
            .iter()
            .enumerate()
            .map(|(i, entry)| ListRow {
                label: &entry.label,
                ink: entry.colour.map_or(ink, chart_ink),
                symbol: Some((entry.symbol, entry.filled)),
                dim: dim(i),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// How far the ring stands off the legend block, in points.
pub const RING_GAP: f32 = 4.0;
/// The ring's stroke, in points.
pub const RING_WIDTH: f32 = 1.0;

/// The ring round a legend `block`: the block grown by [`RING_GAP`], cut back
/// on a side where that would reach into `data`, the plot's data area, so the
/// ring does not lie over a mark (`the_ring_stays_outside_the_data_area`).
#[must_use]
pub fn ring_rect(block: egui::Rect, data: egui::Rect) -> egui::Rect {
    let mut ring = block.expand(RING_GAP);
    if block.left() >= data.right() {
        ring.min.x = ring.min.x.max(data.right());
    }
    if block.top() >= data.bottom() {
        ring.min.y = ring.min.y.max(data.bottom());
    }
    ring
}

/// The widest the ramp under a plot runs, in logical points. The ramp is one
/// strip for each colour [`ramp_strip_colours`] samples, each a whole number of
/// points wide, so it runs a little short of this where the strips do not divide it.
pub const BELOW_RAMP_MAX_WIDTH: f32 = 240.0;

/// The height of the ramp under a plot, in logical points: a swatch's height, so
/// the ramp and the categorical swatches share a row's weight.
pub const BELOW_RAMP_HEIGHT: f32 = control::ICON_XS;

/// One legend block in the `band` under its plot: the legend's name at the left,
/// then for a continuous scale a ramp running left to right — the low end at its
/// left — with the domain's two ends under it (and a diverging scale's pivot
/// under its middle), or for a categorical scale a swatch and its label for each
/// category, in a row. The block is centred on the band's height.
///
/// The name is cut short inside [`MAX_BLOCK_WIDTH`] (or half the band's width
/// after the gap on a narrow plot), so common column names fit whole while
/// leaving room for the ramp or swatches after what is drawn of it. `name` is
/// [`legend_name`]'s, and `None` for a plot whose fill is neither a column nor
/// a transform's output, which draws no legend through [`LegendSpec::of_plot`].
///
/// Returns `band`: the block is centred in it, and the band is the block.
pub fn draw_below_block(
    painter: &egui::Painter,
    band: egui::Rect,
    legend: &LegendSpec,
    name: Option<&str>,
    mode: Mode,
) -> egui::Rect {
    below_block(
        painter,
        band,
        &BlockLegend {
            legend,
            name,
            options: &LegendOptions::default(),
            held: None,
        },
        mode,
        &mut Vec::new(),
    )
}

/// The gap between a ramp or a row of steps under a plot and the values under
/// it, in logical points: [`spacing::SPACE_2`], or for a legend that writes a
/// `tickSize:` the tick and [`spacing::SPACE_1`] under it.
fn value_gap(tick: Option<f32>) -> f32 {
    tick.map_or(spacing::SPACE_2, |tick| tick + spacing::SPACE_1)
}

/// The tick a legend that writes a `tickSize:` draws from the foot of its ramp
/// at `x` down to the value under it. A legend that writes none draws none.
fn below_tick(painter: &egui::Painter, x: f32, foot: f32, tick: Option<f32>, ink: egui::Color32) {
    if let Some(tick) = tick.filter(|tick| *tick > 0.0) {
        painter.vline(x, foot..=foot + tick, egui::Stroke::new(1.0, ink));
    }
}

/// [`draw_below_block`] for a legend with its own options, which also lists
/// the rows, ramp or steps it draws in `parts`.
///
/// The block is drawn in the box the options ask for
/// ([`LegendOptions::boxed`]): `band` itself for a legend with no size or margin of its own. A list
/// that writes `columns:` is laid out in that many columns, filled one after
/// the other, each as wide as its share of the room after the name. Its rows
/// are centred on the box's height, and start at the box's top when they are
/// taller than it, so the first rows are the ones kept. A ramp
/// under a `width:` runs the box's width and not [`BELOW_RAMP_MAX_WIDTH`].
fn below_block(
    painter: &egui::Painter,
    band: egui::Rect,
    block: &BlockLegend<'_>,
    mode: Mode,
    parts: &mut Vec<LegendPart>,
) -> egui::Rect {
    let BlockLegend {
        legend,
        name,
        options,
        held,
    } = *block;
    let whole = band;
    let band = options.boxed(band);
    let tick = options.tick_size;
    let reach = if options.width.is_some() {
        f32::INFINITY
    } else {
        BELOW_RAMP_MAX_WIDTH
    };
    let sem = semantic(mode.is_dark());
    let ink = crate::design::to_color32(sem.text.secondary);
    let name_ink = crate::design::to_color32(sem.text.primary);
    let font = egui::FontId::proportional(typography::UI_SIZE);
    let name_room = MAX_BLOCK_WIDTH.min(((band.width() - spacing::CONTROL_GAP) / 2.0).max(0.0));
    let name = name.map(|name| text_ink::fit(painter, name, font.clone(), name_room, name_ink));
    // Where the name's row is centred: the band's middle for swatches, the
    // ramp's for a ramp, whose values hang under it.
    let name_at = |painter: &egui::Painter, left: f32, centre: f32| -> f32 {
        let Some(galley) = &name else {
            return left;
        };
        let size = galley.size();
        painter.galley(
            egui::pos2(left, centre - size.y / 2.0),
            galley.clone(),
            name_ink,
        );
        left + size.x + spacing::CONTROL_GAP
    };
    let at = BelowRamp {
        band,
        reach,
        tick,
        font: &font,
        ink,
        words: &options.words,
    };
    match legend {
        LegendSpec::Categorical { .. } | LegendSpec::Symbols { .. } => {
            let rows = list_rows(legend, ink, held);
            let centre = band.center().y;
            let mut x = name_at(painter, band.left(), centre);
            let swatch = control::ICON_XS;
            if let Some(columns) = options.columns {
                let per_column = rows.len().div_ceil(columns).max(1);
                let cell = ((band.right() - x) / columns as f32).max(0.0);
                let step = swatch + spacing::SPACE_2;
                // Centred on the band, or from the band's top when the rows
                // are taller than it, so the rows cut away are the last.
                let top =
                    (centre - (per_column as f32 * step - spacing::SPACE_2) / 2.0).max(band.top());
                let label_room = cell - swatch - spacing::ICON_LABEL_GAP - spacing::CONTROL_GAP;
                for (i, row) in rows.iter().enumerate() {
                    // A column too narrow for a swatch and a letter draws no
                    // row, so none is drawn over the next column.
                    if label_room <= 0.0 {
                        break;
                    }
                    let left = x + (i / per_column) as f32 * cell;
                    let middle = top + (i % per_column) as f32 * step + swatch / 2.0;
                    let rect = egui::Rect::from_center_size(
                        egui::pos2(left + swatch / 2.0, middle),
                        egui::vec2(swatch, swatch),
                    );
                    row.paint(painter, rect);
                    let ink = row.faded(ink);
                    let galley = text_ink::fit(painter, row.label, font.clone(), label_room, ink);
                    let label_x = rect.right() + spacing::ICON_LABEL_GAP;
                    let label_right = label_x + galley.size().x;
                    painter.galley(
                        egui::pos2(label_x, middle - galley.size().y / 2.0),
                        galley,
                        ink,
                    );
                    parts.push(LegendPart::Entry {
                        index: i,
                        rect: egui::Rect::from_min_max(
                            rect.min,
                            egui::pos2(label_right, rect.bottom()),
                        ),
                    });
                }
            } else {
                for (i, row) in rows.iter().enumerate() {
                    if x >= band.right() {
                        break;
                    }
                    let rect = egui::Rect::from_center_size(
                        egui::pos2(x + swatch / 2.0, centre),
                        egui::vec2(swatch, swatch),
                    );
                    row.paint(painter, rect);
                    let ink = row.faded(ink);
                    let galley = painter.layout_no_wrap(row.label.to_owned(), font.clone(), ink);
                    let label_x = rect.right() + spacing::ICON_LABEL_GAP;
                    painter.galley(
                        egui::pos2(label_x, centre - galley.size().y / 2.0),
                        galley.clone(),
                        ink,
                    );
                    parts.push(LegendPart::Entry {
                        index: i,
                        rect: egui::Rect::from_min_max(
                            rect.min,
                            egui::pos2(label_x + galley.size().x, rect.bottom()),
                        ),
                    });
                    x = label_x + galley.size().x + spacing::CONTROL_GAP;
                }
            }
        }
        LegendSpec::Sequential { min, max, stops } => {
            let ramp = below_ramp(painter, &at, stops, &name_at);
            parts.push(LegendPart::Ramp {
                rect: ramp,
                whole: ramp,
                horizontal: true,
            });
            below_value(painter, ramp, egui::Align::Min, *min, &at);
            below_value(painter, ramp, egui::Align::Max, *max, &at);
        }
        LegendSpec::Log {
            min,
            max,
            stops,
            ticks,
        } => {
            let ramp = below_ramp(painter, &at, stops, &name_at);
            parts.push(LegendPart::Ramp {
                rect: ramp,
                whole: ramp,
                horizontal: true,
            });
            let mut values = vec![(0.0, *min)];
            values.extend(ticks.iter().map(|v| (log_fraction(*min, *max, *v), *v)));
            values.push((1.0, *max));
            below_values(painter, ramp, &values, &at);
        }
        LegendSpec::Curved { curve, stops } => {
            let ramp = below_ramp(painter, &at, stops, &name_at);
            parts.push(LegendPart::Ramp {
                rect: ramp,
                whole: ramp,
                horizontal: true,
            });
            below_values(painter, ramp, &curve_values(curve), &at);
        }
        LegendSpec::Diverging {
            min,
            max,
            pivot,
            stops,
        } => {
            let ramp = below_ramp(painter, &at, stops, &name_at);
            parts.push(LegendPart::Ramp {
                rect: ramp,
                whole: ramp,
                horizontal: true,
            });
            below_value(painter, ramp, egui::Align::Min, *min, &at);
            below_value(painter, ramp, egui::Align::Center, *pivot, &at);
            below_value(painter, ramp, egui::Align::Max, *max, &at);
        }
        LegendSpec::Steps { colours, edges } => {
            below_steps(painter, &at, colours, edges, &name_at, parts);
        }
    }
    paint_held_span(painter, parts, legend, held, mode);
    whole
}

/// Where and in what a ramp or a row of steps under a plot is drawn: the box,
/// the widest it runs, the tick its legend writes, and the font, ink and
/// wording of its values.
struct BelowRamp<'a> {
    band: egui::Rect,
    reach: f32,
    tick: Option<f32>,
    font: &'a egui::FontId,
    ink: egui::Color32,
    words: &'a LegendWords,
}

/// Where the ramp under a plot starts: the left edge after the name, the top of
/// the ramp's row, and the width the ramp has to run in. The ramp and the row of
/// values under it are centred together on the band's height, and the name is
/// drawn first, level with the ramp.
fn below_origin(
    painter: &egui::Painter,
    at: &BelowRamp<'_>,
    name_at: &dyn Fn(&egui::Painter, f32, f32) -> f32,
) -> (f32, f32, f32) {
    let band = at.band;
    let value_height = painter
        .layout_no_wrap(String::from("0"), at.font.clone(), egui::Color32::WHITE)
        .size()
        .y;
    let rows = BELOW_RAMP_HEIGHT + value_gap(at.tick) + value_height;
    let top = band.center().y - rows / 2.0;
    let left = name_at(painter, band.left(), top + BELOW_RAMP_HEIGHT / 2.0);
    let room = (band.right() - left).clamp(0.0, at.reach);
    (left, top, room)
}

/// The steps under a plot: one flat block for each, equal in width, the lowest at
/// the left, with the value each begins at under its left edge and the highest
/// step's upper bound under the right end of the last.
///
/// Each block is whole points wide, so no two share a fractional edge for the
/// rasteriser to blend into a seam, and the row is at most
/// [`BELOW_RAMP_MAX_WIDTH`] wide. A value is drawn when it stands clear of the
/// one before it; the two at the ends are always drawn, and each is kept inside
/// the row's own extent, as the ramp's are. A band with less width than a point
/// for each step draws the name alone.
fn below_steps(
    painter: &egui::Painter,
    at: &BelowRamp<'_>,
    colours: &[[f32; 4]],
    edges: &[f64],
    name_at: &dyn Fn(&egui::Painter, f32, f32) -> f32,
    parts: &mut Vec<LegendPart>,
) {
    let (font, ink) = (at.font, at.ink);
    let (left, top, room) = below_origin(painter, at, name_at);
    let Some(block) = step_block_size(room, colours.len()) else {
        return;
    };
    let steps = colours.len();
    let row = egui::Rect::from_min_size(
        egui::pos2(left, top),
        egui::vec2(block * steps as f32, BELOW_RAMP_HEIGHT),
    );
    for (i, colour) in colours.iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            egui::pos2(row.left() + i as f32 * block, row.top()),
            egui::vec2(block, row.height()),
        );
        painter.rect_filled(rect, 0.0, chart_ink(*colour));
        parts.push(LegendPart::Step { index: i, rect });
    }
    let galleys: Vec<_> = edges
        .iter()
        .map(|value| {
            text_ink::fit(
                painter,
                &at.words.text(*value),
                font.clone(),
                row.width(),
                ink,
            )
        })
        .collect();
    // Each value's extent along the row, the ends kept inside the row.
    let spans: Vec<(f32, f32)> = galleys
        .iter()
        .enumerate()
        .map(|(i, galley)| {
            let width = galley.size().x;
            let at = row.left() + i as f32 * block;
            let start = if i == 0 {
                row.left()
            } else if i == steps {
                row.right() - width
            } else {
                at - width / 2.0
            };
            (start, start + width)
        })
        .collect();
    for i in kept_labels(&spans, spacing::CONTROL_GAP) {
        let line = (row.left() + i as f32 * block).clamp(row.left() + 0.5, row.right() - 0.5);
        below_tick(painter, line, row.bottom(), at.tick, ink);
        painter.galley(
            egui::pos2(spans[i].0, row.bottom() + value_gap(at.tick)),
            galleys[i].clone(),
            ink,
        );
    }
}

/// The ramp under a plot, as [`RAMP_STRIPS`] adjacent solid strips, the low end
/// at the left, and the rect it fills. The name is drawn first, level with the
/// ramp, and the ramp starts after it; the ramp and the row of values under it
/// are centred together on the band's height.
///
/// Each strip is whole points wide, so no two share a fractional edge for the
/// rasteriser to blend into a seam, and the ramp is at most
/// [`BELOW_RAMP_MAX_WIDTH`] wide.
fn below_ramp(
    painter: &egui::Painter,
    at: &BelowRamp<'_>,
    stops: &[[f32; 4]],
    name_at: &dyn Fn(&egui::Painter, f32, f32) -> f32,
) -> egui::Rect {
    let (left, top, room) = below_origin(painter, at, name_at);
    let strip = (room / RAMP_STRIPS as f32).floor().max(1.0);
    let ramp = egui::Rect::from_min_size(
        egui::pos2(left, top),
        egui::vec2(strip * RAMP_STRIPS as f32, BELOW_RAMP_HEIGHT),
    );
    for (j, colour) in ramp_strip_colours(stops).iter().enumerate() {
        let strip_rect = egui::Rect::from_min_size(
            egui::pos2(ramp.left() + j as f32 * strip, ramp.top()),
            egui::vec2(strip, ramp.height()),
        );
        painter.rect_filled(strip_rect, 0.0, chart_ink(*colour));
    }
    ramp
}

/// A domain value under `ramp`: its left end for [`egui::Align::Min`], its middle
/// for [`egui::Align::Center`], its right end for [`egui::Align::Max`], each
/// kept inside the ramp's own extent so no value hangs past the end it names.
fn below_value(
    painter: &egui::Painter,
    ramp: egui::Rect,
    at: egui::Align,
    value: f64,
    written: &BelowRamp<'_>,
) {
    let (font, ink, tick) = (written.font, written.ink, written.tick);
    let galley = text_ink::fit(
        painter,
        &written.words.text(value),
        font.clone(),
        ramp.width(),
        ink,
    );
    let left = match at {
        egui::Align::Min => ramp.left(),
        egui::Align::Center => ramp.center().x - galley.size().x / 2.0,
        egui::Align::Max => ramp.right() - galley.size().x,
    };
    let line = match at {
        egui::Align::Min => ramp.left() + 0.5,
        egui::Align::Center => ramp.center().x,
        egui::Align::Max => ramp.right() - 0.5,
    };
    below_tick(painter, line, ramp.bottom(), tick, ink);
    painter.galley(
        egui::pos2(left, ramp.bottom() + value_gap(tick)),
        galley,
        ink,
    );
}

/// The values a bent ramp names, each by its place along the ramp, low first: its
/// ends, and between them a diverging ramp's pivot or the powers of a logarithm's
/// base.
fn curve_values(curve: &RampCurve) -> Vec<(f64, f64)> {
    let between = match curve.pivot {
        Some(pivot) => vec![pivot],
        None => curve.powers(),
    };
    let mut values = vec![(0.0, curve.min)];
    values.extend(between.into_iter().map(|v| (curve.fraction(v), v)));
    values.push((1.0, curve.max));
    values
}

/// Where `value` stands along a log ramp from `min` to `max`: `0.0` at the low
/// end, `1.0` at the high end.
fn log_fraction(min: f64, max: f64, value: f64) -> f64 {
    let span = max.ln() - min.ln();
    if span > f64::EPSILON && min > 0.0 && value > 0.0 {
        ((value.ln() - min.ln()) / span).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The values under a ramp that names more than its ends: each of `values`, by
/// its place along the ramp from 0 to 1, low first, that stands clear of its neighbours ([`kept_labels`]), each centred under
/// its place on the ramp and kept inside the ramp's own extent.
fn below_values(
    painter: &egui::Painter,
    ramp: egui::Rect,
    values: &[(f64, f64)],
    at: &BelowRamp<'_>,
) {
    let (font, ink, tick) = (at.font, at.ink, at.tick);
    let galleys: Vec<_> = values
        .iter()
        .map(|(_, v)| text_ink::fit(painter, &at.words.text(*v), font.clone(), ramp.width(), ink))
        .collect();
    let last = values.len() - 1;
    let spans: Vec<(f32, f32)> = values
        .iter()
        .zip(&galleys)
        .enumerate()
        .map(|(i, ((frac, _), galley))| {
            let width = galley.size().x;
            let start = if i == 0 {
                ramp.left()
            } else if i == last {
                ramp.right() - width
            } else {
                ramp.left() + *frac as f32 * ramp.width() - width / 2.0
            };
            (start, start + width)
        })
        .collect();
    for i in kept_labels(&spans, spacing::CONTROL_GAP) {
        let line = (ramp.left() + values[i].0 as f32 * ramp.width())
            .clamp(ramp.left() + 0.5, ramp.right() - 0.5);
        below_tick(painter, line, ramp.bottom(), tick, ink);
        painter.galley(
            egui::pos2(spans[i].0, ramp.bottom() + value_gap(tick)),
            galleys[i].clone(),
            ink,
        );
    }
}

/// One legend block at `origin`: the legend's name over the block, then a
/// swatch and its label for each category of a categorical scale, or a ramp
/// running top to bottom with its values beside it for a continuous one — the
/// domain's maximum level with the ramp's top, its minimum with the ramp's
/// foot, and for a diverging scale the pivot at the middle.
///
/// The name is cut short inside [`block_width_of`] (bounded by `max_width`, the
/// band's width, on narrow plots), so a wide column name fits whole up to
/// [`MAX_BLOCK_WIDTH`] and a runaway one is cut short with an ellipsis inside
/// the ceiling
/// (`a_long_name_is_cut_short_inside_the_column_and_the_band_is_capped_at_max`).
/// `name` is [`legend_name`]'s, and `None` for a plot whose fill is neither a
/// column nor a transform's output, which draws no legend through
/// [`LegendSpec::of_plot`].
///
/// `bottom` is the foot of the room the block draws in, in the same
/// coordinates as `origin`: the band's. A number column's ramp is drawn as tall
/// as the room under the name allows, up to [`RAMP_HEIGHT`] ([`number_fit`]).
///
/// A list that writes `columns:` of two or more is laid out in that many
/// columns, filled one after the other, each label cut short inside its
/// column. Each row, ramp or step drawn is listed in `parts`.
fn draw_block(
    painter: &egui::Painter,
    origin: egui::Pos2,
    max_width: f32,
    bottom: f32,
    block: &BlockLegend<'_>,
    mode: Mode,
    parts: &mut Vec<LegendPart>,
) -> egui::Rect {
    let BlockLegend {
        legend,
        name,
        options,
        held,
    } = *block;
    let sem = semantic(mode.is_dark());
    let ink = crate::design::to_color32(sem.text.secondary);
    let font = egui::FontId::proportional(typography::UI_SIZE);
    let swatch = control::ICON_XS;
    let row = swatch + spacing::SPACE_2;
    let block_origin = origin;
    // A legend that writes a `width:` is drawn as wide as the room it was
    // given, which is that width where the band holds it.
    let block_width = if options.width.is_some() {
        max_width.max(0.0)
    } else {
        (block_width_in(legend, name, &options.words) + tick_room(legend, options))
            .min(max_width.max(0.0))
    };
    let label_room = (block_width - swatch - spacing::ICON_LABEL_GAP).max(0.0);
    let value_room = (block_width - swatch - side_gap(options.tick_size)).clamp(0.0, LABEL_COLUMN);
    let tick = options.tick_size;
    let tall = options.height.is_some();
    let mut origin = origin;
    let mut used_bottom = origin.y;
    if let Some(name) = name {
        let name_ink = crate::design::to_color32(sem.text.primary);
        let galley = text_ink::fit(painter, name, font.clone(), block_width, name_ink);
        let height = galley.size().y;
        painter.galley(origin, galley, name_ink);
        used_bottom = origin.y + height;
        origin.y += height + spacing::SPACE_2;
    }
    match legend {
        LegendSpec::Categorical { .. } | LegendSpec::Symbols { .. } => {
            let rows = list_rows(legend, ink, held);
            let columns = options.columns.filter(|columns| *columns > 1);
            if let Some(columns) = columns {
                let per_column = rows.len().div_ceil(columns).max(1);
                let cell = block_width / columns as f32;
                let label_room = cell - swatch - spacing::ICON_LABEL_GAP - spacing::SPACE_2;
                for (i, entry) in rows.iter().enumerate() {
                    // A column too narrow for a swatch and a letter draws no
                    // row, so none is drawn over the next column.
                    if label_room <= 0.0 {
                        break;
                    }
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(
                            origin.x + (i / per_column) as f32 * cell,
                            origin.y + (i % per_column) as f32 * row,
                        ),
                        egui::vec2(swatch, swatch),
                    );
                    entry.paint(painter, rect);
                    let ink = entry.faded(ink);
                    let galley = text_ink::fit(painter, entry.label, font.clone(), label_room, ink);
                    let label = egui::pos2(
                        rect.right() + spacing::ICON_LABEL_GAP,
                        rect.center().y - galley.size().y / 2.0,
                    );
                    let entry_bottom = rect.bottom().max(label.y + galley.size().y);
                    used_bottom = used_bottom.max(entry_bottom);
                    parts.push(LegendPart::Entry {
                        index: i,
                        rect: egui::Rect::from_min_max(
                            rect.min,
                            egui::pos2(label.x + galley.size().x, entry_bottom),
                        ),
                    });
                    painter.galley(label, galley, ink);
                }
            } else {
                let mut top = origin.y;
                for (i, entry) in rows.iter().enumerate() {
                    let ink = entry.faded(ink);
                    let galley =
                        painter.layout(entry.label.to_owned(), font.clone(), ink, label_room);
                    let label_height = galley.size().y;
                    let label_width = galley.size().x;
                    let wrapped = galley.rows.len() > 1;
                    let (swatch_top, label_top) = if wrapped {
                        let first_line = galley.rows.first().map_or(label_height, |r| r.height());
                        (top + ((first_line - swatch) / 2.0).max(0.0), top)
                    } else {
                        (top, top + swatch / 2.0 - label_height / 2.0)
                    };
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(origin.x, swatch_top),
                        egui::vec2(swatch, swatch),
                    );
                    entry.paint(painter, rect);
                    let entry_bottom = rect.bottom().max(label_top + label_height);
                    used_bottom = used_bottom.max(entry_bottom);
                    let label_left = rect.right() + spacing::ICON_LABEL_GAP;
                    painter.galley(egui::pos2(label_left, label_top), galley, ink);
                    parts.push(LegendPart::Entry {
                        index: i,
                        rect: egui::Rect::from_min_max(
                            egui::pos2(rect.left(), rect.top().min(label_top)),
                            egui::pos2(label_left + label_width, entry_bottom),
                        ),
                    });
                    top = if wrapped {
                        entry_bottom + spacing::SPACE_2
                    } else {
                        top + row
                    };
                }
            }
        }
        LegendSpec::Sequential { min, max, stops } => {
            let values = RampValues {
                stops,
                max: *max,
                pivot: None,
                min: *min,
                ticks: &[],
            };
            let style = ValueStyle {
                font: &font,
                ink,
                label_room: value_room,
                tick,
                words: &options.words,
                tall,
            };
            used_bottom = used_bottom.max(number_legend(
                painter, origin, bottom, &values, &style, parts,
            ));
        }
        LegendSpec::Log {
            min,
            max,
            stops,
            ticks,
        } => {
            let at: Vec<(f64, f64)> = ticks
                .iter()
                .map(|v| (log_fraction(*min, *max, *v), *v))
                .collect();
            let values = RampValues {
                stops,
                max: *max,
                pivot: None,
                min: *min,
                ticks: &at,
            };
            let style = ValueStyle {
                font: &font,
                ink,
                label_room: value_room,
                tick,
                words: &options.words,
                tall,
            };
            used_bottom = used_bottom.max(number_legend(
                painter, origin, bottom, &values, &style, parts,
            ));
        }
        LegendSpec::Diverging {
            min,
            max,
            pivot,
            stops,
        } => {
            let values = RampValues {
                stops,
                max: *max,
                pivot: Some(*pivot),
                min: *min,
                ticks: &[],
            };
            let style = ValueStyle {
                font: &font,
                ink,
                label_room: value_room,
                tick,
                words: &options.words,
                tall,
            };
            used_bottom = used_bottom.max(number_legend(
                painter, origin, bottom, &values, &style, parts,
            ));
        }
        LegendSpec::Curved { curve, stops } => {
            let inner: Vec<(f64, f64)> = curve
                .powers()
                .into_iter()
                .filter(|_| curve.pivot.is_none())
                .map(|v| (curve.fraction(v), v))
                .collect();
            let values = RampValues {
                stops,
                max: curve.max,
                pivot: curve.pivot,
                min: curve.min,
                ticks: &inner,
            };
            let style = ValueStyle {
                font: &font,
                ink,
                label_room: value_room,
                tick,
                words: &options.words,
                tall,
            };
            used_bottom = used_bottom.max(number_legend(
                painter, origin, bottom, &values, &style, parts,
            ));
        }
        LegendSpec::Steps { colours, edges } => {
            let style = ValueStyle {
                font: &font,
                ink,
                label_room: value_room,
                tick,
                words: &options.words,
                tall,
            };
            used_bottom = used_bottom.max(steps_legend(
                painter, origin, bottom, colours, edges, &style, parts,
            ));
        }
    }
    paint_held_span(painter, parts, legend, held, mode);
    // Categories past the room's foot are clipped, so the rect stops there,
    // and never above the block's own top.
    egui::Rect::from_min_max(
        block_origin,
        egui::pos2(
            block_origin.x + block_width,
            used_bottom.min(bottom).max(block_origin.y),
        ),
    )
}

/// What a number column's legend says beside its ramp: the ramp's stops and the
/// domain's ends, with the pivot of a diverging scale.
struct RampValues<'a> {
    stops: &'a [[f32; 4]],
    max: f64,
    pivot: Option<f64>,
    min: f64,
    /// Interior labels of a log ramp: `(fraction along the ramp from its low end,
    /// value)`, low first. Empty for the other ramps.
    ticks: &'a [(f64, f64)],
}

/// Typography and width budget for numeric labels beside a ramp or step stack.
struct ValueStyle<'a> {
    font: &'a egui::FontId,
    ink: egui::Color32,
    label_room: f32,
    /// The legend's `tickSize:`: the length of the tick drawn from the ramp
    /// or steps to each value, which stands that much further off.
    tick: Option<f32>,
    /// How its values are written.
    words: &'a LegendWords,
    /// Whether the legend writes a `height:`, so its ramp or steps run the
    /// room's height and do not stop at [`RAMP_HEIGHT`].
    tall: bool,
}

impl ValueStyle<'_> {
    fn fit(&self, painter: &egui::Painter, value: f64) -> std::sync::Arc<egui::Galley> {
        text_ink::fit(
            painter,
            &self.words.text(value),
            self.font.clone(),
            self.label_room,
            self.ink,
        )
    }

    /// Where a value's label starts, beside a ramp or steps whose right edge
    /// is at `edge`.
    fn column(&self, edge: f32) -> f32 {
        edge + side_gap(self.tick)
    }

    /// The tick from `edge`, the right edge of a ramp or steps, towards the
    /// value level with `y`. A legend that writes no `tickSize:` draws none.
    fn tick_at(&self, painter: &egui::Painter, edge: f32, y: f32) {
        if let Some(tick) = self.tick.filter(|tick| *tick > 0.0) {
            painter.hline(edge..=edge + tick, y, egui::Stroke::new(1.0, self.ink));
        }
    }

    /// The most strips a ramp is drawn in: [`RAMP_STRIPS`], and as many as
    /// the room holds for a legend that writes its own `height:`.
    fn strip_cap(&self) -> usize {
        if self.tall {
            usize::MAX
        } else {
            RAMP_STRIPS
        }
    }
}

/// A number column's legend under its name, at `origin`, in the room down to
/// `bottom`: the ramp with its values beside it, or as much of that as the room
/// holds ([`number_fit`]). Returns the lowest y it painted at.
///
/// The labels keep the font's size whatever the room; it is the ramp that
/// gives way, down to the height that stands the two end labels one over the
/// other, and then it is not drawn. Below that the labels stand in the label
/// column on their own, the maximum over the minimum from `origin` down, and a
/// label the room cannot hold whole is not drawn (a band no taller than the
/// name and one label's row draws the name alone).
fn number_legend(
    painter: &egui::Painter,
    origin: egui::Pos2,
    bottom: f32,
    values: &RampValues,
    style: &ValueStyle<'_>,
    parts: &mut Vec<LegendPart>,
) -> f32 {
    let (high, low) = (
        style.fit(painter, values.max),
        style.fit(painter, values.min),
    );
    let label_height = high.size().y;
    match number_fit(
        bottom - origin.y,
        label_height,
        values.pivot.is_some(),
        style.strip_cap(),
    ) {
        NumberFit::Ramp { strips, pivot } => {
            let ramp = draw_ramp(painter, origin, values.stops, strips);
            parts.push(LegendPart::Ramp {
                rect: ramp,
                whole: ramp,
                horizontal: false,
            });
            ramp_value(painter, ramp, egui::Align::Min, high.clone(), style);
            if let Some(pivot) = values.pivot.filter(|_| pivot) {
                ramp_value(
                    painter,
                    ramp,
                    egui::Align::Center,
                    style.fit(painter, pivot),
                    style,
                );
            }
            ramp_value(painter, ramp, egui::Align::Max, low.clone(), style);
            // A power of ten is drawn when it stands clear of the ends and of
            // the other powers drawn, top to bottom.
            let mut spans = vec![(ramp.top(), ramp.top() + label_height)];
            let mut galleys = vec![high];
            for (frac, value) in values.ticks.iter().rev() {
                let centre = ramp.bottom() - *frac as f32 * ramp.height();
                let top = centre - label_height / 2.0;
                spans.push((top, top + label_height));
                galleys.push(style.fit(painter, *value));
            }
            spans.push((ramp.bottom() - label_height, ramp.bottom()));
            galleys.push(low);
            for i in kept_labels(&spans, LABEL_GAP) {
                if i != 0 && i != spans.len() - 1 {
                    style.tick_at(painter, ramp.right(), spans[i].0 + label_height / 2.0);
                    painter.galley(
                        egui::pos2(style.column(ramp.right()), spans[i].0),
                        galleys[i].clone(),
                        style.ink,
                    );
                }
            }
            ramp.bottom()
        }
        NumberFit::Labels => end_labels(painter, origin, bottom, [high, low], style.ink),
    }
}

/// The two end labels alone, the maximum over the minimum from `origin` down, in
/// the label column; a label the room down to `bottom` cannot hold whole is not
/// drawn. Returns the lowest y painted at, or `origin.y` when none is.
fn end_labels(
    painter: &egui::Painter,
    origin: egui::Pos2,
    bottom: f32,
    labels: [std::sync::Arc<egui::Galley>; 2],
    ink: egui::Color32,
) -> f32 {
    let column = origin.x + control::ICON_XS + spacing::ICON_LABEL_GAP;
    let label_height = labels[0].size().y;
    let mut lowest = origin.y;
    for (i, galley) in labels.into_iter().enumerate() {
        let top = origin.y + i as f32 * (label_height + LABEL_GAP);
        if top + label_height <= bottom {
            painter.galley(egui::pos2(column, top), galley, ink);
            lowest = lowest.max(top + label_height);
        }
    }
    lowest
}

/// A stepped scale's legend under its name, at `origin`, in the room down to
/// `bottom`: a stack of flat blocks, one for each step, the highest at the top,
/// with the value at each boundary beside the stack.
///
/// The stack is as tall as the ramp a number column would draw in the same room
/// ([`number_fit`]), to within the rounding: the blocks are the same whole number
/// of points ([`step_block_size`]), so a block does not share a fractional edge
/// with the next. A boundary's label is level with the line between its two blocks, the
/// highest level with the stack's top and the lowest with its foot, and one that
/// would stand within [`LABEL_GAP`] of the one above it is not drawn
/// ([`kept_labels`]); the two at the ends always are. In a room that holds no
/// stack, or one a point high for each step cannot fill, the end labels stand
/// alone, as a ramp's do. Returns the lowest y painted at.
fn steps_legend(
    painter: &egui::Painter,
    origin: egui::Pos2,
    bottom: f32,
    colours: &[[f32; 4]],
    edges: &[f64],
    style: &ValueStyle<'_>,
    parts: &mut Vec<LegendPart>,
) -> f32 {
    let steps = colours.len();
    let (Some(&high), Some(&low)) = (edges.last(), edges.first()) else {
        return origin.y;
    };
    let label_height = style.fit(painter, high).size().y;
    let block = match number_fit(bottom - origin.y, label_height, false, style.strip_cap()) {
        NumberFit::Ramp { strips, .. } => step_block_size(strips as f32 * STRIP_HEIGHT, steps),
        NumberFit::Labels => None,
    };
    let Some(block) = block else {
        return end_labels(
            painter,
            origin,
            bottom,
            [style.fit(painter, high), style.fit(painter, low)],
            style.ink,
        );
    };
    for (i, colour) in colours.iter().rev().enumerate() {
        let rect = egui::Rect::from_min_size(
            egui::pos2(origin.x, origin.y + i as f32 * block),
            egui::vec2(control::ICON_XS, block),
        );
        painter.rect_filled(rect, 0.0, chart_ink(*colour));
        parts.push(LegendPart::Step {
            index: steps - 1 - i,
            rect,
        });
    }
    // The boundaries from the top: boundary `i` is `i` blocks down the stack.
    let galleys: Vec<_> = edges
        .iter()
        .rev()
        .map(|value| style.fit(painter, *value))
        .collect();
    let spans: Vec<(f32, f32)> = (0..=steps)
        .map(|i| {
            let line = origin.y + i as f32 * block;
            let start = if i == 0 {
                line
            } else if i == steps {
                line - label_height
            } else {
                line - label_height / 2.0
            };
            (start, start + label_height)
        })
        .collect();
    let edge = origin.x + control::ICON_XS;
    let column = style.column(edge);
    for i in kept_labels(&spans, LABEL_GAP) {
        // The tick is level with the line between two blocks, and a point
        // inside the stack at its two ends.
        let line = (origin.y + i as f32 * block)
            .clamp(origin.y + 0.5, origin.y + steps as f32 * block - 0.5);
        style.tick_at(painter, edge, line);
        painter.galley(
            egui::pos2(column, spans[i].0),
            galleys[i].clone(),
            style.ink,
        );
    }
    origin.y + steps as f32 * block
}

/// How many whole points each of `steps` blocks is across `extent` points, or
/// `None` when a block would be under a point: the stack gives way to the end
/// labels rather than draw blocks that share a fractional edge.
///
/// Every block is the same, so the stack is `steps` times this: as long as
/// `extent` to within `steps - 1` points.
#[must_use]
pub fn step_block_size(extent: f32, steps: usize) -> Option<f32> {
    if steps == 0 {
        return None;
    }
    let block = (extent / steps as f32).floor();
    (block >= 1.0).then_some(block)
}

/// Which of a legend's value labels are drawn, as indices into `spans`: each
/// label's extent along the legend, `(start, end)`, in reading order.
///
/// The first and the last are always drawn, since they name the ends the legend
/// runs between. One between them is drawn when it stands `gap` clear of the one
/// drawn before it and of the last, so a legend with many steps and little room
/// draws the labels that fit and none that overlap.
#[must_use]
pub fn kept_labels(spans: &[(f32, f32)], gap: f32) -> Vec<usize> {
    let Some(last) = spans.len().checked_sub(1) else {
        return Vec::new();
    };
    if last == 0 {
        return vec![0];
    }
    let mut kept = vec![0];
    let mut edge = spans[0].1;
    for (i, &(start, end)) in spans.iter().enumerate().take(last).skip(1) {
        if start >= edge + gap && end + gap <= spans[last].0 {
            kept.push(i);
            edge = end;
        }
    }
    kept.push(last);
    kept
}

/// The ramp as `strips` adjacent solid strips, the ramp's high end at the top
/// and its low end at the foot, and the rect it fills.
///
/// Each strip is [`STRIP_HEIGHT`] tall, whole points, so no two strips share a
/// fractional edge for the rasteriser to blend into a seam.
fn draw_ramp(
    painter: &egui::Painter,
    origin: egui::Pos2,
    stops: &[[f32; 4]],
    strips: usize,
) -> egui::Rect {
    let ramp = egui::Rect::from_min_size(
        origin,
        egui::vec2(control::ICON_XS, strips as f32 * STRIP_HEIGHT),
    );
    for (j, colour) in strip_colours(stops, strips).iter().rev().enumerate() {
        let top = ramp.top() + j as f32 * STRIP_HEIGHT;
        let rect = egui::Rect::from_min_size(
            egui::pos2(ramp.left(), top),
            egui::vec2(ramp.width(), STRIP_HEIGHT),
        );
        painter.rect_filled(rect, 0.0, chart_ink(*colour));
    }
    ramp
}

/// A domain value beside `ramp`, in the label column: level with the ramp's top
/// for [`egui::Align::Min`], its middle for [`egui::Align::Center`], its foot
/// for [`egui::Align::Max`]. `galley` is the value laid out and cut short inside
/// [`LABEL_COLUMN`]. A legend that writes a `tickSize:` has a tick drawn from
/// the ramp to the value: at the ramp's middle for the middle one, and a point
/// inside the ramp's top or foot for the ends.
fn ramp_value(
    painter: &egui::Painter,
    ramp: egui::Rect,
    at: egui::Align,
    galley: std::sync::Arc<egui::Galley>,
    style: &ValueStyle<'_>,
) {
    let (top, tick) = match at {
        egui::Align::Min => (ramp.top(), ramp.top() + 0.5),
        egui::Align::Center => (ramp.center().y - galley.size().y / 2.0, ramp.center().y),
        egui::Align::Max => (ramp.bottom() - galley.size().y, ramp.bottom() - 0.5),
    };
    style.tick_at(painter, ramp.right(), tick);
    painter.galley(
        egui::pos2(style.column(ramp.right()), top),
        galley,
        style.ink,
    );
}

/// How many strips a ramp is drawn in. Odd, so the middle strip is the ramp's
/// midpoint colour and stands at the ramp's centre, where a diverging ramp's
/// pivot is labelled.
const RAMP_STRIPS: usize = 71;

/// The height of one strip of a ramp, in logical points. Whole, so strips meet
/// on pixel edges at a scale of one.
const STRIP_HEIGHT: f32 = 2.0;

/// The height of a number column's ramp, in logical points, when the room under
/// its name holds it: `RAMP_STRIPS` strips of `STRIP_HEIGHT` each. The design
/// gives the legend column a vertical ramp and no figure for its height; this is
/// read off the accepted frame of the legend at the plot's right, where the ramp
/// runs about this far. A chart shorter than the name's row, a gap and this
/// draws a shorter ramp, down to [`ramp_floor`].
pub const RAMP_HEIGHT: f32 = RAMP_STRIPS as f32 * STRIP_HEIGHT;

/// The least space between two value labels beside a ramp, in logical points.
const LABEL_GAP: f32 = spacing::SPACE_1;

/// What a number legend draws in the room under its name.
#[derive(Debug, Clone, Copy, PartialEq)]
enum NumberFit {
    /// The ramp in `strips` strips, with the pivot's label at its middle when
    /// `pivot`: a diverging legend's, kept while it stands clear of both ends.
    Ramp { strips: usize, pivot: bool },
    /// No ramp; the two end labels alone.
    Labels,
}

/// The fewest strips a ramp is drawn in for value labels `label` points tall:
/// odd, so the middle strip is still the midpoint colour, and tall enough that
/// the maximum's label and the minimum's stand one over the other with
/// [`LABEL_GAP`] between them.
fn floor_strips(label: f32) -> usize {
    (((2.0 * label + LABEL_GAP) / STRIP_HEIGHT).ceil() as usize) | 1
}

/// The shortest a number legend's ramp is drawn, in logical points, for value
/// labels `label` points tall; a legend with less room than this draws the
/// labels alone. A ramp is drawn in whole strips, so this is a little over the
/// two labels' height and the gap between them.
#[must_use]
pub fn ramp_floor(label: f32) -> f32 {
    floor_strips(label) as f32 * STRIP_HEIGHT
}

/// What a number legend draws in `room` points under its name, for value labels
/// `label` points tall, with a pivot's label to place when `has_pivot`.
///
/// The ramp is as tall as the room allows up to `cap` strips ([`RAMP_STRIPS`],
/// which is [`RAMP_HEIGHT`], for a legend that writes no height), in whole odd
/// strips; under [`ramp_floor`] it is not drawn. The pivot's label stays while
/// the three labels stand [`LABEL_GAP`] apart along the ramp and is the first to
/// go when they cannot; the labels at its ends stay at the font's size.
fn number_fit(room: f32, label: f32, has_pivot: bool, cap: usize) -> NumberFit {
    let whole = ((room / STRIP_HEIGHT).floor() as usize).min(cap);
    let strips = if whole.is_multiple_of(2) {
        whole.saturating_sub(1)
    } else {
        whole
    };
    if strips < floor_strips(label) {
        return NumberFit::Labels;
    }
    let pivot = has_pivot && strips as f32 * STRIP_HEIGHT >= 3.0 * label + 2.0 * LABEL_GAP;
    NumberFit::Ramp { strips, pivot }
}

/// The colour of each strip of a ramp, **low end first**: strip `i` samples the
/// ramp at `i / (n - 1)`, so the first strip is the low end's colour, the last
/// is the high end's, and for an odd count the middle one is the midpoint. The
/// drawing runs them from the foot of the ramp to its top.
///
/// Sampling the ramp rather than painting one strip per stop is what puts both
/// ends on a ramp that has to show both: a strip per stop leaves the last
/// stop's without a height.
#[must_use]
pub fn ramp_strip_colours(stops: &[[f32; 4]]) -> Vec<[f32; 4]> {
    strip_colours(stops, RAMP_STRIPS)
}

/// [`ramp_strip_colours`] for a ramp drawn in `strips` strips, `strips` at
/// least two.
fn strip_colours(stops: &[[f32; 4]], strips: usize) -> Vec<[f32; 4]> {
    (0..strips)
        .map(|i| ramp_at(stops, i as f64 / (strips - 1) as f64))
        .collect()
}

/// The colour of each strip of a diverging legend's ramp, low pole first —
/// [`ramp_strip_colours`], under the name the diverging legend's tests read it
/// by. The middle strip is the midpoint colour, level with the pivot's label.
#[must_use]
pub fn diverging_strip_colours(stops: &[[f32; 4]]) -> Vec<[f32; 4]> {
    ramp_strip_colours(stops)
}

/// A domain end, spelled the short way: integers bare, fractions to two
/// places.
fn format_domain(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.2}")
    }
}

/// A palette colour to egui ink — straight alpha, same quantisation as the
/// chrome's one colour boundary. The value is the **chart's** ink, used raw:
/// remapping it through a semantic token would let the swatch and the raster
/// disagree.
pub(crate) fn chart_ink(c: [f32; 4]) -> egui::Color32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(q(c[0]), q(c[1]), q(c[2]), q(c[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One block at a plot's right for a legend that writes no option of its
    /// own, as a file with a bare `legend:` draws it.
    fn draw_plain(
        painter: &egui::Painter,
        origin: egui::Pos2,
        max_width: f32,
        bottom: f32,
        legend: &LegendSpec,
        name: Option<&str>,
        mode: Mode,
    ) -> egui::Rect {
        draw_block(
            painter,
            origin,
            max_width,
            bottom,
            &BlockLegend {
                legend,
                name,
                options: &LegendOptions::default(),
                held: None,
            },
            mode,
            &mut Vec::new(),
        )
    }

    /// A plot whose y scale spans `-120..120` planar units over 240 points,
    /// north up, as an aspect fit widens a map's domain in a box taller than
    /// the map.
    fn widened_y() -> Scale {
        Scale::Linear {
            domain_min: -120.0,
            domain_max: 120.0,
            range_start: 240.0,
            range_end: 0.0,
            tuning: Default::default(),
        }
    }

    /// **A map's top is where its northern edge lands through the fitted y
    /// scale**: the plate carrée's 60°N, in a domain widened to 120° each way
    /// over 240 points, lands 60 points below the box's top.
    #[test]
    fn a_maps_top_is_its_northern_edge_through_the_y_scale() {
        use brightfield_render::mark::{GeoExtent, Projection};
        let mut scales = ScaleSet::new();
        scales.insert(Channel::Y, widened_y());
        scales.set_projection(
            Projection::Equirectangular,
            Some(GeoExtent::new(-30.0, 30.0, -60.0, 60.0)),
        );
        let top = map_top(&scales).expect("a projected plot has a top");
        assert!((top - 60.0).abs() < 1e-9, "the map's top is at {top}");
    }

    /// A plot with no projection has no map to align a legend with, and its
    /// band keeps its place.
    #[test]
    fn an_unprojected_plot_has_no_map_top() {
        let mut scales = ScaleSet::new();
        scales.insert(Channel::Y, widened_y());
        assert_eq!(map_top(&scales), None);
    }

    /// A line plot of more categories than the palette has colours: its legend
    /// names the first seven and folds the rest into one "Other", each row in
    /// the colour the plot's own scale gives its marks.
    #[test]
    fn a_legend_folds_the_categories_past_the_seventh_into_other() {
        let dir = tempfile::tempdir().expect("a temp directory");
        let mut csv = String::from("k,x,y\n");
        let names: Vec<String> = (0..9).map(|i| format!("c{i}")).collect();
        for name in &names {
            for x in 0..2 {
                csv.push_str(&format!("{name},{x},{x}\n"));
            }
        }
        std::fs::write(dir.path().join("t.csv"), csv).expect("the data writes");
        let spec =
            "data:\n  t: { file: t.csv }\nplot:\n  - mark: lineY\n    data: { from: t }\n    \
                    x: x\n    y: y\n    stroke: k\n  - legend: color\n";
        let composed =
            crate::pipeline::compose_spec_str(spec, Some(dir.path())).expect("the plot composes");
        let plot = &composed.plots[0];
        let scale = plot.scales.get(Channel::Stroke).expect("a stroke scale");
        let Some(LegendSpec::Categorical { entries }) = LegendSpec::of_plot(plot) else {
            panic!("no categorical legend");
        };
        assert_eq!(entries.len(), 8, "{:?}", LegendSpec::of_plot(plot));
        let (other, named) = entries.split_last().expect("rows");
        assert_eq!(other.label, brightfield_render::scale::OTHER_CATEGORY);
        for entry in named {
            assert_eq!(
                Some(entry.colour),
                scale.map_colour(&entry.label),
                "{}",
                entry.label
            );
        }
        let Scale::Colour { categories, .. } = scale else {
            panic!("not a colour scale");
        };
        for folded in &categories[7..] {
            assert_eq!(scale.map_colour(folded), Some(other.colour), "{folded}");
        }
        let mut labels: Vec<&str> = named.iter().map(|e| e.label.as_str()).collect();
        labels.extend(categories[7..].iter().map(String::as_str));
        labels.sort_unstable();
        assert_eq!(labels, names.iter().map(String::as_str).collect::<Vec<_>>());
    }

    fn colour_scale() -> ScaleSet {
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Colour {
                categories: vec!["A".into(), "B".into(), "C".into()],
                palette: vec![
                    [0.1, 0.2, 0.3, 1.0],
                    [0.4, 0.5, 0.6, 1.0],
                    [0.7, 0.8, 0.9, 1.0],
                ],
            },
        );
        scales
    }

    /// Accuracy is structural: the legend is the scale's own categories in the
    /// scale's own order, wearing the scale's own palette — not a re-inference
    /// that could drift from what the marks were painted with.
    #[test]
    fn a_categorical_legend_is_the_scale_verbatim() {
        let legend = LegendSpec::from_scales(&colour_scale()).expect("a fill scale has a legend");
        assert_eq!(legend.labels(), vec!["A", "B", "C"]);
        let LegendSpec::Categorical { entries } = legend else {
            panic!("a colour scale derives a categorical legend");
        };
        assert_eq!(entries[1].colour, [0.4, 0.5, 0.6, 1.0]);
    }

    /// No fill scale, no legend — and therefore no band: a legendless
    /// dashboard gives up no width at all.
    #[test]
    fn no_fill_scale_means_no_legend_and_no_band() {
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::X,
            Scale::Linear {
                domain_min: 0.0,
                domain_max: 1.0,
                range_start: 0.0,
                range_end: 100.0,
                tuning: Default::default(),
            },
        );
        assert_eq!(LegendSpec::from_scales(&scales), None);
        assert!(blocks(&Composed::empty()).is_empty());
    }

    /// A sequential scale derives a ramp legend with its domain ends.
    #[test]
    fn a_sequential_scale_derives_a_ramp_legend() {
        let mut scales = ScaleSet::new();
        scales.insert(
            Channel::Fill,
            Scale::Sequential {
                domain_min: 2.0,
                domain_max: 9.0,
                stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
            },
        );
        let legend = LegendSpec::from_scales(&scales).expect("a ramp has a legend");
        assert_eq!(
            legend,
            LegendSpec::Sequential {
                min: 2.0,
                max: 9.0,
                stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
            }
        );
        assert!(legend.labels().is_empty(), "a ramp has ends, not entries");
    }
    /// **A categorical swatch is drawn square** — the corner is the token's
    /// zero and not a literal of the call site's.
    #[test]
    fn a_categorical_swatch_is_drawn_without_a_corner() {
        let spec = LegendSpec::from_scales(&colour_scale()).expect("a colour scale has a legend");
        let LegendSpec::Categorical { entries } = &spec else {
            panic!("a categorical scale drew {spec:?}");
        };
        let inks: Vec<egui::Color32> = entries.iter().map(|e| chart_ink(e.colour)).collect();
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 200.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(raw, |ui| {
            let painter = ui.painter().clone();
            draw_plain(
                &painter,
                egui::pos2(10.0, 10.0),
                MAX_BLOCK_WIDTH,
                200.0,
                &spec,
                None,
                Mode::Light,
            );
        });
        let mut swatches = Vec::new();
        for clipped in &out.shapes {
            if let egui::Shape::Rect(r) = &clipped.shape {
                if inks.contains(&r.fill) {
                    swatches.push(r.clone());
                }
            }
        }
        assert_eq!(
            swatches.len(),
            inks.len(),
            "one swatch per entry: {swatches:?}"
        );
        for swatch in &swatches {
            assert_eq!(
                swatch.corner_radius,
                egui::CornerRadius::ZERO,
                "the swatch at {:?} carries a corner",
                swatch.rect
            );
        }
    }

    /// A label height near the font's: the fit is a function of it, and the
    /// rooms below sweep it at half a point.
    const LABEL: f32 = 15.0;

    fn rooms() -> impl Iterator<Item = f32> {
        (0..=320).map(|i| i as f32 * 0.5)
    }

    /// **A room that holds the ramp draws it whole**, the pivot's label with it
    /// when there is one, so a chart taller than the block draws as it did.
    #[test]
    fn a_room_that_holds_the_ramp_draws_it_whole() {
        for room in [RAMP_HEIGHT, RAMP_HEIGHT + 0.5, 400.0] {
            assert_eq!(
                number_fit(room, LABEL, false, RAMP_STRIPS),
                NumberFit::Ramp {
                    strips: RAMP_STRIPS,
                    pivot: false
                },
                "a sequential legend in {room}"
            );
            assert_eq!(
                number_fit(room, LABEL, true, RAMP_STRIPS),
                NumberFit::Ramp {
                    strips: RAMP_STRIPS,
                    pivot: true
                },
                "a diverging legend in {room}"
            );
        }
    }

    /// **The ramp is never taller than its room, is always odd, and stands the
    /// labels apart.** A ramp of an odd count keeps its middle strip the
    /// midpoint; one no taller than its room is inside the band; and the two end
    /// labels, and the pivot's when it stays, do not meet.
    #[test]
    fn a_ramp_in_a_short_room_fits_it_and_clears_its_labels() {
        for room in rooms() {
            for has_pivot in [false, true] {
                let NumberFit::Ramp { strips, pivot } =
                    number_fit(room, LABEL, has_pivot, RAMP_STRIPS)
                else {
                    continue;
                };
                let height = strips as f32 * STRIP_HEIGHT;
                assert_eq!(strips % 2, 1, "{strips} strips in {room} is not odd");
                assert!(height <= room, "a ramp {height} tall in a room of {room}");
                assert!(
                    height >= 2.0 * LABEL + LABEL_GAP,
                    "the end labels meet on a ramp {height} tall"
                );
                assert!(
                    !pivot || height >= 3.0 * LABEL + 2.0 * LABEL_GAP,
                    "the pivot's label meets an end's on a ramp {height} tall"
                );
                assert!(has_pivot || !pivot, "a pivot's label for a sequential ramp");
            }
        }
    }

    /// **The pivot's label is the first to go, and the ramp the second.** Taking
    /// the room down from the block's height, the pivot leaves while the ramp is
    /// still drawn, and the ramp leaves at [`ramp_floor`] and not before; a room
    /// that has lost the ramp has not kept the pivot.
    #[test]
    fn the_pivot_goes_first_and_the_ramp_goes_at_its_floor() {
        let floor = ramp_floor(LABEL);
        let mut pivot_gone_at = None;
        for room in rooms().collect::<Vec<_>>().into_iter().rev() {
            match number_fit(room, LABEL, true, RAMP_STRIPS) {
                NumberFit::Ramp { pivot: true, .. } => {
                    assert!(pivot_gone_at.is_none(), "the pivot is back at {room}");
                }
                NumberFit::Ramp { pivot: false, .. } => {
                    pivot_gone_at.get_or_insert(room);
                    assert!(room >= floor, "a ramp in {room}, under its floor {floor}");
                }
                NumberFit::Labels => {
                    assert!(
                        pivot_gone_at.is_some(),
                        "the ramp went at {room} with the pivot still on it"
                    );
                    assert!(room < floor, "labels alone in {room}, the floor is {floor}");
                }
            }
        }
        let gone = pivot_gone_at.expect("a room too short for the pivot, with a ramp");
        assert!(
            gone > floor,
            "the pivot went at {gone}, with the ramp at {floor}"
        );
        assert_eq!(
            number_fit(floor, LABEL, false, RAMP_STRIPS),
            NumberFit::Ramp {
                strips: floor_strips(LABEL),
                pivot: false
            },
            "the floor itself draws the ramp"
        );
        assert_eq!(
            number_fit(floor - 0.5, LABEL, false, RAMP_STRIPS),
            NumberFit::Labels,
            "under the floor draws the labels alone"
        );
    }

    /// A plot gives up the gap and the block at its right, and the band ends
    /// where the plot's box did.
    #[test]
    fn a_plot_gives_up_the_band_at_its_right_out_of_its_own_box() {
        let boxed = Rect::new(10.0, 20.0, 600.0, 300.0);
        let (plot, band) = carve_right(boxed, right_band_width());
        let taken = f64::from(right_band_width());
        assert_eq!((plot.x, plot.y, plot.height), (10.0, 20.0, 300.0));
        assert_eq!(plot.width, 600.0 - taken);
        assert_eq!(
            band.x,
            plot.x + plot.width + f64::from(spacing::CONTROL_GAP)
        );
        assert_eq!(band.width, f64::from(block_width()));
        assert_eq!((band.y, band.height), (20.0, 300.0));
        assert_eq!(band.x + band.width, boxed.x + boxed.width);
    }

    /// In a box too narrow for the band beside a plot, the band takes half the
    /// box and the plot the other half, and neither leaves the box.
    #[test]
    fn a_box_narrower_than_twice_the_band_is_shared_in_half() {
        let narrow = f64::from(right_band_width());
        for width in [narrow * 1.5, narrow, 40.0, 4.0] {
            let boxed = Rect::new(10.0, 0.0, width, 100.0);
            let (plot, band) = carve_right(boxed, right_band_width());
            assert_eq!(plot.width, width / 2.0, "{width}: the plot");
            assert!(
                band.x >= plot.x + plot.width,
                "{width}: the band overlaps the plot"
            );
            assert!(
                (band.x + band.width - (boxed.x + boxed.width)).abs() < 1e-9,
                "{width}: the band ends at {} in a box ending at {}",
                band.x + band.width,
                boxed.x + boxed.width
            );
            assert!(band.width >= 0.0, "{width}: a band of negative width");
        }
    }

    /// The ring is the block grown by 4 on every side, and cut back on a side
    /// where that would reach into the plot's data area.
    #[test]
    fn the_ring_stays_outside_the_data_area() {
        let data = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let right = egui::Rect::from_min_max(egui::pos2(102.0, 0.0), egui::pos2(200.0, 60.0));
        let ring = ring_rect(right, data);
        assert!(ring.left() >= data.right());
        assert_eq!((ring.right(), ring.bottom()), (204.0, 64.0));

        let below = egui::Rect::from_min_max(egui::pos2(0.0, 101.0), egui::pos2(100.0, 145.0));
        let ring = ring_rect(below, data);
        assert!(ring.top() >= data.bottom());
        assert_eq!(ring.left(), -4.0);
    }

    /// A block that touches the data area's right or bottom edge is cut back to
    /// that edge and no further on the side it touches.
    #[test]
    fn a_block_touching_the_data_area_is_ringed_from_its_edge() {
        let data = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let right = egui::Rect::from_min_max(egui::pos2(100.0, 10.0), egui::pos2(200.0, 60.0));
        let ring = ring_rect(right, data);
        assert_eq!(ring.left(), 100.0);
        assert_eq!(
            (ring.top(), ring.right(), ring.bottom()),
            (6.0, 204.0, 64.0)
        );

        let below = egui::Rect::from_min_max(egui::pos2(10.0, 100.0), egui::pos2(90.0, 140.0));
        let ring = ring_rect(below, data);
        assert_eq!(ring.top(), 100.0);
        assert_eq!(
            (ring.left(), ring.right(), ring.bottom()),
            (6.0, 94.0, 144.0)
        );
    }

    /// A block that overlaps the data area is not a legend beside or under it,
    /// and the ring is the plain grown block: it is cut on no side.
    #[test]
    fn a_block_overlapping_the_data_area_is_not_cut() {
        let data = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let block = egui::Rect::from_min_max(egui::pos2(90.0, 90.0), egui::pos2(150.0, 130.0));
        assert_eq!(ring_rect(block, data), block.expand(RING_GAP));
    }

    /// A number legend's block is as wide as its ramp, its values and its name,
    /// rounded up, and narrower than a list's; every value and the name egui
    /// draws stays inside it, so nothing the narrower band holds is cut.
    #[test]
    fn a_number_legends_block_holds_its_values_and_is_narrower_than_a_lists() {
        let ramp = |min: f64, max: f64| LegendSpec::Sequential {
            min,
            max,
            stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
        };
        let cases = [
            (ramp(0.0, 230.0), Some("gap")),
            (ramp(-1234.56, 98765.43), Some("magnitude")),
            (
                LegendSpec::Diverging {
                    min: -12.5,
                    max: 12.5,
                    pivot: 0.0,
                    stops: vec![[0.0, 0.0, 1.0, 1.0], [1.0, 0.0, 0.0, 1.0]],
                },
                None,
            ),
            (
                LegendSpec::Steps {
                    colours: vec![[0.1, 0.1, 0.1, 1.0]; 4],
                    edges: vec![0.0, 10.25, 200.5, 3000.75, 40000.0],
                },
                Some("population"),
            ),
        ];
        // The face the app draws in, the one `block_width_of` measures.
        let ctx = egui::Context::default();
        crate::design::install_fonts(&ctx);
        for (legend, name) in cases {
            let width = block_width_of(&legend, name);
            assert!(
                width < block_width(),
                "{legend:?}: a number block of {width} is no narrower than a list's"
            );
            assert_eq!(
                width % spacing::SPACE_2,
                0.0,
                "{legend:?}: {width} is not rounded"
            );
            let origin = egui::pos2(10.0, 10.0);
            let out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 400.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    draw_plain(
                        ui.painter(),
                        origin,
                        width,
                        300.0,
                        &legend,
                        name,
                        Mode::Light,
                    );
                },
            );
            let texts: Vec<egui::Rect> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .collect();
            assert!(!texts.is_empty(), "{legend:?}: the block drew no text");
            for text in texts {
                assert!(
                    text.right() <= origin.x + width,
                    "{legend:?}: a label ends at {}, past the block's {width}",
                    text.right() - origin.x
                );
            }
        }
        let list = LegendSpec::Categorical {
            entries: Vec::new(),
        };
        assert_eq!(block_width_of(&list, Some("a")), block_width());
    }

    /// A band only grows while its legend names the same column, so a brush
    /// that narrows a number legend's domain does not move the plot; a new
    /// column, or a guess made before the scales existed, is measured afresh.
    #[test]
    fn a_band_keeps_its_width_for_the_same_column_and_is_measured_afresh_for_another() {
        let band = |path: &str, name: Option<&str>, width: f32| RightBand {
            path: path.to_string(),
            name: name.map(str::to_string),
            measured: true,
            width,
        };
        let guess = |path: &str, width: f32| RightBand {
            path: path.to_string(),
            name: None,
            measured: false,
            width,
        };
        let (narrow, wide) = (60.0, 100.0);
        let kept = keep_wider(
            vec![band("p", Some("v"), narrow)],
            &[band("p", Some("v"), wide)],
        );
        assert_eq!(kept[0].width, wide, "the same column's band narrowed");
        let kept_suppressed = keep_wider(vec![band("p", None, narrow)], &[band("p", None, wide)]);
        assert_eq!(
            kept_suppressed[0].width, wide,
            "a measured suppressed-label legend must retain its high-water width"
        );
        let grown = keep_wider(
            vec![band("p", Some("v"), wide)],
            &[band("p", Some("v"), narrow)],
        );
        assert_eq!(grown[0].width, wide, "the same column's band did not grow");
        let fresh = keep_wider(
            vec![band("p", Some("w"), narrow)],
            &[band("p", Some("v"), wide)],
        );
        assert_eq!(
            fresh[0].width, narrow,
            "a new column kept the last one's band"
        );
        let guessed = keep_wider(vec![band("p", Some("v"), narrow)], &[guess("p", wide)]);
        assert_eq!(guessed[0].width, narrow, "a guess's width was kept");
        let guessed_suppressed = keep_wider(vec![band("p", None, narrow)], &[guess("p", wide)]);
        assert_eq!(
            guessed_suppressed[0].width, narrow,
            "a guess's width must not stick onto a measured suppressed-label legend"
        );
        let other = keep_wider(
            vec![band("p", Some("v"), narrow)],
            &[band("q", Some("v"), wide)],
        );
        assert_eq!(other[0].width, narrow, "another plot's band was kept");

        assert!(same_carving(
            &[guess("p", wide)],
            &[band("p", Some("v"), wide)]
        ));
        assert!(!same_carving(
            &[guess("p", wide)],
            &[band("p", Some("v"), narrow)]
        ));
    }

    /// A block at the right reports the rect it drew: its origin, the block's
    /// width, and a bottom at or below its last swatch.
    #[test]
    fn a_right_block_reports_the_rect_it_drew() {
        let spec = LegendSpec::from_scales(&colour_scale()).expect("a colour scale has a legend");
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 200.0),
            )),
            ..Default::default()
        };
        let mut drawn = None;
        let out = ctx.run_ui(raw, |ui| {
            let painter = ui.painter().clone();
            drawn = Some(draw_plain(
                &painter,
                egui::pos2(10.0, 10.0),
                MAX_BLOCK_WIDTH,
                200.0,
                &spec,
                None,
                Mode::Light,
            ));
        });
        let drawn = drawn.expect("the frame ran");
        assert_eq!(drawn.min, egui::pos2(10.0, 10.0));
        assert_eq!(drawn.width(), block_width());
        let lowest_swatch = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) => Some(r.rect.bottom()),
                _ => None,
            })
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(drawn.bottom() >= lowest_swatch);

        // More categories than the room holds: the rows past `bottom` are cut
        // off, and the rect stops at the room's foot rather than running on.
        let many = LegendSpec::Categorical {
            entries: (0..40)
                .map(|i| crate::legend::LegendEntry {
                    label: format!("category {i}"),
                    colour: [0.1, 0.2, 0.3, 1.0],
                    several: false,
                })
                .collect(),
        };
        let bottom = 120.0;
        let mut drawn = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| {
                drawn = Some(draw_plain(
                    ui.painter(),
                    egui::pos2(10.0, 10.0),
                    MAX_BLOCK_WIDTH,
                    bottom,
                    &many,
                    Some("name"),
                    Mode::Light,
                ));
            },
        );
        let drawn = drawn.expect("the frame ran");
        assert!(
            (drawn.bottom() - bottom).abs() < 1e-3,
            "the rows overflow, so the rect ends at the room's foot, {bottom}, not {}",
            drawn.bottom()
        );
    }

    /// The rects one drawing of a legend painted, each with its fill, and the
    /// parts it listed.
    type Painted = (Vec<(egui::Rect, egui::Color32)>, Vec<LegendPart>);

    /// The swatches and the ramp `block` paints at a plot's right and under a
    /// plot, in that order.
    fn painted_rects(block: &BlockLegend<'_>) -> [Painted; 2] {
        let ctx = egui::Context::default();
        crate::design::install_fonts(&ctx);
        let raw = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 400.0),
            )),
            ..Default::default()
        };
        let rects = |out: &egui::FullOutput| {
            out.shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(r) => Some((r.rect, r.fill)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut right = Vec::new();
        let out = ctx.run_ui(raw(), |ui| {
            draw_block(
                ui.painter(),
                egui::pos2(10.0, 10.0),
                MAX_BLOCK_WIDTH,
                400.0,
                block,
                Mode::Light,
                &mut right,
            );
        });
        let at_right = rects(&out);
        let mut below = Vec::new();
        let out = ctx.run_ui(raw(), |ui| {
            below_block(
                ui.painter(),
                egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(380.0, 60.0)),
                block,
                Mode::Light,
                &mut below,
            );
        });
        [(at_right, right), (rects(&out), below)]
    }

    /// A list under a plot that writes `columns:` centres its rows on the
    /// band while they fit. Rows taller than the band start at the band's top,
    /// so the first row is whole and the rows cut away are the last.
    #[test]
    fn a_list_in_columns_taller_than_its_band_starts_at_the_bands_top() {
        let band = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(380.0, 44.0));
        let tops = |rows: usize, columns: usize| -> Vec<(usize, egui::Rect)> {
            let spec = LegendSpec::Categorical {
                entries: (0..rows)
                    .map(|i| LegendEntry {
                        label: format!("name {i}"),
                        colour: [0.2, 0.4, 0.6, 1.0],
                        several: false,
                    })
                    .collect(),
            };
            let options = LegendOptions {
                columns: Some(columns),
                ..LegendOptions::default()
            };
            let ctx = egui::Context::default();
            crate::design::install_fonts(&ctx);
            let mut parts = Vec::new();
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                below_block(
                    &ui.painter_at(band),
                    band,
                    &BlockLegend {
                        legend: &spec,
                        name: None,
                        options: &options,
                        held: None,
                    },
                    Mode::Light,
                    &mut parts,
                );
            });
            parts
                .into_iter()
                .map(|part| match part {
                    LegendPart::Entry { index, rect } => (index, rect),
                    other => panic!("a row, not {other:?}"),
                })
                .collect()
        };

        // Two rows fit, and stand as far from the band's top as from its foot.
        let fits = tops(2, 1);
        assert_eq!(fits.len(), 2);
        let (above, below) = (
            fits[0].1.top() - band.top(),
            band.bottom() - fits[1].1.bottom(),
        );
        assert!(above > 0.0 && (above - below).abs() < 0.5, "{fits:?}");

        // Six rows in one column, and twelve in two, are taller than the band.
        for (rows, columns) in [(6, 1), (12, 2)] {
            let laid = tops(rows, columns);
            let per_column = rows / columns;
            for column in 0..columns {
                let first = laid[column * per_column].1;
                assert_eq!(
                    first.top(),
                    band.top(),
                    "{rows} rows in {columns}: {laid:?}"
                );
            }
            // What the pane keeps of them is the first rows, whole.
            let kept = parts_within(
                laid.iter()
                    .map(|(index, rect)| LegendPart::Entry {
                        index: *index,
                        rect: *rect,
                    })
                    .collect(),
                band,
            );
            assert!(
                matches!(kept.first(), Some(LegendPart::Entry { index: 0, rect }) if *rect == laid[0].1),
                "{kept:?}"
            );
            assert!(kept.len() < rows, "{kept:?}");
        }
    }

    /// While a legend's selection holds names, the rows it does not hold are
    /// painted at a fifth of their ink, at a plot's right and under a plot,
    /// and with nothing held each row is painted whole.
    #[test]
    fn the_rows_a_selection_does_not_hold_are_painted_dimmed() {
        let spec = LegendSpec::Categorical {
            entries: ["a", "b", "c"]
                .into_iter()
                .map(|label| LegendEntry {
                    label: label.into(),
                    colour: [0.2, 0.4, 0.6, 1.0],
                    several: false,
                })
                .collect(),
        };
        let options = LegendOptions::default();
        let held = LegendHeld::Names(vec![brightfield_sql::ir::ScalarValue::Text("b".into())]);
        let block = |held| BlockLegend {
            legend: &spec,
            name: None,
            options: &options,
            held,
        };
        for (rects, _) in painted_rects(&block(Some(&held))) {
            let alphas: Vec<u8> = rects.iter().map(|(_, fill)| fill.a()).collect();
            assert_eq!(alphas, [51, 255, 51]);
        }
        for (rects, _) in painted_rects(&block(None)) {
            assert!(rects.iter().all(|(_, fill)| fill.a() == 255), "{rects:?}");
            assert_eq!(rects.len(), 3);
        }
    }

    /// A ramp a pane or a band shows part of takes the pointer on that part
    /// alone, and its values are still read along the whole ramp: the edge of
    /// the part shown is the value drawn there, and not the ramp's last.
    #[test]
    fn a_ramp_cut_by_its_room_reads_its_values_along_its_whole_length() {
        let whole = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 12.0));
        let drawn = DrawnLegend {
            plot: Some(0),
            plot_path: "root".to_string(),
            legend: PlotLegend {
                channel: LegendChannel::Color,
                path: None,
                spec: LegendSpec::Sequential {
                    min: 0.0,
                    max: 100.0,
                    stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
                },
                name: None,
                options: LegendOptions::default(),
            },
            rect: whole,
            parts: vec![LegendPart::Ramp {
                rect: whole,
                whole,
                horizontal: true,
            }],
        };
        let left_half = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 12.0));
        let cut = drawn.within(left_half);
        assert!(matches!(
            cut.parts[..],
            [LegendPart::Ramp { rect, whole: kept, .. }] if rect == left_half && kept == whole
        ));
        let ramp = cut.ramp().expect("a ramp");
        assert_eq!(ramp.rect, whole);
        let at_edge = ramp_fraction(ramp.rect, ramp.horizontal, egui::pos2(100.0, 6.0));
        assert!((ramp.scale.value_at(at_edge) - 50.0).abs() < 1e-6);
    }

    /// The range a legend's selection holds is painted over that part of its
    /// ramp, at a plot's right and under a plot, and nothing is painted over
    /// a ramp whose selection holds none.
    #[test]
    fn a_held_range_is_painted_over_its_part_of_the_ramp() {
        let spec = LegendSpec::Sequential {
            min: 0.0,
            max: 100.0,
            stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
        };
        let options = LegendOptions::default();
        let held = LegendHeld::Span(25.0, 75.0);
        let block = |held| BlockLegend {
            legend: &spec,
            name: None,
            options: &options,
            held,
        };
        let plain = painted_rects(&block(None));
        for (i, (rects, parts)) in painted_rects(&block(Some(&held))).into_iter().enumerate() {
            let ramp = ramp_among(&parts, &spec).expect("a ramp");
            let span = ramp.span_rect(25.0, 75.0);
            assert!(span.is_positive() && ramp.rect.contains_rect(span));
            // The span's fill and its outline, over the ramp's strips.
            assert_eq!(rects.len(), plain[i].0.len() + 2);
            assert_eq!(rects.last().map(|(rect, _)| *rect), Some(span));
        }
    }

    /// Wrapped categorical legend entries advance by their laid-out height so
    /// multi-line labels never overlap the previous or next entry, and each
    /// swatch aligns beside its own label's first line.
    #[test]
    fn wrapped_categorical_legend_entries_do_not_overlap() {
        let entries = vec![
            LegendEntry {
                label: "Shallow (under 70 km)".into(),
                colour: [0.1, 0.4, 0.7, 1.0],
                several: false,
            },
            LegendEntry {
                label: "Intermediate (70 to 300 km)".into(),
                colour: [0.8, 0.6, 0.1, 1.0],
                several: false,
            },
            LegendEntry {
                label: "Deep (300 km and below)".into(),
                colour: [0.2, 0.7, 0.5, 1.0],
                several: false,
            },
            LegendEntry {
                label: "Short".into(),
                colour: [0.7, 0.2, 0.3, 1.0],
                several: false,
            },
            LegendEntry {
                label: "2007 Great Recession recovery".into(),
                colour: [0.4, 0.3, 0.7, 1.0],
                several: false,
            },
        ];
        let spec = LegendSpec::Categorical {
            entries: entries.clone(),
        };
        let ctx = egui::Context::default();
        crate::design::install_fonts(&ctx);
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 400.0),
                )),
                ..Default::default()
            },
            |ui| {
                draw_plain(
                    ui.painter(),
                    egui::pos2(10.0, 10.0),
                    MAX_BLOCK_WIDTH,
                    400.0,
                    &spec,
                    Some("depth_band"),
                    Mode::Light,
                );
            },
        );
        let mut texts: Vec<(String, egui::Rect, usize)> = Vec::new();
        let mut swatches: Vec<egui::Rect> = Vec::new();
        for clipped in &out.shapes {
            match &clipped.shape {
                egui::Shape::Text(t) => {
                    texts.push((
                        t.galley.text().to_string(),
                        t.visual_bounding_rect(),
                        t.galley.rows.len(),
                    ));
                }
                egui::Shape::Rect(r) => swatches.push(r.rect),
                _ => {}
            }
        }
        // First text shape is the legend name; the rest are the five entries.
        assert_eq!(texts.len(), entries.len() + 1, "{texts:?}");
        assert_eq!(swatches.len(), entries.len(), "{swatches:?}");
        assert!(
            texts[1..].iter().any(|(_, _, rows)| *rows > 1),
            "at least one fixture label must wrap inside LABEL_COLUMN: {texts:?}"
        );
        for pair in texts.windows(2) {
            let (prev_label, prev_rect, _) = &pair[0];
            let (next_label, next_rect, _) = &pair[1];
            assert!(
                prev_rect.bottom() < next_rect.top(),
                "{prev_label:?} ({prev_rect:?}) overlaps {next_label:?} ({next_rect:?})"
            );
        }
        for (swatch, (label, text_rect, _)) in swatches.iter().zip(&texts[1..]) {
            assert!(
                swatch.top() >= text_rect.top() - 4.0
                    && swatch.bottom() <= text_rect.bottom() + 4.0,
                "swatch {swatch:?} drifted off label {label:?} ({text_rect:?})"
            );
        }
    }
}
