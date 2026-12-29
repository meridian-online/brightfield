//! The words a spec names a curve, a marker or a dot's symbol by. The shapes
//! themselves are drawn by `brightfield-render`.

/// A way of joining points, by the name a spec writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Curve {
    /// Straight segments; on a map, Plot follows a great circle.
    #[default]
    Auto,
    /// A cubic basis spline, which starts and ends on the end points.
    Basis,
    /// A closed basis spline.
    BasisClosed,
    /// A basis spline that may not touch the end points.
    BasisOpen,
    /// A basis spline straightened by the tension.
    Bundle,
    /// A Bézier curve with level ends.
    BumpX,
    /// A Bézier curve with upright ends.
    BumpY,
    /// A cardinal spline.
    Cardinal,
    /// A closed cardinal spline.
    CardinalClosed,
    /// A cardinal spline that leaves out the end segments.
    CardinalOpen,
    /// A Catmull-Rom spline.
    CatmullRom,
    /// A closed Catmull-Rom spline.
    CatmullRomClosed,
    /// A Catmull-Rom spline that leaves out the end segments.
    CatmullRomOpen,
    /// Straight segments.
    Linear,
    /// Straight segments, and one more back to the start.
    LinearClosed,
    /// A cubic spline that keeps y rising or falling where the points do.
    MonotoneX,
    /// A cubic spline that keeps x rising or falling where the points do.
    MonotoneY,
    /// A natural cubic spline.
    Natural,
    /// Steps that change halfway between two points.
    Step,
    /// Steps that change at the later point.
    StepAfter,
    /// Steps that change at the earlier point.
    StepBefore,
}

impl Curve {
    /// The curve a spec names, whatever its case, or `None` for any other word.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "basis" => Self::Basis,
            "basis-closed" => Self::BasisClosed,
            "basis-open" => Self::BasisOpen,
            "bundle" => Self::Bundle,
            "bump-x" => Self::BumpX,
            "bump-y" => Self::BumpY,
            "cardinal" => Self::Cardinal,
            "cardinal-closed" => Self::CardinalClosed,
            "cardinal-open" => Self::CardinalOpen,
            "catmull-rom" => Self::CatmullRom,
            "catmull-rom-closed" => Self::CatmullRomClosed,
            "catmull-rom-open" => Self::CatmullRomOpen,
            "linear" => Self::Linear,
            "linear-closed" => Self::LinearClosed,
            "monotone-x" => Self::MonotoneX,
            "monotone-y" => Self::MonotoneY,
            "natural" => Self::Natural,
            "step" => Self::Step,
            "step-after" => Self::StepAfter,
            "step-before" => Self::StepBefore,
            _ => return None,
        })
    }
}

/// A marker, by the name a spec writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Marker {
    /// An open arrowhead along the line.
    Arrow,
    /// The same, turned round at the line's start.
    ArrowReverse,
    /// A filled dot with no outline.
    Dot,
    /// A filled circle with an outline in the page's colour.
    CircleFill,
    /// A circle filled in the page's colour, outlined in the line's.
    CircleStroke,
    /// A short line across the line.
    Tick,
    /// A short level line.
    TickX,
    /// A short upright line.
    TickY,
}

impl Marker {
    /// The marker a spec names, whatever its case: `Some(None)` for `none`,
    /// and `None` for any other word.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Option<Self>> {
        Some(Some(match name.to_ascii_lowercase().as_str() {
            "none" => return Some(None),
            "arrow" => Self::Arrow,
            "arrow-reverse" => Self::ArrowReverse,
            "dot" => Self::Dot,
            "circle" | "circle-fill" => Self::CircleFill,
            "circle-stroke" => Self::CircleStroke,
            "tick" => Self::Tick,
            "tick-x" => Self::TickX,
            "tick-y" => Self::TickY,
            _ => return None,
        }))
    }
}

/// A dot's shape, by the name a spec writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Symbol {
    /// Three crossed lines.
    Asterisk,
    /// A circle.
    #[default]
    Circle,
    /// An upright cross with thick arms.
    Cross,
    /// A tall diamond.
    Diamond,
    /// A square on its corner.
    Diamond2,
    /// A hexagon with a corner at the top.
    Hexagon,
    /// Two crossed lines, upright.
    Plus,
    /// A square.
    Square,
    /// A square, a little smaller, which suits an outline.
    Square2,
    /// A five-pointed star.
    Star,
    /// Two crossed lines, slanted.
    Times,
    /// A triangle that points up.
    Triangle,
    /// A triangle that points up, a little smaller, which suits an outline.
    Triangle2,
    /// A Y with thick arms.
    Wye,
}

impl Symbol {
    /// The shapes filled dots are told apart by, in Plot's order.
    pub const FILLED: [Self; 7] = [
        Self::Circle,
        Self::Cross,
        Self::Diamond,
        Self::Square,
        Self::Star,
        Self::Triangle,
        Self::Wye,
    ];

    /// The shapes outlined dots are told apart by, in Plot's order.
    pub const OUTLINED: [Self; 7] = [
        Self::Circle,
        Self::Plus,
        Self::Times,
        Self::Triangle2,
        Self::Asterisk,
        Self::Square2,
        Self::Diamond2,
    ];

    /// The symbol a spec names, whatever its case, or `None` for any other word.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "asterisk" => Self::Asterisk,
            "circle" => Self::Circle,
            "cross" => Self::Cross,
            "diamond" => Self::Diamond,
            "diamond2" => Self::Diamond2,
            "hexagon" => Self::Hexagon,
            "plus" => Self::Plus,
            "square" => Self::Square,
            "square2" => Self::Square2,
            "star" => Self::Star,
            "times" => Self::Times,
            "triangle" => Self::Triangle,
            "triangle2" => Self::Triangle2,
            "wye" => Self::Wye,
            _ => return None,
        })
    }

    /// Whether the symbol is made of lines, so that a fill draws nothing.
    #[must_use]
    pub fn is_lines(self) -> bool {
        matches!(self, Self::Asterisk | Self::Plus | Self::Times)
    }
}

/// Which side of the plot frame a `frame` mark draws when `anchor:` is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameEdge {
    /// The top edge of the plot frame.
    Top,
    /// The right edge of the plot frame.
    Right,
    /// The bottom edge of the plot frame.
    Bottom,
    /// The left edge of the plot frame.
    Left,
}

impl FrameEdge {
    /// Parse a Mosaic / Observable Plot `frame` `anchor` word.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "top" => Self::Top,
            "right" => Self::Right,
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Right => "right",
            Self::Bottom => "bottom",
            Self::Left => "left",
        }
    }
}

/// Which way an `arrow` mark's bend turns (`sweep:` option).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ArrowSweep {
    /// Clockwise for a positive bend, whichever way the arrow points.
    #[default]
    Bend,
    /// Counter-clockwise for a positive bend.
    Against,
    /// No bend (numeric sweep equal to 0).
    Never,
    /// Clockwise for an arrow pointing left, counter-clockwise for right (`+x`).
    PlusX,
    /// Clockwise for an arrow pointing right (`-x`).
    MinusX,
    /// Clockwise for an arrow pointing up the screen (`+y`).
    PlusY,
    /// Clockwise for an arrow pointing down the screen (`-y`).
    MinusY,
}

impl ArrowSweep {
    /// Parse a Mosaic / Observable Plot `sweep` word (`+x`, `-x`, `+y`, `-y`).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "+x" => Self::PlusX,
            "-x" => Self::MinusX,
            "+y" => Self::PlusY,
            "-y" => Self::MinusY,
            _ => return None,
        })
    }

    /// Resolve a numeric `sweep` value, of which only the sign counts.
    #[must_use]
    pub fn from_number(value: f64) -> Self {
        if value > 0.0 {
            Self::Bend
        } else if value < 0.0 {
            Self::Against
        } else {
            Self::Never
        }
    }
}

/// How a mark's stacked series are offset along the value axis (`offset:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum MarkStackOffset {
    /// Stack from zero without rescaling.
    #[default]
    None,
    /// Rescale each stack to fill `[0, 1]`.
    Normalize,
    /// Centre each stack around its midpoint and shift the lowest edge to zero.
    Center,
    /// Shift stacks to minimise slope wiggle and shift the lowest edge to zero.
    Wiggle,
}

impl MarkStackOffset {
    /// Parse a Mosaic / Observable Plot stack offset word (`none`, `normalize`,
    /// `center`, `wiggle`), matching case-insensitively.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "normalize" => Self::Normalize,
            "center" => Self::Center,
            "wiggle" => Self::Wiggle,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Normalize => "normalize",
            Self::Center => "center",
            Self::Wiggle => "wiggle",
        }
    }
}

/// How stacked series are ordered within each stack (`order:`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub enum StackOrder {
    /// Keep input / default order.
    #[default]
    None,
    /// Order by each segment's value.
    Value,
    /// Order by each series' total sum across the plot.
    Sum,
    /// Order by the position where each series reaches its maximum value.
    Appearance,
    /// Place the earliest-peaking series on the inside (for streamgraphs).
    InsideOut,
    /// Order by the series key (`z`, or the grouping colour channel).
    Z,
    /// Order by an explicit column name.
    Column(String),
    /// Descending variant of another stack order (`-value`, `-sum`,
    /// `-appearance`, `-inside-out`, `-z`, or `-<column>`).
    Descending(Box<Self>),
}

impl StackOrder {
    /// Parse a Mosaic / Observable Plot stack order word or column name,
    /// stripping an optional leading `-` to mark descending order.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (descending, base) = match trimmed.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest),
            Some(_) => return None,
            None => (false, trimmed),
        };
        let inner = match base.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "value" | "x" | "y" => Self::Value,
            "sum" => Self::Sum,
            "appearance" => Self::Appearance,
            "inside-out" => Self::InsideOut,
            "z" => Self::Z,
            _ => Self::Column(base.to_string()),
        };
        Some(if descending && inner != Self::None {
            Self::Descending(Box::new(inner))
        } else {
            inner
        })
    }

    /// Unwrap any [`Self::Descending`] wrapper, returning `(base_order, is_descending)`.
    #[must_use]
    pub fn unwrap_direction(&self) -> (&Self, bool) {
        let mut current = self;
        let mut descending = false;
        while let Self::Descending(inner) = current {
            current = inner;
            descending = !descending;
        }
        (current, descending)
    }

    /// The unprefixed column name when this order sorts by an explicit column,
    /// whether ascending (`col`) or descending (`-col`).
    #[must_use]
    pub fn column(&self) -> Option<&str> {
        match self.unwrap_direction().0 {
            Self::Column(col) => Some(col.as_str()),
            _ => None,
        }
    }

    /// Whether this order depends on whole-panel statistics (`sum`,
    /// `appearance`, `inside-out`, ascending or descending).
    #[must_use]
    pub fn is_whole_panel(&self) -> bool {
        matches!(
            self.unwrap_direction().0,
            Self::Sum | Self::Appearance | Self::InsideOut
        )
    }
}

/// A named calendar interval unit understood by `interval:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeIntervalUnit {
    /// Seconds.
    Second,
    /// Minutes.
    Minute,
    /// Hours.
    Hour,
    /// Days.
    Day,
    /// Weeks (starting Sunday).
    Week,
    /// Calendar months.
    Month,
    /// Calendar quarters.
    Quarter,
    /// Calendar years.
    Year,
}

impl TimeIntervalUnit {
    /// Parse a time interval unit name (singular or plural, case-insensitive).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        let lower = name.trim().to_ascii_lowercase();
        let bare = lower.strip_prefix("utc-").unwrap_or(&lower);
        Some(match bare {
            "second" | "seconds" => Self::Second,
            "minute" | "minutes" => Self::Minute,
            "hour" | "hours" => Self::Hour,
            "day" | "days" => Self::Day,
            "week" | "weeks" => Self::Week,
            "month" | "months" => Self::Month,
            "quarter" | "quarters" => Self::Quarter,
            "year" | "years" => Self::Year,
            _ => return None,
        })
    }
}

/// A positional interval step (`interval:`): either a positive numeric step or
/// a calendar interval (with optional positive multiplier, e.g. `"3 months"`).
#[derive(Debug, Clone, PartialEq)]
pub enum Interval {
    /// Snap numeric values to integer multiples of this positive step.
    Number(f64),
    /// Snap dates/timestamps to multiples of this calendar interval.
    Time {
        /// Calendar unit.
        unit: TimeIntervalUnit,
        /// Positive multiplier (1 for `"month"`, 3 for `"3 months"`).
        count: u32,
    },
}

impl Interval {
    /// Parse a time-interval string such as `"day"` or `"3 months"`.
    #[must_use]
    pub fn from_time_wire(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        if let Some(unit) = TimeIntervalUnit::from_wire(trimmed) {
            return Some(Self::Time { unit, count: 1 });
        }
        let (count_str, unit_str) = trimmed.split_once(char::is_whitespace)?;
        let count: u32 = count_str.parse().ok()?;
        if count == 0 {
            return None;
        }
        let unit = TimeIntervalUnit::from_wire(unit_str.trim())?;
        Some(Self::Time { unit, count })
    }
}

/// Row-ordering specification (`sort:`) for `area`, `areaX`, `areaY`, `line`,
/// `lineX`, and `lineY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SortSpec {
    /// `sort: null`: preserve input row order without re-sorting.
    None,
    /// Sort rows within each series by a named column.
    Column {
        /// Column name in the batch.
        name: String,
        /// Descending order when `true` (leading `-` in the spec).
        descending: bool,
    },
    /// Sort rows within each series by a mark channel (`{ channel: "-x" }`).
    Channel {
        /// Channel wire name (`x`, `y`, `x1`, `x2`, `y1`, `y2`, `fill`, `stroke`, etc.).
        channel: String,
        /// Descending order when `true`.
        descending: bool,
    },
}

/// Vertical anchor of a single- or multi-line text block (`lineAnchor:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineAnchor {
    /// Anchor sits at the top edge of the text block.
    Top,
    /// Anchor sits at the vertical centre of the text block.
    Middle,
    /// Anchor sits at the baseline of the last line.
    Bottom,
}

impl LineAnchor {
    /// Parse a `lineAnchor` word (`top`, `middle`, `bottom`), case-insensitively.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "top" => Self::Top,
            "middle" => Self::Middle,
            "bottom" => Self::Bottom,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Middle => "middle",
            Self::Bottom => "bottom",
        }
    }
}

/// Horizontal alignment of a text label (`textAnchor:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextAnchorWord {
    /// Left edge of the text sits at the anchor x.
    Start,
    /// Horizontal centre of the text sits at the anchor x.
    Middle,
    /// Right edge of the text sits at the anchor x.
    End,
}

impl TextAnchorWord {
    /// Parse a `textAnchor` word (`start`, `middle`, `end`), case-insensitively.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "start" => Self::Start,
            "middle" => Self::Middle,
            "end" => Self::End,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Middle => "middle",
            Self::End => "end",
        }
    }
}

/// How text exceeding `lineWidth` is truncated (`textOverflow:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextOverflow {
    /// Clip from the start (left).
    ClipStart,
    /// Clip from the end (right).
    ClipEnd,
    /// Truncate from the start and prepend an ellipsis (`…`).
    EllipsisStart,
    /// Truncate from the middle and insert an ellipsis (`…`).
    EllipsisMiddle,
    /// Truncate from the end and append an ellipsis (`…`).
    EllipsisEnd,
}

impl TextOverflow {
    /// Parse a `textOverflow` word (`clip`, `ellipsis`, `clip-start`,
    /// `clip-end`, `ellipsis-start`, `ellipsis-middle`, `ellipsis-end`).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "clip" | "clip-end" => Self::ClipEnd,
            "clip-start" => Self::ClipStart,
            "ellipsis" | "ellipsis-end" => Self::EllipsisEnd,
            "ellipsis-start" => Self::EllipsisStart,
            "ellipsis-middle" => Self::EllipsisMiddle,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::ClipStart => "clip-start",
            Self::ClipEnd => "clip-end",
            Self::EllipsisStart => "ellipsis-start",
            Self::EllipsisMiddle => "ellipsis-middle",
            Self::EllipsisEnd => "ellipsis-end",
        }
    }
}

/// Font weight mapped onto the bundled typeface weights (`fontWeight:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FontWeight {
    /// Regular weight (400).
    #[default]
    Normal,
    /// Medium weight (500).
    Medium,
    /// Semi-bold weight (600).
    SemiBold,
    /// Bold weight (700).
    Bold,
}

impl FontWeight {
    /// Parse a CSS `fontWeight` keyword (`normal`, `lighter`, `medium`,
    /// `semibold`, `bold`, `bolder`) or numeric string (`"100"` to `"900"`).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        let lower = name.trim().to_ascii_lowercase();
        match lower.as_str() {
            "normal" | "regular" | "lighter" => Some(Self::Normal),
            "medium" => Some(Self::Medium),
            "semibold" | "semi-bold" | "demibold" => Some(Self::SemiBold),
            "bold" | "bolder" => Some(Self::Bold),
            other => other.parse::<f64>().ok().and_then(Self::from_number),
        }
    }

    /// Map a numeric CSS font weight in `1..=1000` to the closest bundled weight.
    #[must_use]
    pub fn from_number(weight: f64) -> Option<Self> {
        if !weight.is_finite() || !(1.0..=1000.0).contains(&weight) {
            return None;
        }
        Some(if weight < 450.0 {
            Self::Normal
        } else if weight < 550.0 {
            Self::Medium
        } else if weight < 650.0 {
            Self::SemiBold
        } else {
            Self::Bold
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Medium => "medium",
            Self::SemiBold => "semibold",
            Self::Bold => "bold",
        }
    }
}

/// Font slant (`fontStyle:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FontStyle {
    /// Upright glyphs.
    #[default]
    Normal,
    /// Italic slant.
    Italic,
    /// Oblique slant.
    Oblique,
}

impl FontStyle {
    /// Parse a CSS `fontStyle` keyword (`normal`, `italic`, `oblique`).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "normal" => Self::Normal,
            "italic" => Self::Italic,
            "oblique" => Self::Oblique,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Italic => "italic",
            Self::Oblique => "oblique",
        }
    }
}

/// A dot's `symbol:` option: either a fixed built-in shape or a column name
/// mapped through the plot's symbol scale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolOrColumn {
    /// A constant built-in shape name (`star`, `triangle`, ...).
    Constant(Symbol),
    /// A column whose distinct values map through the symbol scale.
    Column(String),
}

impl SymbolOrColumn {
    /// Parse a `symbol` spec value: known symbol keywords become
    /// [`Self::Constant`], any other non-empty string becomes [`Self::Column`].
    #[must_use]
    pub fn read(value: &crate::ast::SpecValue) -> Option<Self> {
        match value {
            crate::ast::SpecValue::String(name) => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return None;
                }
                Some(match Symbol::from_wire(trimmed) {
                    Some(symbol) => Self::Constant(symbol),
                    None => Self::Column(name.clone()),
                })
            }
            _ => None,
        }
    }

    /// The constant symbol, when written as a shape name.
    #[must_use]
    pub const fn constant(&self) -> Option<Symbol> {
        match self {
            Self::Constant(symbol) => Some(*symbol),
            Self::Column(_) => None,
        }
    }

    /// The column name, when mapped from data.
    #[must_use]
    pub fn column(&self) -> Option<&str> {
        match self {
            Self::Constant(_) => None,
            Self::Column(name) => Some(name.as_str()),
        }
    }
}

/// Row-picking mode for mark-level `select:` (`first`, `last`, `minX`, `maxX`,
/// `minY`, `maxY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowSelect {
    /// Keep the first row in each group.
    First,
    /// Keep the last row in each group.
    Last,
    /// Keep the row with the smallest `x` value in each group.
    MinX,
    /// Keep the row with the largest `x` value in each group.
    MaxX,
    /// Keep the row with the smallest `y` value in each group.
    MinY,
    /// Keep the row with the largest `y` value in each group.
    MaxY,
}

impl RowSelect {
    /// Parse a Mosaic / Observable Plot row-picking `select` word. Returns
    /// `None` for interactive or unsupported modes (such as `nearestX`).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "first" => Self::First,
            "last" => Self::Last,
            "minx" => Self::MinX,
            "maxx" => Self::MaxX,
            "miny" => Self::MinY,
            "maxy" => Self::MaxY,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Last => "last",
            Self::MinX => "minX",
            Self::MaxX => "maxX",
            Self::MinY => "minY",
            Self::MaxY => "maxY",
        }
    }
}

/// Where an axis mark places its label relative to the plot frame
/// (`labelAnchor:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelAnchor {
    /// Top end of a vertical axis.
    Top,
    /// Bottom end of a vertical axis.
    Bottom,
    /// Left end of a horizontal axis.
    Left,
    /// Right end of a horizontal axis.
    Right,
    /// Centred along the axis.
    Center,
}

impl LabelAnchor {
    /// Parse a `labelAnchor` word (`top`, `bottom`, `left`, `right`, `center`).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "top" => Self::Top,
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "right" => Self::Right,
            "center" | "centre" => Self::Center,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
            Self::Center => "center",
        }
    }
}

/// Directional arrow appended to an axis mark's label (`labelArrow:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelArrow {
    /// Pick an arrow from the axis orientation and direction for continuous scales.
    Auto,
    /// Upward arrow (`↑`).
    Up,
    /// Rightward arrow (`→`).
    Right,
    /// Downward arrow (`↓`).
    Down,
    /// Leftward arrow (`←`).
    Left,
    /// Suppress any directional arrow.
    None,
}

impl LabelArrow {
    /// Parse a `labelArrow` word (`auto`, `up`, `right`, `down`, `left`, `none`).
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "up" => Self::Up,
            "right" => Self::Right,
            "down" => Self::Down,
            "left" => Self::Left,
            "none" => Self::None,
            _ => return None,
        })
    }

    /// Canonical wire name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Up => "up",
            Self::Right => "right",
            Self::Down => "down",
            Self::Left => "left",
            Self::None => "none",
        }
    }
}
