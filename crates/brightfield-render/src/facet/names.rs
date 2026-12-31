//! Which sides of the panels their names stand, and the room they take there.

use brightfield_spec::layout::{
    AxesSettings, AxisSettings, AxisSide, FacetSideSettings, FrameEdge, DEFAULT_MARGIN_LEFT,
    DEFAULT_TICK_PADDING, DEFAULT_TICK_SIZE, TITLE_BAND,
};
use kurbo::Rect;

use super::{NAME_COLUMN_SHARE, NAME_GAP, NAME_ROW};
use crate::axis::x_axis_bottom_floor;
use crate::mark::AxisPlace;
use crate::text::{measure_width, LABEL_SIZE};

/// The most of a chart's height that turned names take, before each is cut.
const TURNED_NAME_SHARE: f64 = 0.25;

/// A line of names along one edge of the panels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NameLine {
    pub edge: FrameEdge,
    /// The pixels the plot's own axis takes between the panels and the names.
    pub clear: f64,
    /// The pixels kept outside the names for that axis's title.
    pub beyond: f64,
    /// Whether the names' own title stands here.
    pub titled: bool,
}

impl NameLine {
    fn at(edge: FrameEdge) -> Self {
        Self {
            edge,
            clear: 0.0,
            beyond: 0.0,
            titled: false,
        }
    }

    /// The room `names` take from the panels outwards, on a chart `extent`
    /// pixels long that way.
    pub fn depth(&self, settings: &FacetSideSettings, names: &[String], extent: f64) -> f64 {
        let title = if self.titled { TITLE_BAND } else { 0.0 };
        self.clear + self.beyond + title + self.names_depth(settings, names, extent)
    }

    fn names_depth(&self, settings: &FacetSideSettings, names: &[String], extent: f64) -> f64 {
        let across = matches!(self.edge, FrameEdge::Top | FrameEdge::Bottom);
        let widest = names
            .iter()
            .map(|name| measure_width(name, LABEL_SIZE))
            .fold(0.0_f64, f64::max);
        if !settings.axis.moves_ticks() {
            return if across {
                NAME_ROW
            } else {
                widest.min(extent * NAME_COLUMN_SHARE) + NAME_GAP + 2.0
            };
        }
        let room = name_room(settings, across, extent, f64::INFINITY);
        let (sin, cos) = settings
            .axis
            .tick_rotate
            .unwrap_or(0.0)
            .to_radians()
            .sin_cos();
        let (width, height) = (widest.min(room), f64::from(LABEL_SIZE));
        let outward = if across {
            width * sin.abs() + height * cos.abs()
        } else {
            width * cos.abs() + height * sin.abs()
        };
        (name_offset(settings, self.edge) + outward + 4.0).max(0.0)
    }
}

/// `axis` as names moved by its settings are drawn: with no tick marks unless it
/// gives them a length, and no line along them, as Observable Plot has it.
pub(crate) fn as_drawn(axis: &AxisSettings) -> AxisSettings {
    AxisSettings {
        tick_size: axis.tick_size.or(Some(0.0)),
        line: Some(false),
        ..axis.clone()
    }
}

/// How far from the edge the names hang, as an axis drawn there hangs its labels.
fn name_offset(settings: &FacetSideSettings, edge: FrameEdge) -> f64 {
    AxisPlace {
        edge,
        frame: Rect::ZERO,
        outer: Rect::ZERO,
        settings: &as_drawn(&settings.axis),
        default_tick_size: 0.0,
    }
    .label_offset()
}

/// The length a name is cut to: `along`, the room between two names, where it
/// runs along the panels, and a share of the chart where it runs out from them.
pub(crate) fn name_room(
    settings: &FacetSideSettings,
    across: bool,
    extent: f64,
    along: f64,
) -> f64 {
    let turn = settings.axis.tick_rotate.unwrap_or(0.0).to_radians();
    let outward = if across {
        turn.sin().abs()
    } else {
        turn.cos().abs()
    };
    let share = if across {
        TURNED_NAME_SHARE
    } else {
        NAME_COLUMN_SHARE
    };
    // A name turned by any readable angle has the row to itself.
    if outward < 0.17 {
        along
    } else {
        extent * share / outward
    }
}

/// Which side of the panels their names stand: above and at the right, unless
/// the plot's own axis is there alone or the plot writes a side.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NamePlaces {
    /// The `fx` names' lines, the one with their title first.
    pub across: Vec<NameLine>,
    /// The `fy` names' lines.
    pub down: Vec<NameLine>,
}

impl Default for NamePlaces {
    fn default() -> Self {
        Self {
            across: vec![NameLine::at(FrameEdge::Top)],
            down: vec![NameLine::at(FrameEdge::Right)],
        }
    }
}

impl NamePlaces {
    /// Where the names stand beside `axes`. `drawn` says whether the x axis is
    /// drawn, and the y.
    pub fn beside(
        (fx, fy): (&FacetSideSettings, &FacetSideSettings),
        axes: &AxesSettings,
        drawn: (bool, bool),
    ) -> Self {
        let of = |shown: bool, edges: Vec<FrameEdge>| if shown { edges } else { Vec::new() };
        let x = of(drawn.0, axes.x.edges(FrameEdge::Bottom));
        let y = of(drawn.1, axes.y.edges(FrameEdge::Left));
        let labels = DEFAULT_TICK_SIZE + DEFAULT_TICK_PADDING + f64::from(LABEL_SIZE);
        let clear = |edge| match edge {
            FrameEdge::Top if x.contains(&edge) => labels + axes.x.reach(),
            FrameEdge::Bottom if x.contains(&edge) => {
                x_axis_bottom_floor(true, false) + axes.x.reach()
            }
            FrameEdge::Right if y.contains(&edge) => DEFAULT_MARGIN_LEFT + axes.y.reach(),
            FrameEdge::Left if y.contains(&edge) => {
                DEFAULT_MARGIN_LEFT - TITLE_BAND + axes.y.reach()
            }
            _ => 0.0,
        };
        // An axis's title stands at the chart's edge, on the first edge the axis
        // does. An x title below the panels is beside its labels.
        let beyond = |edge| {
            let title =
                edge != FrameEdge::Bottom && (x.first() == Some(&edge) || y.first() == Some(&edge));
            if title {
                TITLE_BAND
            } else {
                0.0
            }
        };
        let lines = |settings: &FacetSideSettings, usual: FrameEdge| {
            let asked = settings
                .axis
                .side
                .is_some_and(|side| side != AxisSide::Usual);
            settings
                .axis
                .edges(usual)
                .into_iter()
                .enumerate()
                .map(|(i, edge)| NameLine {
                    edge,
                    clear: clear(edge),
                    beyond: if asked { beyond(edge) } else { 0.0 },
                    titled: i == 0 && settings.title().is_some_and(|title| !title.is_empty()),
                })
                .collect()
        };
        let below = x.is_empty() || x == [FrameEdge::Top];
        let at_left = y.is_empty() || y == [FrameEdge::Right];
        Self {
            across: lines(
                fx,
                if below {
                    FrameEdge::Bottom
                } else {
                    FrameEdge::Top
                },
            ),
            down: lines(
                fy,
                if at_left {
                    FrameEdge::Left
                } else {
                    FrameEdge::Right
                },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use brightfield_spec::layout::{collect_plot_nodes, read_facet_settings};
    use brightfield_spec::{parse_spec, Format};
    use serde_json::Value;

    use super::*;

    /// **Moved names hang as far from the panels as Observable Plot hangs them**,
    /// for a tick length, a gap and a turn, on each side.
    #[test]
    fn names_hang_where_observable_plot_hangs_them() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/plot_reference/facets.json"
        );
        let text = std::fs::read_to_string(path).expect("the reference is readable");
        let cases: Value = serde_json::from_str(&text).expect("the reference is JSON");
        let mut checked = 0;
        for (written, case) in cases.as_object().expect("a map of cases") {
            for (side, usual) in [("fx", FrameEdge::Top), ("fy", FrameEdge::Right)] {
                let Some(theirs) = case[side]["nameOffset"].as_f64() else {
                    continue;
                };
                let mut spec: Value = serde_json::from_str(written).expect("a case's settings");
                spec["plot"] = serde_json::json!([{"mark": "dot", "x": "x", "y": "y"}]);
                let parsed = parse_spec(&spec.to_string(), Format::Json).expect("the case parses");
                let plot = collect_plot_nodes(&parsed.spec)[0].1;
                let read = read_facet_settings(plot, &parsed.spec.params);
                let settings = if side == "fx" { &read.x } else { &read.y };
                if !settings.axis.moves_ticks() {
                    continue;
                }
                let edge = settings.axis.edges(usual)[0];
                let ours = name_offset(settings, edge);
                assert!(
                    (ours - theirs).abs() < 0.01,
                    "{written} {side}: {ours}, and Plot {theirs}"
                );
                checked += 1;
            }
        }
        assert!(checked >= 6, "{checked} cases hang a moved name");
    }

    /// A long turned name takes a share of the chart and no more, however it is
    /// turned.
    #[test]
    fn a_long_name_takes_no_more_than_its_share() {
        let name = ["a very long name ".repeat(40)];
        for turn in [-90.0, -45.0, 30.0, 90.0] {
            let settings = FacetSideSettings {
                axis: AxisSettings {
                    tick_rotate: Some(turn),
                    ..AxisSettings::default()
                },
                ..FacetSideSettings::default()
            };
            let depth = NameLine::at(FrameEdge::Top).depth(&settings, &name, 400.0);
            assert!(depth > 50.0 && depth < 100.0 + 40.0, "{turn}: {depth}");
        }
    }
}
