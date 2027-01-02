//! Axis + plot titles — resolve the spec's Override/Suppress/Derive decisions
//! against the plot's channel maps into concrete title text, and grow the plot
//! margins to reserve a fixed band for each present title.
//!
//! The DERIVE decision (from [`brightfield_spec::layout::resolve_axis_titles`])
//! is turned into a field name HERE — where the channel map lives — because the
//! spec crate can't see the render `ChannelMap`. The resolved titles then ride a
//! render arg (not `ChartLayout`, which stays `Copy`), and
//! are captured in the `ChromeSnapshot` gate.

use brightfield_spec::ast::PlotNode;
use brightfield_spec::layout::{
    resolve_axis_titles, resolve_plot_stack_offset, title_bands, AxesSettings, AxisTitle,
    StackOffset,
};

use crate::channel::{Channel, ChannelMap};
use crate::layout::Margins;
use crate::text::{HEADING_SIZE, TITLE_SIZE};

/// A plot's fully-resolved titles: the concrete text (or `None`) for each
/// positional axis and the plot, ready to render and to size margins. A
/// `Suppress`, an underivable (interval-only / augment-only), or an absent axis
/// is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedTitles {
    /// The x-axis title, if any (drawn below the tick labels).
    pub x: Option<String>,
    /// The y-axis title, if any (drawn rotated up the left margin).
    pub y: Option<String>,
    /// The per-plot title, if any (drawn above the frame).
    pub plot: Option<String>,
}

impl ResolvedTitles {
    /// True when the plot carries no title at all (no margin growth, no ink).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.x.is_none() && self.y.is_none() && self.plot.is_none()
    }

    /// These titles with each axis's kept only where it stands in the row or
    /// column a count of the rows past an end is drawn in: below the plot for x,
    /// up its left side for y.
    #[must_use]
    pub fn beside_counts(&self, axes: &AxesSettings) -> Self {
        let bands = title_bands(axes, (self.x.is_some(), self.y.is_some()));
        Self {
            x: self.x.clone().filter(|_| bands.bottom > 0.0),
            y: self.y.clone().filter(|_| bands.left > 0.0),
            plot: self.plot.clone(),
        }
    }
}

/// Prefix marking a column brightfield synthesised rather than read from the
/// author's data — `__bf_count`, `__bf_bin_x2`, `__bf_hex_dx`. Deriving a title
/// from one would put an internal alias in front of a reader: a histogram
/// counting rows would label its y-axis `__bf_count`, which names nothing the
/// author wrote.
const RESERVED_COLUMN_PREFIX: &str = "__bf_";

/// The reserved column a counting aggregate lands in, and the axis title it
/// earns. There is no shared const to import: this crate's own two are private
/// (`channel::AGGREGATE_COUNT_COL`, `mark::DENSITY_COUNT_COL`), and
/// `brightfield-sql` mostly writes the bare literal anyway — `"__bf_count"`
/// appears there seven times against two uses of its own `HEX_COUNT_COL`. So
/// this matches the literal, like everything else that touches the name.
///
/// Suppression is the right default for a reserved column and the wrong answer
/// for this one: `__bf_count` is the ONLY synthesised column whose meaning has
/// a name in the reader's language. A histogram's y-axis is counting rows, so
/// it says `Count` — brightfield choosing a word, not matching one.
const COUNT_COLUMN: &str = "__bf_count";
/// The axis title [`COUNT_COLUMN`] resolves to.
const COUNT_TITLE: &str = "Count";

/// The reserved stack-top columns a GROUPED binned rect's value axis is bound
/// to — `brightfield-sql`'s `STACK_HI_X_COL` and `STACK_HI_Y_COL`, matched as
/// literals for the reason [`COUNT_COLUMN`] is.
///
/// They earn a title on the same grounds `__bf_count` does: the axis is
/// counting rows, and the fact that the number reaching the reader is a
/// running total rather than a bare count does not change what it counts.
const STACK_TOP_COLUMNS: [&str; 2] = ["__bf_stack_x2", "__bf_stack_y2"];

/// The axis title a stack column resolves to when the plot divided each
/// segment by its own group's total. The axis is then a fraction of a bin
/// rather than a number of rows, and the bars stop at 1 — which is the one
/// height a count axis cannot be reading.
const SHARE_TITLE: &str = "Share";

/// Resolve one axis's decision against the mark channel maps. A `Derive` axis
/// takes the FIRST map (in mark order) that binds the positional channel to a
/// COLUMN the author could have named — subsuming the `entries[0]` default and
/// covering a literal-first mark (e.g. a `ruleY` at a constant) whose bound
/// sibling names the axis. An interval-only axis (`x1`/`x2`, `y1`/`y2` — no
/// plain `x`/`y` column), an augment-only axis, and an axis bound only to a
/// reserved lowerer output ([`RESERVED_COLUMN_PREFIX`]) each name no field, so
/// `Derive` yields `None` — except [`COUNT_COLUMN`], which names a quantity
/// rather than a field and titles its axis [`COUNT_TITLE`]. A derived title of
/// a percent axis ends in `(%)`, where `numbers` says the axis is one of numbers.
fn resolve_axis(
    decision: &AxisTitle,
    channel: Channel,
    maps: &[&ChannelMap],
    offset: StackOffset,
    numbers: bool,
) -> Option<String> {
    match decision {
        AxisTitle::Override(s) => Some(s.clone()),
        AxisTitle::Suppress => None,
        AxisTitle::Derive => maps.iter().find_map(|m| {
            let col = m.get(channel)?;
            let percent = |label: String| match channel {
                _ if !numbers => label,
                Channel::X if m.axis_tuning().0.tuning.percent => format!("{label} (%)"),
                Channel::Y if m.axis_tuning().1.tuning.percent => format!("{label} (%)"),
                _ => label,
            };
            // A stack measured against its own total is a share, whatever its
            // segments add up. Any other calculated axis says what it is of.
            let is_share =
                STACK_TOP_COLUMNS.contains(&col) && matches!(offset, StackOffset::Normalize);
            if let Some(label) = m.computed_label(channel).filter(|_| !is_share) {
                return Some(percent(match label {
                    "count" => COUNT_TITLE.to_string(),
                    label => label.to_string(),
                }));
            }
            if col == COUNT_COLUMN {
                return Some(percent(COUNT_TITLE.to_string()));
            }
            if STACK_TOP_COLUMNS.contains(&col) {
                return Some(percent(match offset {
                    StackOffset::Normalize => SHARE_TITLE.to_string(),
                    StackOffset::None => COUNT_TITLE.to_string(),
                }));
            }
            (!col.starts_with(RESERVED_COLUMN_PREFIX)).then(|| percent(col.to_string()))
        }),
    }
}

/// Resolve a plot's [`ResolvedTitles`] from its attributes + the mark channel
/// maps. The Override/Suppress/Derive decision comes from the pure spec resolver
/// ([`resolve_axis_titles`]); the Derive field name and the plot title text are
/// filled in here. `numbers` says whether x is an axis of numbers, and y
/// ([`crate::scene::axes_of_numbers`]): one of names or dates is not in percent.
#[must_use]
pub fn resolve_titles(
    plot: &PlotNode,
    channel_maps: &[&ChannelMap],
    numbers: (bool, bool),
) -> ResolvedTitles {
    let decided = resolve_axis_titles(plot);
    let offset = resolve_plot_stack_offset(plot);
    ResolvedTitles {
        x: resolve_axis(&decided.x, Channel::X, channel_maps, offset, numbers.0),
        y: resolve_axis(&decided.y, Channel::Y, channel_maps, offset, numbers.1),
        plot: decided.plot,
    }
}

/// Fixed title-band width added to a margin for one present title: the font
/// height plus padding. A title runs ALONG its axis, so the extent it consumes
/// IN the margin is this constant cross-axis band, independent of text length.
///
/// The spec crate's constant, so its parse-time fit check grows a plot's
/// margins by the band this layout reserves; the assertion below keeps it the
/// title font plus its padding.
pub const TITLE_BAND: f64 = brightfield_spec::layout::TITLE_BAND;
const _: () = assert!(TITLE_BAND == TITLE_SIZE as f64 + 8.0);

/// The band a plot title adds to the top margin: the heading's size plus the
/// room above its baseline and beneath it before the plot. The spec crate's
/// constant, for the reason [`TITLE_BAND`] is.
pub const PLOT_TITLE_BAND: f64 = brightfield_spec::layout::PLOT_TITLE_BAND;
const _: () = assert!(PLOT_TITLE_BAND == HEADING_SIZE as f64 + 14.0);

/// [`grow_margins`] for a chart `width` wide: a plot title that wraps onto a
/// second line there ([`crate::axis::heading_lines`]) grows the top by that
/// line's height too.
#[must_use]
pub fn grow_margins_at(
    base: Margins,
    titles: &ResolvedTitles,
    axes: &AxesSettings,
    width: f64,
) -> Margins {
    let mut grown = grow_margins(base, titles, axes);
    if let Some(title) = titles.plot.as_deref() {
        let lines = crate::axis::heading_lines(title, crate::axis::plot_title_width(width))
            .lines
            .len();
        grown.top += crate::axis::HEADING_LINE_HEIGHT * (lines.saturating_sub(1) as f64);
    }
    grown
}

/// Grow the base margins to reserve a fixed band for each present title: a
/// [`TITLE_BAND`] on the side an axis title stands ([`title_bands`]), left for y
/// and below for x where the plot moves neither, and a [`PLOT_TITLE_BAND`] top
/// for a plot title.
/// Absent titles leave that side at its base (Observable-default) value. Both layout models feed this the same base +
/// titles, so their grown margins agree per-side.
#[must_use]
pub fn grow_margins(base: Margins, titles: &ResolvedTitles, axes: &AxesSettings) -> Margins {
    let bands = title_bands(axes, (titles.x.is_some(), titles.y.is_some()));
    Margins {
        left: base.left + bands.left,
        bottom: base.bottom + bands.bottom,
        top: base.top
            + bands.top
            + if titles.plot.is_some() {
                PLOT_TITLE_BAND
            } else {
                0.0
            },
        right: base.right + bands.right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::ast::{PlotNode, SpecValue};
    use indexmap::IndexMap;

    /// The titles of a plot whose two axes are of numbers.
    fn resolve_titles(plot: &PlotNode, channel_maps: &[&ChannelMap]) -> ResolvedTitles {
        super::resolve_titles(plot, channel_maps, (true, true))
    }

    fn plot_with(attrs: &[(&str, SpecValue)]) -> PlotNode {
        let mut attributes = IndexMap::new();
        for (k, v) in attrs {
            attributes.insert((*k).to_string(), v.clone());
        }
        PlotNode {
            items: vec![],
            attributes,
        }
    }

    fn map_cols(cols: &[(Channel, &str)]) -> ChannelMap {
        let mut m = ChannelMap::new();
        for (c, col) in cols {
            m.insert(*c, (*col).to_string());
        }
        m
    }

    #[test]
    fn derive_override_suppress_and_interval() {
        // Bare plot, column-bound x/y → derived field names.
        let cm = map_cols(&[(Channel::X, "temp"), (Channel::Y, "power")]);
        let t = resolve_titles(&plot_with(&[]), &[&cm]);
        assert_eq!(t.x.as_deref(), Some("temp"));
        assert_eq!(t.y.as_deref(), Some("power"));

        // Override wins; explicit null suppresses (→ None, no band).
        let t = resolve_titles(
            &plot_with(&[
                ("xLabel", SpecValue::String("Temperature (°C)".into())),
                ("yLabel", SpecValue::Null),
            ]),
            &[&cm],
        );
        assert_eq!(t.x.as_deref(), Some("Temperature (°C)"));
        assert_eq!(t.y, None);

        // Interval-only axis (x1/x2, no plain x) → no derived title.
        let interval = map_cols(&[
            (Channel::X1, "lo"),
            (Channel::X2, "hi"),
            (Channel::Y, "count"),
        ]);
        let t = resolve_titles(&plot_with(&[]), &[&interval]);
        assert_eq!(
            t.x, None,
            "interval-only x names no single field → no title"
        );
        assert_eq!(t.y.as_deref(), Some("count"));
    }

    /// A reserved column names no field, so it never becomes a title — while
    /// the author's own column on the same mark still must. The computed
    /// histogram is the case: `x2` is the synthesised high bin edge, `x` is the
    /// column the author wrote.
    #[test]
    fn a_reserved_lowerer_column_names_no_axis() {
        // An interval-only x whose high edge is reserved: neither half may
        // title the axis, and the reserved name must not leak.
        let edges_only = map_cols(&[(Channel::X1, "lo"), (Channel::X2, "__bf_bin_x2")]);
        let t = resolve_titles(&plot_with(&[]), &[&edges_only]);
        assert_eq!(t.x, None, "an interval-only x names no single field");

        let histogram = map_cols(&[
            (Channel::X, "delay"),
            (Channel::X1, "delay"),
            (Channel::X2, "__bf_bin_x2"),
            (Channel::Y, "__bf_count"),
        ]);
        let t = resolve_titles(&plot_with(&[]), &[&histogram]);
        assert_eq!(t.x.as_deref(), Some("delay"), "the binned column titles x");

        // A reserved binding on a channel a sibling DOES bind to a real column
        // is skipped over, not treated as an answer.
        let reserved_y = map_cols(&[(Channel::Y, "__bf_hex_dy")]);
        let sibling = map_cols(&[(Channel::Y, "level")]);
        let t = resolve_titles(&plot_with(&[]), &[&reserved_y, &sibling]);
        assert_eq!(t.y.as_deref(), Some("level"));
    }

    /// The counting axis says `Count` — the one exception to the suppression
    /// above (see [`COUNT_COLUMN`]), in both orientations, and a DERIVE-time
    /// one only: a sibling's real column and an explicit label both still win.
    #[test]
    fn the_count_column_titles_its_axis_count() {
        let histogram = map_cols(&[
            (Channel::X, "delay"),
            (Channel::X1, "delay"),
            (Channel::X2, "__bf_bin_x2"),
            (Channel::Y, "__bf_count"),
        ]);
        let t = resolve_titles(&plot_with(&[]), &[&histogram]);
        assert_eq!(
            t.y.as_deref(),
            Some("Count"),
            "a histogram's y-axis counts rows and must say so"
        );
        assert_eq!(t.x.as_deref(), Some("delay"), "x is unaffected");

        // The transpose: a rectX histogram counts along x.
        let transposed = map_cols(&[
            (Channel::Y, "delay"),
            (Channel::Y1, "delay"),
            (Channel::Y2, "__bf_bin_y2"),
            (Channel::X, "__bf_count"),
        ]);
        let t = resolve_titles(&plot_with(&[]), &[&transposed]);
        assert_eq!(t.x.as_deref(), Some("Count"));

        // A mark that binds a real column to the same axis still wins if it
        // comes first — the count title is a derivation, not an override.
        let sibling = map_cols(&[(Channel::Y, "level")]);
        let t = resolve_titles(&plot_with(&[]), &[&sibling, &histogram]);
        assert_eq!(t.y.as_deref(), Some("level"));

        // An explicit override still wins — the mapping is about DERIVE only.
        let t = resolve_titles(
            &plot_with(&[("yLabel", SpecValue::String("Flights".into()))]),
            &[&histogram],
        );
        assert_eq!(t.y.as_deref(), Some("Flights"));

        // …and an explicit null still suppresses it.
        let t = resolve_titles(&plot_with(&[("yLabel", SpecValue::Null)]), &[&histogram]);
        assert_eq!(t.y, None);
    }

    #[test]
    fn multimark_first_column_bound_entry_names_the_axis() {
        // First mark binds y to a literal only (no y column); the second binds
        // y to `level`. Derive must pick the bound sibling, not drop the title.
        let mut literal_first = ChannelMap::new();
        literal_first.insert(Channel::X, "date".into());
        literal_first.insert_literal(Channel::Y, 30.0);
        let bound = map_cols(&[(Channel::X, "date"), (Channel::Y, "level")]);
        let t = resolve_titles(&plot_with(&[]), &[&literal_first, &bound]);
        assert_eq!(
            t.y.as_deref(),
            Some("level"),
            "first column-bound entry names y"
        );
        assert_eq!(t.x.as_deref(), Some("date"));
    }

    #[test]
    fn grow_margins_reserves_a_band_per_present_title() {
        let base = Margins::default();
        // All three present → left/bottom/top each grow by the band; right holds.
        let all = ResolvedTitles {
            x: Some("x".into()),
            y: Some("y".into()),
            plot: Some("p".into()),
        };
        let unmoved = AxesSettings::default();
        let g = grow_margins(base, &all, &unmoved);
        assert!((g.left - (base.left + TITLE_BAND)).abs() < f64::EPSILON);
        assert!((g.bottom - (base.bottom + TITLE_BAND)).abs() < f64::EPSILON);
        assert!((g.top - (base.top + PLOT_TITLE_BAND)).abs() < f64::EPSILON);
        assert!(
            (g.right - base.right).abs() < f64::EPSILON,
            "no title stands at the right"
        );

        // No titles → margins unchanged (an untitled plot is byte-identical).
        let none = ResolvedTitles::default();
        let g0 = grow_margins(base, &none, &unmoved);
        assert!((g0.left - base.left).abs() < f64::EPSILON);
        assert!((g0.bottom - base.bottom).abs() < f64::EPSILON);
        assert!((g0.top - base.top).abs() < f64::EPSILON);
        assert!(none.is_empty());
    }
}
