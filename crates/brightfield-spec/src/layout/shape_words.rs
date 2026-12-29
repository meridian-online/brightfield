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
}

impl StackOrder {
    /// Parse a Mosaic / Observable Plot stack order word or column name.
    #[must_use]
    pub fn from_wire(name: &str) -> Option<Self> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(match trimmed.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "value" | "x" | "y" => Self::Value,
            "sum" => Self::Sum,
            "appearance" => Self::Appearance,
            "inside-out" => Self::InsideOut,
            "z" => Self::Z,
            _ => Self::Column(trimmed.to_string()),
        })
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
