//! Where the parts of one axis stand: its tick marks, the point, side and turn
//! of its tick labels, and those of its title.
//!
//! The rules are Observable Plot's, and `tests/data/plot_reference/axes.json`
//! holds what Plot drew for them. A plot's own axis and an `axisX` or `axisY`
//! mark are both placed here, so the same setting puts both in one place.

use brightfield_spec::layout::{AxisSettings, FrameEdge, LabelAnchor, LabelArrow, LineAnchor};
use kurbo::{Line, Rect};

use crate::scale::Scale;
use crate::text::TextAnchor;

/// The gap Plot leaves between an axis's title and the chart's edge.
const TITLE_EDGE: f64 = 3.0;

/// One edge of a frame an axis stands on, and what it was asked for.
#[derive(Clone, Copy)]
pub(crate) struct AxisPlace<'a> {
    pub edge: FrameEdge,
    /// The frame the axis runs along.
    pub frame: Rect,
    /// What the title stands inside: the chart, less its heading and any note
    /// at its foot.
    pub outer: Rect,
    pub settings: &'a AxisSettings,
    /// A tick's length where the settings write none.
    pub default_tick_size: f64,
}

/// Where text hangs from a point: the side of the point it is on, along its
/// line and across it, and its turn in degrees clockwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hang {
    pub anchor: TextAnchor,
    pub line: LineAnchor,
    pub rotate: f64,
}

/// An axis title's point and how it hangs from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TitlePose {
    pub x: f64,
    pub y: f64,
    pub hang: Hang,
}

impl AxisPlace<'_> {
    /// Whether the axis runs across the page.
    pub fn across(&self) -> bool {
        matches!(self.edge, FrameEdge::Top | FrameEdge::Bottom)
    }

    /// The way out of the frame from this edge: 1 to the right or down.
    pub fn outward(&self) -> f64 {
        match self.edge {
            FrameEdge::Top | FrameEdge::Left => -1.0,
            FrameEdge::Right | FrameEdge::Bottom => 1.0,
        }
    }

    /// Where the edge is, on the axis it is square to.
    pub fn at(&self) -> f64 {
        match self.edge {
            FrameEdge::Top => self.frame.y0,
            FrameEdge::Right => self.frame.x1,
            FrameEdge::Bottom => self.frame.y1,
            FrameEdge::Left => self.frame.x0,
        }
    }

    /// The room outside the frame on this side.
    fn margin(&self) -> f64 {
        match self.edge {
            FrameEdge::Top => self.frame.y0 - self.outer.y0,
            FrameEdge::Right => self.outer.x1 - self.frame.x1,
            FrameEdge::Bottom => self.outer.y1 - self.frame.y1,
            FrameEdge::Left => self.frame.x0 - self.outer.x0,
        }
    }

    pub fn tick_size(&self) -> f64 {
        self.settings.tick_size.unwrap_or(self.default_tick_size)
    }

    /// Whether a line runs along the axis. One with no tick marks has none
    /// unless it asks, and nor does a row of small charts' names.
    pub fn draws_line(&self) -> bool {
        self.settings.line.unwrap_or(self.tick_size() != 0.0)
    }

    /// The line along the axis.
    pub fn line(&self) -> Line {
        let (frame, at) = (self.frame, self.at());
        if self.across() {
            Line::new((frame.x0, at), (frame.x1, at))
        } else {
            Line::new((at, frame.y0), (at, frame.y1))
        }
    }

    /// The tick mark at `position` along the axis.
    pub fn tick(&self, position: f64) -> Line {
        let (at, end) = (self.at(), self.at() + self.outward() * self.tick_size());
        if self.across() {
            Line::new((position, at), (position, end))
        } else {
            Line::new((at, position), (end, position))
        }
    }

    fn turn(&self) -> f64 {
        self.settings.tick_rotate.unwrap_or(0.0)
    }

    /// How far out from the edge a tick label hangs. A turned label stands a
    /// little further out, unless the settings write the gap.
    pub fn label_offset(&self) -> f64 {
        let size = self.tick_size();
        let turn = self.turn();
        let turned = if self.across() {
            turn.abs() >= 10.0
        } else {
            turn.abs() > 60.0
        };
        let extra = if turned && self.settings.tick_padding.is_none() {
            4.0 * turn.to_radians().cos()
        } else {
            0.0
        };
        size + self.settings.padding_after(size) + extra
    }

    /// How a tick label hangs from its point.
    pub fn label_hang(&self) -> Hang {
        let rotate = self.turn();
        let (anchor, line) = if self.across() {
            let top = self.edge == FrameEdge::Top;
            if rotate.abs() >= 10.0 {
                // The end nearer the axis is the one the label hangs by.
                let anchor = if (rotate < 0.0) == top {
                    TextAnchor::Start
                } else {
                    TextAnchor::End
                };
                (anchor, LineAnchor::Middle)
            } else if top {
                (TextAnchor::Middle, LineAnchor::Bottom)
            } else {
                (TextAnchor::Middle, LineAnchor::Top)
            }
        } else {
            let line = if rotate > 60.0 {
                LineAnchor::Top
            } else if rotate < -60.0 {
                LineAnchor::Bottom
            } else {
                LineAnchor::Middle
            };
            let anchor = if rotate.abs() > 60.0 {
                TextAnchor::Middle
            } else if self.edge == FrameEdge::Left {
                TextAnchor::End
            } else {
                TextAnchor::Start
            };
            (anchor, line)
        };
        Hang {
            anchor,
            line,
            rotate,
        }
    }

    /// The end of the axis its title stands at.
    fn title_anchor(&self) -> LabelAnchor {
        self.settings.label_anchor.unwrap_or(LabelAnchor::Center)
    }

    /// Where the axis's title stands.
    pub fn title_pose(&self) -> TitlePose {
        let (frame, outer) = (self.frame, self.outer);
        let offset = self
            .settings
            .label_offset
            .unwrap_or(self.margin() - TITLE_EDGE);
        let out = self.at() + self.outward() * offset;
        let anchor = self.title_anchor();
        let (x, y, hang) = if self.across() {
            let (x, side) = match anchor {
                LabelAnchor::Left => (outer.x0 + TITLE_EDGE, TextAnchor::Start),
                LabelAnchor::Right => (outer.x1 - TITLE_EDGE, TextAnchor::End),
                _ => (f64::midpoint(frame.x0, frame.x1), TextAnchor::Middle),
            };
            let line = if self.edge == FrameEdge::Top {
                LineAnchor::Top
            } else {
                LineAnchor::Bottom
            };
            (x, out, (side, line, 0.0))
        } else {
            let left = self.edge == FrameEdge::Left;
            let side = if left {
                TextAnchor::Start
            } else {
                TextAnchor::End
            };
            match anchor {
                LabelAnchor::Top => (out, outer.y0 + TITLE_EDGE, (side, LineAnchor::Top, 0.0)),
                LabelAnchor::Bottom => {
                    (out, outer.y1 - TITLE_EDGE, (side, LineAnchor::Bottom, 0.0))
                }
                _ => {
                    let line = if left {
                        LineAnchor::Top
                    } else {
                        LineAnchor::Bottom
                    };
                    let middle = f64::midpoint(frame.y0, frame.y1);
                    (out, middle, (TextAnchor::Middle, line, -90.0))
                }
            }
        };
        TitlePose {
            x,
            y,
            hang: Hang {
                anchor: hang.0,
                line: hang.1,
                rotate: hang.2,
            },
        }
    }
}

/// `text` with the arrow its axis asks for. An axis that asks for `auto` points
/// the way its values grow, unless it is an axis of names or the title already
/// holds an arrow; one that writes no `labelArrow` keeps
/// its text as it is.
pub(crate) fn titled_with_arrow(
    text: &str,
    settings: &AxisSettings,
    scale: Option<&Scale>,
    edge: FrameEdge,
) -> String {
    let across = matches!(edge, FrameEdge::Top | FrameEdge::Bottom);
    let anchor = settings.label_anchor.unwrap_or(LabelAnchor::Center);
    let arrow = match settings.label_arrow {
        None | Some(LabelArrow::None) => return text.to_string(),
        Some(LabelArrow::Auto) => {
            let Some(scale) = scale.filter(|scale| !matches!(scale, Scale::Band { .. })) else {
                return text.to_string();
            };
            if text.contains(['←', '↑', '→', '↓']) {
                return text.to_string();
            }
            // Down the page is up in pixels, so a y axis grows as they fall.
            let falls = scale.range_start() > scale.range_end();
            if across || anchor == LabelAnchor::Center {
                if across == falls {
                    LabelArrow::Left
                } else {
                    LabelArrow::Right
                }
            } else if falls {
                LabelArrow::Up
            } else {
                LabelArrow::Down
            }
        }
        Some(written) => written,
    };
    let glyph = match arrow {
        LabelArrow::Left => "←",
        LabelArrow::Right => "→",
        LabelArrow::Up => "↑",
        _ => "↓",
    };
    let after =
        arrow == LabelArrow::Right || (arrow != LabelArrow::Left && edge == FrameEdge::Right);
    if after {
        format!("{text} {glyph}")
    } else {
        format!("{glyph} {text}")
    }
}

#[cfg(test)]
mod tests {
    use brightfield_spec::layout::{collect_plot_nodes, read_axes_settings};
    use brightfield_spec::{parse_spec, Format};
    use serde_json::Value;

    use super::*;
    use crate::scale::Tuning;

    fn reference() -> serde_json::Map<String, Value> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/plot_reference/axes.json"
        );
        let text = std::fs::read_to_string(path).expect("the reference is readable");
        serde_json::from_str(&text).expect("the reference is a map of cases")
    }

    fn near(what: &str, ours: &[f64], theirs: &[f64]) {
        assert_eq!(ours.len(), theirs.len(), "{what}: {ours:?} / {theirs:?}");
        for (a, b) in ours.iter().zip(theirs) {
            assert!(
                (a - b).abs() < 0.01,
                "{what}: {ours:?}, and Plot {theirs:?}"
            );
        }
    }

    fn numbers(value: &Value) -> Vec<f64> {
        value
            .as_array()
            .expect("a list of numbers")
            .iter()
            .map(|n| n.as_f64().expect("a number"))
            .collect()
    }

    fn hangs(what: &str, ours: Hang, theirs: &Value) {
        let anchor = match ours.anchor {
            TextAnchor::Start => "start",
            TextAnchor::Middle => "middle",
            TextAnchor::End => "end",
        };
        let line = match ours.line {
            LineAnchor::Top => "top",
            LineAnchor::Middle => "middle",
            LineAnchor::Bottom => "bottom",
        };
        assert_eq!(theirs["anchor"], anchor, "{what}");
        assert_eq!(theirs["line"], line, "{what}");
        near(what, &[ours.rotate], &[theirs["rotate"].as_f64().unwrap()]);
    }

    /// Every case of the reference, read from the attributes a chart file writes
    /// and placed whole: the line, each tick mark, each label and the title.
    #[test]
    fn an_axis_stands_where_observable_plot_stands_it() {
        let cases = reference();
        assert!(cases.len() > 30, "{} cases", cases.len());
        for (name, case) in &cases {
            let attributes: String = case["written"]
                .as_object()
                .expect("the settings written")
                .iter()
                .map(|(key, value)| format!("{key}: {value}\n"))
                .collect();
            let text = format!(
                "data: {{ t: {{ file: t.csv }} }}\nplot:\n- {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n{attributes}"
            );
            let parsed = parse_spec(&text, Format::Yaml).expect("the case parses");
            assert!(parsed.warnings.is_empty(), "{name}: {:?}", parsed.warnings);
            let plot = collect_plot_nodes(&parsed.spec)[0].1;
            let axes = read_axes_settings(plot, &parsed.spec.params);
            let across = case["written"].get("xAxis").is_some();
            let reversed = ["xReverse", "yReverse"]
                .iter()
                .any(|key| case["written"].get(key).is_some());
            let (settings, usual) = if across {
                (&axes.x, FrameEdge::Bottom)
            } else {
                (&axes.y, FrameEdge::Left)
            };
            // The frame `generate.mjs` draws every case in.
            let frame = Rect::new(40.0, 20.0, 280.0, 170.0);
            let (from, to) = if across { (40.0, 280.0) } else { (170.0, 20.0) };
            let (range_start, range_end) = if reversed { (to, from) } else { (from, to) };
            let scale = Scale::Linear {
                domain_min: 0.0,
                domain_max: 10.0,
                range_start,
                range_end,
                tuning: Tuning::PLAIN,
            };
            let places: Vec<AxisPlace<'_>> = settings
                .edges(usual)
                .into_iter()
                .map(|edge| AxisPlace {
                    edge,
                    frame,
                    outer: Rect::new(0.0, 0.0, 300.0, 200.0),
                    settings,
                    default_tick_size: 0.0,
                })
                .collect();
            let count = settings.tick_target(0.0).expect("a case writes its ticks");
            let ticks = crate::axis::compute_ticks(&scale, count);

            // Plot draws a line only where it is asked for one.
            if settings.line == Some(true) {
                let line = places[0].line();
                let drawn = numbers(&case["line"][0]);
                near(name, &[line.p0.x, line.p0.y, line.p1.x, line.p1.y], &drawn);
                assert!(places[0].draws_line(), "{name}");
            }
            let mut marks = Vec::new();
            let mut labels = Vec::new();
            for place in &places {
                let hang = place.label_hang();
                let out = place.at() + place.outward() * place.label_offset();
                for tick in &ticks {
                    let mark = place.tick(tick.position);
                    if place.tick_size() != 0.0 {
                        marks.push([mark.p0.x, mark.p0.y, mark.p1.x, mark.p1.y]);
                    }
                    let at = if across {
                        (tick.position, out)
                    } else {
                        (out, tick.position)
                    };
                    labels.push((tick.label.clone(), at, hang));
                }
            }
            // Plot writes a reversed axis's ticks from its high value down.
            if reversed {
                marks.reverse();
                labels.reverse();
            }
            let theirs = case["ticks"].as_array().expect("tick marks");
            assert_eq!(marks.len(), theirs.len(), "{name}: tick marks");
            for (ours, theirs) in marks.iter().zip(theirs) {
                near(name, ours, &numbers(theirs));
            }
            let theirs = case["labels"].as_array().expect("tick labels");
            assert_eq!(labels.len(), theirs.len(), "{name}: tick labels");
            for ((text, at, hang), theirs) in labels.iter().zip(theirs) {
                assert_eq!(theirs["text"], text.as_str(), "{name}");
                let point = [theirs["x"].as_f64().unwrap(), theirs["y"].as_f64().unwrap()];
                near(name, &[at.0, at.1], &point);
                hangs(name, *hang, theirs);
            }

            let title = &case["title"];
            let pose = places[0].title_pose();
            let point = [title["x"].as_f64().unwrap(), title["y"].as_f64().unwrap()];
            near(&format!("{name} title"), &[pose.x, pose.y], &point);
            hangs(&format!("{name} title"), pose.hang, title);
            // Plot adds an arrow where none is written, and Brightfield does not.
            let asked = AxisSettings {
                label_arrow: settings.label_arrow.or(Some(LabelArrow::Auto)),
                ..settings.clone()
            };
            let written = case["written"][if across { "xLabel" } else { "yLabel" }]
                .as_str()
                .expect("a label");
            assert_eq!(
                title["text"],
                titled_with_arrow(written, &asked, Some(&scale), places[0].edge),
                "{name}"
            );
        }
    }
}
