//! What a mark's `title`, `tip` and `channels` ask the readout under the
//! pointer to say, and which marks read them.
//!
//! The SQL, which has to return the columns they name, and the window, which
//! shows them, both ask here.

use indexmap::IndexMap;

use crate::analysis::Along;
use crate::ast::{Mark, ParamNode, SpecValue, ValueOrParamRef};
use crate::transform::channel_output;
use crate::vocab::MarkKind;

use super::axis::{read_tick_format, AxisFormat, TickFormatReading};

/// The options that say what a mark reads out under the pointer.
pub const READOUT_OPTION_KEYS: &[&str] = &["title", "tip", "channels"];

/// How far from the pointer a tip finds a row, in pixels, where the file does
/// not say.
pub const TIP_RADIUS: f64 = 40.0;

/// The keys of a `tip:` map that are read.
pub(crate) const TIP_KEYS: &[&str] = &["pointer", "maxRadius", "format"];

/// What a mark's `tip` asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkTip {
    /// The axis the nearest row is looked for along.
    pub along: Along,
    /// How far away it may be, in pixels.
    pub max_radius: f64,
    /// What `format` says of each channel it names, in the order it names them.
    pub format: Vec<(String, TipFormat)>,
}

/// What a tip's `format` says of one channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TipFormat {
    /// `false` or `null`: it is left out.
    Hidden,
    /// `true`: it is shown as it would be.
    Shown,
    /// It is printed in this format.
    As(AxisFormat),
}

/// What a mark's `title`, `tip` and `channels` say.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MarkReadout {
    /// The column `title` is read from, or for a `frame`, which has no rows, its
    /// text.
    pub title: Option<String>,
    /// The tip, when the mark asks for one.
    pub tip: Option<MarkTip>,
    /// Whether the mark says it has no tip.
    pub silent: bool,
    /// Each extra channel's name and its column.
    pub channels: Vec<(String, String)>,
}

impl MarkReadout {
    /// What `mark` says, a `title` or a `tip` given as a `$param` read through its
    /// value in `params`.
    #[must_use]
    pub fn of(mark: &Mark, params: &IndexMap<String, ParamNode>) -> Self {
        let reads = |key: &str| mark_kind_reads_out(mark.kind, key);
        let value = |key: &str| match mark.options.get(key).filter(|_| reads(key))? {
            ValueOrParamRef::Value(value) => Some(value),
            ValueOrParamRef::Param(param) => match params.get(&param.0)? {
                ParamNode::Value(value) => Some(value),
                _ => None,
            },
        };
        let title = match value("title") {
            Some(SpecValue::String(name)) => Some(name.clone()),
            Some(SpecValue::Transform(_)) => channel_output(mark, "title").map(|out| out.column),
            _ => None,
        };
        let tip = value("tip");
        Self {
            title: title.filter(|title| !title.is_empty()),
            tip: tip.and_then(|tip| read_tip(mark, tip)),
            silent: matches!(tip, Some(SpecValue::Bool(false) | SpecValue::Null)),
            // Mosaic's format takes a map written on the mark. The parser names
            // one a param holds.
            channels: match mark.options.get("channels").filter(|_| reads("channels")) {
                Some(ValueOrParamRef::Value(SpecValue::Object(map))) => named_columns(map),
                _ => Vec::new(),
            },
        }
    }

    /// Whether the mark asks the readout to say anything.
    #[must_use]
    pub fn speaks(&self) -> bool {
        self.title.is_some() || self.tip.is_some()
    }
}

/// The entries of a `channels:` map that name a column.
fn named_columns(map: &IndexMap<String, SpecValue>) -> Vec<(String, String)> {
    map.iter()
        .filter_map(|(label, value)| match value {
            SpecValue::String(column) if !label.is_empty() && !column.is_empty() => {
                Some((label.clone(), column.clone()))
            }
            _ => None,
        })
        .collect()
}

fn along(word: &str) -> Option<Along> {
    match word {
        "x" => Some(Along::X),
        "y" => Some(Along::Y),
        "xy" => Some(Along::Both),
        _ => None,
    }
}

/// The axis `tip: true` looks along, as Observable Plot has it: across the bars
/// of a stack and along the axis a rule crosses, and both ways for the rest.
fn own_axis(mark: &Mark) -> Along {
    let spans =
        |low: &str, high: &str| mark.options.contains_key(low) || mark.options.contains_key(high);
    match mark.kind {
        MarkKind::RuleX | MarkKind::GridX => Along::X,
        MarkKind::RuleY | MarkKind::GridY => Along::Y,
        MarkKind::BarY | MarkKind::AreaY | MarkKind::RectY if !spans("y1", "y2") => Along::X,
        MarkKind::BarX | MarkKind::AreaX | MarkKind::RectX if !spans("x1", "x2") => Along::Y,
        _ => Along::Both,
    }
}

fn read_tip(mark: &Mark, tip: &SpecValue) -> Option<MarkTip> {
    let plain = |along| MarkTip {
        along,
        max_radius: TIP_RADIUS,
        format: Vec::new(),
    };
    match tip {
        SpecValue::Bool(true) => Some(plain(own_axis(mark))),
        SpecValue::String(word) => Some(plain(along(word)?)),
        SpecValue::Object(map) => {
            let mut read = plain(match map.get("pointer") {
                Some(SpecValue::String(word)) => along(word).unwrap_or_else(|| own_axis(mark)),
                _ => own_axis(mark),
            });
            match map.get("maxRadius") {
                Some(SpecValue::Integer(n)) if *n >= 0 => read.max_radius = *n as f64,
                Some(SpecValue::Float(n)) if *n >= 0.0 => read.max_radius = *n,
                _ => {}
            }
            if let Some(SpecValue::Object(format)) = map.get("format") {
                read.format = format
                    .iter()
                    .filter_map(|(name, value)| Some((name.clone(), read_format(value)?)))
                    .collect();
            }
            Some(read)
        }
        _ => None,
    }
}

fn read_format(value: &SpecValue) -> Option<TipFormat> {
    match value {
        SpecValue::Bool(false) | SpecValue::Null => Some(TipFormat::Hidden),
        SpecValue::Bool(true) => Some(TipFormat::Shown),
        SpecValue::String(_) => match read_tick_format(value) {
            TickFormatReading::Format(format) => Some(TipFormat::As(format)),
            _ => None,
        },
        _ => None,
    }
}

/// The parts of a mark's `tip` map that are not read, as `tip.anchor` and
/// `tip.format.x`. A `tip` of another shape that is not read is named whole.
pub(crate) fn unread_tip_parts(tip: &SpecValue) -> Vec<String> {
    let map = match tip {
        SpecValue::Object(map) => map,
        SpecValue::Bool(_) | SpecValue::Null => return Vec::new(),
        SpecValue::String(word) if along(word).is_some() => return Vec::new(),
        _ => return vec!["tip".to_string()],
    };
    let mut unread = Vec::new();
    for (key, value) in map {
        let read = match key.as_str() {
            "pointer" => matches!(value, SpecValue::String(word) if along(word).is_some()),
            "maxRadius" => match value {
                SpecValue::Integer(n) => *n >= 0,
                SpecValue::Float(n) => *n >= 0.0,
                _ => false,
            },
            "format" => match value {
                SpecValue::Object(format) => {
                    unread.extend(
                        format
                            .iter()
                            .filter(|(_, value)| read_format(value).is_none())
                            .map(|(name, _)| format!("tip.format.{name}")),
                    );
                    true
                }
                _ => false,
            },
            _ => TIP_KEYS.contains(&key.as_str()),
        };
        if !read {
            unread.push(format!("tip.{key}"));
        }
    }
    unread
}

/// Whether a mark of `kind` reads the readout option `key`.
#[must_use]
pub fn mark_kind_reads_out(kind: MarkKind, key: &str) -> bool {
    // A mark drawn from groups of its own returns none of the extra columns, and
    // a frame has no rows for one to be a column of.
    let no_extra = matches!(
        kind,
        MarkKind::Density
            | MarkKind::DensityX
            | MarkKind::DensityY
            | MarkKind::Contour
            | MarkKind::RegressionX
            | MarkKind::RegressionY
            | MarkKind::Frame
    );
    READOUT_OPTION_KEYS.contains(&key)
        && !(no_extra && key == "channels")
        && (no_extra
            || matches!(
                kind,
                MarkKind::Area
                    | MarkKind::AreaX
                    | MarkKind::AreaY
                    | MarkKind::Arrow
                    | MarkKind::AxisFx
                    | MarkKind::AxisFy
                    | MarkKind::AxisX
                    | MarkKind::AxisY
                    | MarkKind::BarX
                    | MarkKind::BarY
                    | MarkKind::Cell
                    | MarkKind::CellX
                    | MarkKind::CellY
                    | MarkKind::Circle
                    | MarkKind::Dot
                    | MarkKind::DotX
                    | MarkKind::DotY
                    | MarkKind::ErrorbarX
                    | MarkKind::ErrorbarY
                    | MarkKind::Geo
                    | MarkKind::GridFx
                    | MarkKind::GridFy
                    | MarkKind::GridX
                    | MarkKind::GridY
                    | MarkKind::Hexbin
                    | MarkKind::Line
                    | MarkKind::LineX
                    | MarkKind::LineY
                    | MarkKind::Link
                    | MarkKind::Rect
                    | MarkKind::RectX
                    | MarkKind::RectY
                    | MarkKind::RuleX
                    | MarkKind::RuleY
                    | MarkKind::Text
                    | MarkKind::TextX
                    | MarkKind::TextY
                    | MarkKind::TickX
                    | MarkKind::TickY
            ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Component;
    use crate::{parse_spec, Format, ParseWarning};

    fn read(mark: &str, options: &str) -> (MarkReadout, Vec<String>) {
        let text = format!(
            "params: {{ who: name, extra: {{ Name: who }} }}\nplot:\n  - mark: {mark}\n    data: {{ from: t }}\n    x: a\n    y: b\n    {options}\n"
        );
        let out = parse_spec(&text, Format::Yaml).expect("the spec parses");
        let Some(Component::Plot(plot)) = &out.spec.root else {
            panic!("one plot");
        };
        let Component::Mark(mark) = &plot.items[0] else {
            panic!("one mark");
        };
        let said = out
            .warnings
            .iter()
            .filter_map(|warning| match warning {
                ParseWarning::UnconsumedMarkOption { key, .. } => Some(key.clone()),
                _ => None,
            })
            .collect();
        (MarkReadout::of(mark, &out.spec.params), said)
    }

    #[test]
    fn a_tip_looks_along_the_axis_the_mark_or_its_file_names() {
        let along = |mark, options| read(mark, options).0.tip.map(|tip| tip.along);
        assert_eq!(along("dot", "tip: true"), Some(Along::Both));
        assert_eq!(along("barY", "tip: true"), Some(Along::X));
        assert_eq!(along("barX", "tip: true"), Some(Along::Y));
        assert_eq!(along("ruleX", "tip: true"), Some(Along::X));
        assert_eq!(along("barY", "tip: 'xy'"), Some(Along::Both));
        assert_eq!(along("dot", "tip: { pointer: y }"), Some(Along::Y));
        assert_eq!(along("dot", "tip: false"), None);
        assert!(read("dot", "tip: false").0.silent);
        assert!(!read("dot", "tip: true").0.silent);
    }

    /// A part that makes no sense is named, and the tip goes on without it.
    #[test]
    fn a_tip_goes_on_without_a_radius_or_a_pointer_it_cannot_use() {
        let (read, said) = read("barY", "tip: { maxRadius: -4, pointer: sideways }");
        let tip = read.tip.expect("a tip");
        assert!((tip.max_radius - TIP_RADIUS).abs() < f64::EPSILON);
        assert_eq!(tip.along, Along::X, "the mark's own axis");
        assert_eq!(said, ["tip.maxRadius", "tip.pointer"]);
    }

    #[test]
    fn a_title_is_a_column_a_value_or_what_a_param_holds() {
        let title = |options| read("dot", options).0.title;
        assert_eq!(title("title: name").as_deref(), Some("name"));
        assert_eq!(title("title: $who").as_deref(), Some("name"));
        assert_eq!(
            title("title: { sql: \"name || '!'\" }").as_deref(),
            Some("__bf_ch_title")
        );
        assert_eq!(title("title: null"), None);
    }

    #[test]
    fn channels_are_a_map_on_the_mark_and_a_params_is_named() {
        let (written, said) = read("dot", "channels: { Name: who }");
        assert_eq!(written.channels, [("Name".to_string(), "who".to_string())]);
        assert!(said.is_empty(), "{said:?}");
        let (held, said) = read("dot", "channels: $extra");
        assert!(held.channels.is_empty(), "{:?}", held.channels);
        assert_eq!(said, ["channels"]);
    }

    #[test]
    fn a_part_of_a_tip_that_is_not_read_is_named() {
        let (read, said) = read(
            "dot",
            "tip: { maxRadius: 12, anchor: top, format: { a: false, b: '.2f', c: [1] } }",
        );
        let tip = read.tip.expect("a tip");
        assert!((tip.max_radius - 12.0).abs() < f64::EPSILON);
        assert_eq!(tip.format[0], ("a".to_string(), TipFormat::Hidden));
        assert!(matches!(tip.format[1].1, TipFormat::As(_)));
        assert_eq!(said, ["tip.anchor", "tip.format.c"]);
        assert_eq!(super::tests::read("dot", "tip: sideways").1, ["tip"]);
    }
}
