//! SQL expressions and Mosaic's transforms, as a channel holds them.
//!
//! A mark channel may be computed: `y: { sql: "v + $k" }`, `y: { median: v }`,
//! `y: { avg: v, orderby: day, rows: [6, 0] }`, `x: { dateMonth: date }`. The
//! parser lifts such a map to a [`ComputedChannel`], which keeps the map as
//! written beside the typed [`ChannelExpr`] read from it. The names, argument
//! counts and SQL follow Mosaic's (`packages/vgplot/spec/src/spec/Transform.ts`
//! and `packages/mosaic/sql/src/functions` in uwdata/mosaic).
//!
//! # Params in the SQL
//!
//! [`ChannelExpr::to_sql`] writes a param as a placeholder, which emission
//! replaces with the param's value:
//!
//! - `$name`: the value, as a literal;
//! - `$$name`: the value, as a quoted column name;
//! - `$#name`: a pair of values, as the bounds of a window frame.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::ast::{AggregateFunc, Mark, ParamRef, SpecValue, ValueOrParamRef};
use crate::expr::tokenise;
use crate::vocab::{is_colour_literal, is_picture_address, MarkKind};
use indexmap::IndexMap;

/// A channel computed from the mark's source.
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedChannel {
    /// What the channel computes.
    pub expr: ChannelExpr,
    /// The map the spec wrote, so it serialises as it was read.
    pub written: SpecValue,
}

impl ComputedChannel {
    /// The words a person is shown for this channel: the `label:` the spec
    /// wrote, or the expression's own text, or the transform and what it is of.
    #[must_use]
    pub fn label(&self) -> String {
        self.expr.label()
    }

    /// Build a `{ sql: ..., label: ... }` computed channel for a plain SQL
    /// expression with no `$param` references (such as a struct field access
    /// `"category"."name"`).
    #[must_use]
    pub fn sql_expr(text: impl Into<String>, label: Option<&str>) -> Self {
        let text = text.into();
        let mut map = IndexMap::new();
        map.insert("sql".to_string(), SpecValue::String(text.clone()));
        if let Some(label) = label {
            map.insert("label".to_string(), SpecValue::String(label.to_string()));
        }
        Self {
            expr: ChannelExpr::Sql(SqlText {
                text,
                label: label.map(str::to_string),
                params: Vec::new(),
            }),
            written: SpecValue::Object(map),
        }
    }

    /// Build a `{ sql: '"category"."name"', label: 'category.name' }` computed
    /// channel for a struct leaf field path.
    #[must_use]
    pub fn struct_field(path: &[String], display_name: &str) -> Self {
        let sql = path
            .iter()
            .map(|part| quoted(part))
            .collect::<Vec<_>>()
            .join(".");
        Self::sql_expr(sql, Some(display_name))
    }

    /// Build an aggregate computed channel over a SQL expression with no
    /// `$param` references, e.g. `{ avg: { sql: '"category"."margin"', label: 'category.margin' } }`.
    #[must_use]
    pub fn aggregate_struct_field(
        func: AggregateFunc,
        path: &[String],
        display_name: &str,
    ) -> Self {
        let inner = Self::struct_field(path, display_name);
        let transform_name = match func {
            AggregateFunc::Count => TransformName::Count,
            AggregateFunc::Sum => TransformName::Sum,
            AggregateFunc::Avg => TransformName::Avg,
            AggregateFunc::Min => TransformName::Min,
            AggregateFunc::Max => TransformName::Max,
        };
        let mut outer = IndexMap::new();
        outer.insert(func.wire_name().to_string(), inner.written);
        Self {
            expr: ChannelExpr::Call(TransformCall {
                name: transform_name,
                args: vec![inner.expr],
                distinct: false,
                partition_by: Vec::new(),
                order_by: Vec::new(),
                frame: None,
                bin: BinOptions::default(),
            }),
            written: SpecValue::Object(outer),
        }
    }

    /// When this computed channel is a plain struct field access
    /// (`{ sql: '"category"."name"', ... }`) with no params, return its
    /// identifier path segments and display label (`label:` if present, else
    /// segments joined with `.`).
    #[must_use]
    pub fn as_struct_field(&self) -> Option<(Vec<String>, String)> {
        let ChannelExpr::Sql(sql) = &self.expr else {
            return None;
        };
        if !sql.params.is_empty() {
            return None;
        }
        let path = parse_struct_sql_path(&sql.text)?;
        let label = sql.label.clone().unwrap_or_else(|| path.join("."));
        Some((path, label))
    }

    /// When this computed channel is a plain summary (`avg`, `sum`, `min`,
    /// `max`, `count`) over a struct field access with no window/distinct
    /// modifiers, return `(func, path, display_label)`.
    #[must_use]
    pub fn as_aggregate_struct_field(&self) -> Option<(AggregateFunc, Vec<String>, String)> {
        let ChannelExpr::Call(call) = &self.expr else {
            return None;
        };
        if call.distinct
            || !call.partition_by.is_empty()
            || !call.order_by.is_empty()
            || call.frame.is_some()
            || call.args.len() != 1
        {
            return None;
        }
        let func = match call.name {
            TransformName::Count => AggregateFunc::Count,
            TransformName::Sum => AggregateFunc::Sum,
            TransformName::Avg => AggregateFunc::Avg,
            TransformName::Min => AggregateFunc::Min,
            TransformName::Max => AggregateFunc::Max,
            _ => return None,
        };
        let ChannelExpr::Sql(sql) = &call.args[0] else {
            return None;
        };
        if !sql.params.is_empty() {
            return None;
        }
        let path = parse_struct_sql_path(&sql.text)?;
        let label = sql.label.clone().unwrap_or_else(|| path.join("."));
        Some((func, path, label))
    }

    /// When this computed channel is a plain summary (`count` with 0 or 1 arg,
    /// or `sum`/`avg`/`min`/`max` with 1 arg) over a column name or a struct
    /// field access, with no window or `distinct` modifiers, return
    /// `(func, column_display_name)`.
    #[must_use]
    pub fn as_simple_aggregate(&self) -> Option<(AggregateFunc, Option<String>)> {
        let ChannelExpr::Call(call) = &self.expr else {
            return None;
        };
        if call.distinct
            || !call.partition_by.is_empty()
            || !call.order_by.is_empty()
            || call.frame.is_some()
        {
            return None;
        }
        let func = match call.name {
            TransformName::Count => AggregateFunc::Count,
            TransformName::Sum => AggregateFunc::Sum,
            TransformName::Avg => AggregateFunc::Avg,
            TransformName::Min => AggregateFunc::Min,
            TransformName::Max => AggregateFunc::Max,
            _ => return None,
        };
        match call.args.as_slice() {
            [] if func == AggregateFunc::Count => Some((AggregateFunc::Count, None)),
            [ChannelExpr::Column(name)] => Some((func, Some(name.clone()))),
            [ChannelExpr::Sql(sql)] if sql.params.is_empty() => {
                let path = parse_struct_sql_path(&sql.text)?;
                Some((func, Some(path.join("."))))
            }
            _ => None,
        }
    }
}

/// Parse a DuckDB quoted struct-field path such as `"category"."name"` or
/// `"look ups"."a""b"` into its unescaped identifier segments. Requires at
/// least two segments so a plain quoted column `"foo"` is not mistaken for a
/// struct path, and rejects any extra tokens, operators, or parameters.
#[must_use]
pub fn parse_struct_sql_path(sql: &str) -> Option<Vec<String>> {
    let mut rest = sql.trim();
    let mut segments = Vec::new();
    loop {
        rest = rest.strip_prefix('"')?;
        let mut ident = String::new();
        let mut chars = rest.char_indices().peekable();
        let mut end = None;
        while let Some((idx, ch)) = chars.next() {
            if ch == '"' {
                if chars.peek().is_some_and(|&(_, next)| next == '"') {
                    chars.next();
                    ident.push('"');
                } else {
                    end = Some(idx + 1);
                    break;
                }
            } else {
                ident.push(ch);
            }
        }
        let end = end?;
        if ident.is_empty() {
            return None;
        }
        segments.push(ident);
        rest = rest[end..].trim_start();
        if rest.is_empty() {
            break;
        }
        rest = rest.strip_prefix('.')?.trim_start();
    }
    (segments.len() >= 2).then_some(segments)
}

/// One value inside a computed channel.
#[derive(Debug, Clone, PartialEq)]
pub enum ChannelExpr {
    /// A column of the source, by name.
    Column(String),
    /// A column whose name is a param's value: `{ column: $p }`.
    ColumnParam(ParamRef),
    /// A number, a boolean or a null, as SQL.
    Literal(String),
    /// A param's value.
    Param(ParamRef),
    /// `{ sql: "…", label: "…" }`.
    Sql(SqlText),
    /// A transform by name.
    Call(TransformCall),
}

/// The text of a `{ sql: }` map, cut at its params.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlText {
    /// The text as written.
    pub text: String,
    /// `label:`, when written.
    pub label: Option<String>,
    /// The params the text reads, in order. `$$name` names a column.
    pub params: Vec<ParamRef>,
}

/// A transform with its arguments and options.
#[derive(Debug, Clone, PartialEq)]
pub struct TransformCall {
    /// Which transform.
    pub name: TransformName,
    /// Its arguments, in the order the spec wrote them.
    pub args: Vec<ChannelExpr>,
    /// `distinct: true`.
    pub distinct: bool,
    /// `partitionby:`.
    pub partition_by: Vec<ChannelExpr>,
    /// `orderby:`.
    pub order_by: Vec<ChannelExpr>,
    /// `rows:`, `range:` or `groups:`, with `exclude:`.
    pub frame: Option<WindowFrame>,
    /// The options of a `bin`; the default for each other transform.
    pub bin: BinOptions,
}

/// The options of a `bin`, each as the spec wrote it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BinOptions {
    /// `interval:`, a time unit, `date` or `number`.
    pub interval: Option<String>,
    /// `step:`, the width of a bin.
    pub step: Option<f64>,
    /// `steps:`, a hint at how many bins.
    pub steps: Option<f64>,
    /// `minstep:`, the narrowest a bin may be.
    pub minstep: Option<f64>,
    /// `nice:`, whether edges fall on round numbers.
    pub nice: Option<bool>,
    /// `offset:`, how many bins to move the result along.
    pub offset: Option<f64>,
}

/// The rows a window covers.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFrame {
    /// `ROWS`, `RANGE` or `GROUPS`.
    pub kind: &'static str,
    /// Where the frame starts and ends.
    pub extent: FrameExtent,
    /// `exclude:`, in capitals.
    pub exclude: Option<&'static str>,
}

/// The two ends of a window frame.
#[derive(Debug, Clone, PartialEq)]
pub enum FrameExtent {
    /// Both written in the spec.
    Bounds(FrameBound, FrameBound),
    /// A param holding the pair.
    Param(ParamRef),
}

/// One end of a window frame.
#[derive(Debug, Clone, PartialEq)]
pub enum FrameBound {
    /// `null`: every row on that side.
    Unbounded,
    /// A count of rows, or a distance. `0` is the current row.
    Offset(f64),
    /// A length of time, as SQL: `INTERVAL 15 DAYS`.
    Interval(String),
}

impl FrameBound {
    /// The bound as SQL, on the `PRECEDING` or `FOLLOWING` side. The sign of
    /// an offset is dropped, as Mosaic drops it: the side says the direction.
    #[must_use]
    pub fn to_sql(&self, side: &str) -> String {
        match self {
            Self::Offset(n) if *n == 0.0 => "CURRENT ROW".to_string(),
            Self::Offset(n) if n.is_finite() => format!("{} {side}", n.abs()),
            Self::Interval(sql) => format!("{sql} {side}"),
            Self::Unbounded | Self::Offset(_) => format!("UNBOUNDED {side}"),
        }
    }
}

/// How a transform's SQL reads its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformKind {
    /// One value a row.
    Column,
    /// One value a group, or one a row when it has window options.
    Aggregate,
    /// One value a row, read from the rows around it.
    Window,
}

macro_rules! transforms {
    ($($variant:ident $wire:literal $kind:ident $sql:literal $min:literal..=$max:literal $words:literal;)*) => {
        /// A transform in Mosaic's published spec. The time units a window
        /// frame takes (`days`, `months`) are not channels, and are read by
        /// the frame.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[allow(missing_docs)]
        pub enum TransformName { $($variant,)* }

        impl TransformName {
            /// Every transform, in the order this table lists them.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            /// The transform a spec writes as `wire`.
            #[must_use]
            pub fn from_wire(wire: &str) -> Option<Self> {
                match wire { $($wire => Some(Self::$variant),)* _ => None }
            }

            /// The name a spec writes.
            #[must_use]
            pub fn wire_name(self) -> &'static str {
                match self { $(Self::$variant => $wire,)* }
            }

            /// Whether it gives a value a row, a group or a window.
            #[must_use]
            pub fn kind(self) -> TransformKind {
                match self { $(Self::$variant => TransformKind::$kind,)* }
            }

            /// The DuckDB function it calls.
            fn sql_name(self) -> &'static str {
                match self { $(Self::$variant => $sql,)* }
            }

            /// How many arguments it takes.
            fn arity(self) -> std::ops::RangeInclusive<usize> {
                match self { $(Self::$variant => $min..=$max,)* }
            }

            /// What it is called where a person reads it.
            #[must_use]
            pub fn words(self) -> &'static str {
                match self { $(Self::$variant => $words,)* }
            }
        }
    };
}

transforms! {
    Bin "bin" Column "" 1..=1 "binned";
    Column "column" Column "" 1..=1 "";
    DateMonth "dateMonth" Column "make_date" 1..=1 "month";
    DateMonthDay "dateMonthDay" Column "make_date" 1..=1 "month and day";
    DateDay "dateDay" Column "make_date" 1..=1 "day of the month";
    Centroid "centroid" Column "st_centroid" 1..=1 "centre";
    CentroidX "centroidX" Column "st_x" 1..=1 "centre, across";
    CentroidY "centroidY" Column "st_y" 1..=1 "centre, up";
    GeoJson "geojson" Column "st_asgeojson" 1..=1 "outline";
    CpcEstimate "cpcEstimate" Column "datasketch_cpc_estimate" 1..=1 "estimated distinct count";
    HllEstimate "hllEstimate" Column "datasketch_hll_estimate" 1..=1 "estimated distinct count";
    KllQuantile "kllQuantile" Column "datasketch_kll_quantile" 2..=3 "estimated quantile";
    Argmax "argmax" Aggregate "arg_max" 2..=2 "at the largest";
    Argmin "argmin" Aggregate "arg_min" 2..=2 "at the smallest";
    Avg "avg" Aggregate "avg" 1..=1 "average";
    Count "count" Aggregate "count" 0..=1 "count";
    Covariance "covariance" Aggregate "covar_samp" 2..=2 "covariance";
    CovarPop "covarPop" Aggregate "covar_pop" 2..=2 "population covariance";
    First "first" Aggregate "first" 1..=1 "first";
    Geomean "geomean" Aggregate "geomean" 1..=1 "geometric mean";
    Last "last" Aggregate "last" 1..=1 "last";
    CpcSketch "cpcSketch" Aggregate "datasketch_cpc" 1..=2 "distinct sketch";
    CpcUnion "cpcUnion" Aggregate "datasketch_cpc_union" 1..=2 "merged distinct sketch";
    HllSketch "hllSketch" Aggregate "datasketch_hll" 1..=2 "distinct sketch";
    HllUnion "hllUnion" Aggregate "datasketch_hll_union" 1..=2 "merged distinct sketch";
    KllSketch "kllSketch" Aggregate "datasketch_kll" 1..=2 "quantile sketch";
    Max "max" Aggregate "max" 1..=1 "largest";
    Min "min" Aggregate "min" 1..=1 "smallest";
    Median "median" Aggregate "median" 1..=1 "median";
    Mode "mode" Aggregate "mode" 1..=1 "most common";
    Product "product" Aggregate "product" 1..=1 "product";
    Quantile "quantile" Aggregate "quantile" 2..=2 "quantile";
    Stddev "stddev" Aggregate "stddev" 1..=1 "standard deviation";
    StddevPop "stddevPop" Aggregate "stddev_pop" 1..=1 "population standard deviation";
    Sum "sum" Aggregate "sum" 1..=1 "total";
    Variance "variance" Aggregate "var_samp" 1..=1 "variance";
    VarPop "varPop" Aggregate "var_pop" 1..=1 "population variance";
    RowNumber "row_number" Window "row_number" 0..=0 "row number";
    Rank "rank" Window "rank" 0..=0 "rank";
    DenseRank "dense_rank" Window "dense_rank" 0..=0 "rank without gaps";
    PercentRank "percent_rank" Window "percent_rank" 0..=0 "rank as a share";
    CumeDist "cume_dist" Window "cume_dist" 0..=0 "cumulative share";
    Ntile "ntile" Window "ntile" 1..=1 "equal groups";
    Lag "lag" Window "lag" 1..=3 "earlier row";
    Lead "lead" Window "lead" 1..=3 "later row";
    FirstValue "first_value" Window "first_value" 1..=1 "first in the window";
    LastValue "last_value" Window "last_value" 1..=1 "last in the window";
    NthValue "nth_value" Window "nth_value" 2..=2 "nth in the window";
}

impl TransformName {
    /// Whether it needs DuckDB's `spatial` extension.
    #[must_use]
    pub fn needs_spatial(self) -> bool {
        self.sql_name().starts_with("st_")
    }

    /// Whether it needs the `datasketches` community extension.
    #[must_use]
    pub fn needs_datasketches(self) -> bool {
        self.sql_name().starts_with("datasketch_")
    }

    /// The size a sketch is built at when the spec gives none.
    fn default_sketch_size(self) -> Option<&'static str> {
        match self {
            Self::HllSketch | Self::HllUnion => Some("12"),
            Self::CpcSketch | Self::CpcUnion => Some("11"),
            Self::KllSketch => Some("200"),
            _ => None,
        }
    }
}

/// `name` as a quoted SQL identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl ChannelExpr {
    /// The value as SQL over the source's rows, with params as placeholders
    /// (see the module's own words). A `bin` depends on its column's extent
    /// and its axis, so it has no SQL of its own and gives `None`, as does
    /// an expression with a bin inside it.
    #[must_use]
    pub fn to_sql(&self) -> Option<String> {
        self.to_sql_with(&|_| None)
    }

    /// [`Self::to_sql`], with `bin` asked for the SQL of each bin.
    #[must_use]
    pub fn to_sql_with(&self, bin: &dyn Fn(&TransformCall) -> Option<String>) -> Option<String> {
        Some(match self {
            Self::Column(name) => quoted(name),
            Self::ColumnParam(param) => format!("$${}", param.0),
            Self::Literal(sql) => sql.clone(),
            Self::Param(param) => format!("${}", param.0),
            Self::Sql(sql) => sql.text.clone(),
            Self::Call(call) => call.to_sql_with(bin)?,
        })
    }

    /// Whether the value is of a group of rows, so the mark's other channels
    /// are what its rows are grouped by. An aggregate over a window is of a
    /// row, unless what it aggregates is itself of a group.
    #[must_use]
    pub fn aggregates(&self) -> bool {
        match self {
            Self::Sql(sql) => text_aggregates(&sql.text),
            Self::Call(call) => {
                (call.name.kind() == TransformKind::Aggregate && !call.is_window())
                    || call.parts().any(Self::aggregates)
            }
            _ => false,
        }
    }

    /// Whether any part of the value reads the rows around it.
    #[must_use]
    pub fn has_window(&self) -> bool {
        match self {
            Self::Sql(sql) => text_has_window(&sql.text),
            Self::Call(call) => call.is_window() || call.parts().any(Self::has_window),
            _ => false,
        }
    }

    /// Whether the value can be worked out from one row alone, which is what
    /// lets a brush over the channel filter the rows of another chart.
    #[must_use]
    pub fn is_row_level(&self) -> bool {
        !self.aggregates() && !self.has_window()
    }

    /// The DuckDB extensions the value is worked out with, for the parts of it
    /// DuckDB itself has no function for: `spatial` for a centroid or an
    /// outline, `datasketches` for a sketch.
    #[must_use]
    pub fn extensions(&self) -> BTreeSet<&'static str> {
        match self {
            Self::Sql(sql) => extensions_in(&sql.text),
            Self::Call(call) => {
                let mut needed: BTreeSet<_> = call.parts().flat_map(Self::extensions).collect();
                if call.name.needs_datasketches() {
                    needed.insert("datasketches");
                }
                if call.name.needs_spatial() {
                    needed.insert("spatial");
                }
                needed
            }
            _ => BTreeSet::new(),
        }
    }

    /// Whether the value is an outline as GeoJSON text, and not a shape one is
    /// still to be written from.
    #[must_use]
    pub fn is_outline(&self) -> bool {
        match self {
            // The first spatial call is the outermost, so its result is what the
            // rest of the text works on.
            Self::Sql(sql) => calls(&sql.text)
                .iter()
                .find(|call| call.name.starts_with("st_"))
                .is_some_and(|call| call.name == "st_asgeojson"),
            Self::Call(call) => call.name == TransformName::GeoJson,
            _ => false,
        }
    }

    /// Call `visit` for each param the value reads.
    pub fn for_each_param(&self, visit: &mut dyn FnMut(&ParamRef)) {
        match self {
            Self::ColumnParam(param) | Self::Param(param) => visit(param),
            Self::Sql(sql) => sql.params.iter().for_each(visit),
            Self::Call(call) => {
                for part in call.parts() {
                    part.for_each_param(visit);
                }
                if let Some(WindowFrame {
                    extent: FrameExtent::Param(param),
                    ..
                }) = &call.frame
                {
                    visit(param);
                }
            }
            Self::Column(_) | Self::Literal(_) => {}
        }
    }

    /// Whether `test` holds for any transform in the value.
    #[must_use]
    pub fn any_transform(&self, test: &dyn Fn(TransformName) -> bool) -> bool {
        match self {
            Self::Call(call) => test(call.name) || call.parts().any(|p| p.any_transform(test)),
            _ => false,
        }
    }

    /// The words a person is shown for the value.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Column(name) => name.clone(),
            Self::ColumnParam(param) | Self::Param(param) => param.to_wire(),
            Self::Literal(sql) => sql.clone(),
            Self::Sql(sql) => sql.label.clone().unwrap_or_else(|| sql.text.clone()),
            Self::Call(call) => {
                let of = call.args.first().map(Self::label);
                match (of, call.name.words()) {
                    (Some(of), "") => of,
                    (Some(of), words) => format!("{of}, {words}"),
                    (None, words) => words.to_string(),
                }
            }
        }
    }
}

impl ComputedChannel {
    /// The bin this holds at its top, which is the one place Mosaic takes one:
    /// what is cut, and how.
    #[must_use]
    pub fn as_bin(&self) -> Option<(&ChannelExpr, &BinOptions)> {
        match &self.expr {
            ChannelExpr::Call(call) if call.name == TransformName::Bin => {
                Some((call.args.first()?, &call.bin))
            }
            _ => None,
        }
    }
}

impl TransformCall {
    /// Whether it is written over a window: a window function, or an aggregate
    /// with `orderby`, `partitionby` or a frame.
    #[must_use]
    pub fn is_window(&self) -> bool {
        match self.name.kind() {
            TransformKind::Window => true,
            TransformKind::Aggregate => {
                !self.partition_by.is_empty() || !self.order_by.is_empty() || self.frame.is_some()
            }
            TransformKind::Column => false,
        }
    }

    /// The arguments, then the window's own keys.
    fn parts(&self) -> impl Iterator<Item = &ChannelExpr> {
        let keys: &[ChannelExpr] = if self.is_window() {
            &self.partition_by
        } else {
            &[]
        };
        let order: &[ChannelExpr] = if self.is_window() {
            &self.order_by
        } else {
            &[]
        };
        self.args.iter().chain(keys).chain(order)
    }

    fn to_sql_with(&self, bin: &dyn Fn(&TransformCall) -> Option<String>) -> Option<String> {
        if self.name == TransformName::Bin {
            return bin(self);
        }
        let args = self
            .args
            .iter()
            .map(|arg| arg.to_sql_with(bin))
            .collect::<Option<Vec<_>>>()?;
        let name = self.name.sql_name();
        let call = match self.name {
            TransformName::Column => return args.into_iter().next(),
            TransformName::DateMonth => {
                format!("make_date(2012, month({}), 1)", utc_time(&args[0]))
            }
            TransformName::DateMonthDay => {
                format!("make_date(2012, month({0}), day({0}))", utc_time(&args[0]))
            }
            TransformName::DateDay => format!("make_date(2012, 1, day({}))", utc_time(&args[0])),
            TransformName::CentroidX | TransformName::CentroidY => {
                format!("{name}(st_centroid({}))", args[0])
            }
            TransformName::KllQuantile => {
                let inclusive = args.get(2).map_or("TRUE", String::as_str);
                format!("{name}({}, {}, {inclusive})", args[0], args[1])
            }
            TransformName::Count if args.is_empty() => "count(*)".to_string(),
            _ => match self.name.default_sketch_size() {
                Some(size) => {
                    let size = args.get(1).map_or(size, String::as_str);
                    format!("{name}({size}, {})", args[0])
                }
                None => {
                    let distinct = if self.distinct && self.name.kind() == TransformKind::Aggregate
                    {
                        "DISTINCT "
                    } else {
                        ""
                    };
                    format!("{name}({distinct}{})", args.join(", "))
                }
            },
        };
        if !self.is_window() {
            return Some(call);
        }
        let keys = |exprs: &[ChannelExpr]| {
            exprs
                .iter()
                .map(|key| key.to_sql_with(bin))
                .collect::<Option<Vec<_>>>()
                .map(|keys| keys.join(", "))
        };
        let mut over = Vec::new();
        if !self.partition_by.is_empty() {
            over.push(format!("PARTITION BY {}", keys(&self.partition_by)?));
        }
        if !self.order_by.is_empty() {
            over.push(format!("ORDER BY {}", keys(&self.order_by)?));
        }
        if let Some(frame) = &self.frame {
            over.push(frame.to_sql());
        }
        Some(format!("{call} OVER ({})", over.join(" ")))
    }
}

impl WindowFrame {
    fn to_sql(&self) -> String {
        let mut out = format!("{} ", self.kind);
        match &self.extent {
            FrameExtent::Bounds(start, end) => {
                let _ = write!(out, "{}", frame_bounds_sql(start, end));
            }
            FrameExtent::Param(param) => {
                let _ = write!(out, "$#{}", param.0);
            }
        }
        if let Some(exclude) = self.exclude {
            let _ = write!(out, " EXCLUDE {exclude}");
        }
        out
    }
}

/// The two ends of a frame as SQL: `BETWEEN 6 PRECEDING AND CURRENT ROW`.
#[must_use]
pub fn frame_bounds_sql(start: &FrameBound, end: &FrameBound) -> String {
    format!(
        "BETWEEN {} AND {}",
        start.to_sql("PRECEDING"),
        end.to_sql("FOLLOWING")
    )
}

/// The bounds a param holding a frame's pair of values asks for, or `None`
/// when the value is not a pair.
#[must_use]
pub fn frame_bounds_of(value: &SpecValue) -> Option<(FrameBound, FrameBound)> {
    let SpecValue::Array(pair) = value else {
        return None;
    };
    let [start, end] = pair.as_slice() else {
        return None;
    };
    Some((frame_bound(start)?, frame_bound(end)?))
}

fn frame_bound(value: &SpecValue) -> Option<FrameBound> {
    match value {
        SpecValue::Null => Some(FrameBound::Unbounded),
        SpecValue::Object(map) => {
            let (unit, steps) = map.first()?;
            const UNITS: &[&str] = &[
                "years",
                "months",
                "days",
                "hours",
                "minutes",
                "seconds",
                "milliseconds",
                "microseconds",
            ];
            if map.len() != 1 || !UNITS.contains(&unit.as_str()) {
                return None;
            }
            let steps = number(steps)?;
            Some(FrameBound::Interval(format!(
                "INTERVAL {steps} {}",
                unit.to_uppercase()
            )))
        }
        other => number(other).map(FrameBound::Offset),
    }
}

fn number(value: &SpecValue) -> Option<f64> {
    match value {
        SpecValue::Integer(n) => Some(*n as f64),
        SpecValue::Float(n) => Some(*n),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// The column a channel is read from
// ---------------------------------------------------------------------------

/// Where a mark's channel is found in the rows its query returns, and what a
/// person is shown for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelOutput {
    /// The column of the mark's rows that holds the channel.
    pub column: String,
    /// The name a title, a tooltip or the chart shelf prints.
    pub label: String,
}

/// The column a computed `channel` is returned under. Fixed by the channel, so
/// it cannot meet a column of the source or change when a param does.
#[must_use]
pub fn computed_column(channel: &str) -> String {
    format!("{COMPUTED_PREFIX}{channel}")
}

/// The column the high edge of a bin on `channel` is returned under, for a
/// mark [`draws_bin_span`] says draws one.
#[must_use]
pub fn bin_high_column(channel: &str) -> String {
    format!("__bf_bin_{channel}2")
}

/// Whether `kind` draws a bin on `channel` from its low edge to its high one,
/// and not at a point: Mosaic's own list.
#[must_use]
pub fn draws_bin_span(kind: MarkKind, channel: &str) -> bool {
    matches!(
        (kind, channel),
        (MarkKind::RectY | MarkKind::Rect | MarkKind::RuleY, "x")
            | (MarkKind::RectX | MarkKind::Rect | MarkKind::RuleX, "y")
    )
}

/// Whether a `kind` mark can take a value of a group of rows on `channel`. A
/// density or a regression reads the rows themselves, and a hexbin, a raster, a
/// heatmap or a map makes its own groups and has a value for each on `fill` alone.
#[must_use]
pub fn takes_aggregate(kind: MarkKind, channel: &str) -> bool {
    match kind {
        MarkKind::RegressionY
        | MarkKind::RegressionX
        | MarkKind::ErrorbarX
        | MarkKind::ErrorbarY
        | MarkKind::Density
        | MarkKind::DensityX
        | MarkKind::DensityY
        | MarkKind::Contour
        | MarkKind::DenseLine
        | MarkKind::RasterTile
        | MarkKind::Hexgrid
        | MarkKind::Frame
        | MarkKind::AxisX
        | MarkKind::AxisY
        | MarkKind::AxisFx
        | MarkKind::AxisFy
        | MarkKind::GridX
        | MarkKind::GridY
        | MarkKind::GridFx
        | MarkKind::GridFy => false,
        MarkKind::Hexbin | MarkKind::Raster | MarkKind::Heatmap | MarkKind::Geo => {
            channel == "fill"
        }
        _ => true,
    }
}

/// What each computed channel's column starts with.
const COMPUTED_PREFIX: &str = "__bf_ch_";

/// Whether `column` is one a computed channel is returned under.
#[must_use]
pub fn is_computed_column(column: &str) -> bool {
    column.starts_with(COMPUTED_PREFIX)
}

impl BinOptions {
    /// Whether the bin cuts a date as a number: `interval: number` over a value
    /// `is_date` says is one.
    pub fn counts_time(&self, is_date: impl FnOnce() -> bool) -> bool {
        self.interval.as_deref() == Some("number") && is_date()
    }
}

/// The SQL of a date or a time, with a zone or without, as the time in UTC with
/// none. DuckDB's own functions take that, and those over a time with a zone are
/// in an extension.
#[must_use]
pub fn utc_time(sql: &str) -> String {
    format!("make_timestamp(epoch_us({sql}))")
}

/// The SQL of a date or a time as the number a numeric bin cuts: milliseconds.
#[must_use]
pub fn time_as_number(sql: &str) -> String {
    format!("epoch_ms({sql})")
}

/// The column a raster's `fill: { avg: v }` is returned in when `v` is also
/// what one of its axes is cut over: the axis already returns the centre of
/// each cell under that name. `None` for any other mark or fill, which keep the
/// measured column's own name.
#[must_use]
pub fn measured_apart(mark: &Mark) -> Option<String> {
    let Some(ValueOrParamRef::Value(SpecValue::Aggregate {
        column: Some(measured),
        ..
    })) = mark.options.get("fill")
    else {
        return None;
    };
    let on_an_axis = ["x", "y"].iter().any(|axis| {
        matches!(mark.options.get(*axis),
            Some(ValueOrParamRef::Value(SpecValue::String(column))) if column == measured)
    });
    (mark.kind == MarkKind::Raster && on_an_axis).then(|| computed_column("fill"))
}

/// The column `channel` of `mark` is read from, for a channel that names a
/// column or computes one. `None` for a constant, a param and a channel the
/// mark does not write; a colour name is a string like any other here, so a
/// colour channel is asked whether it is a constant first.
#[must_use]
pub fn channel_output(mark: &Mark, channel: &str) -> Option<ChannelOutput> {
    let ValueOrParamRef::Value(value) = mark.options.get(channel)? else {
        return None;
    };
    match value {
        SpecValue::String(name) => Some(ChannelOutput {
            column: name.clone(),
            label: name.clone(),
        }),
        SpecValue::Transform(computed) => Some(ChannelOutput {
            column: computed_column(channel),
            label: computed.label(),
        }),
        _ => None,
    }
}

/// The options that hold a column when they hold a string, in the order the
/// grouped rows are sorted by. Constant shape words on `symbol` are excluded
/// by [`names_a_column`].
pub const FIELD_CHANNELS: &[&str] = &[
    "x",
    "x1",
    "x2",
    "y",
    "y1",
    "y2",
    "fx",
    "fy",
    "z",
    "fill",
    "stroke",
    "symbol",
    "r",
    "size",
    "text",
    "title",
    "opacity",
    "fillOpacity",
    "strokeOpacity",
    "strokeWidth",
    "rotate",
    "length",
    "weight",
    "src",
    "width",
    "height",
];

/// Whether a string on `key` names a column, and not a constant.
#[must_use]
pub fn names_a_column(key: &str, value: &str) -> bool {
    match key {
        "fill" | "stroke" => !is_colour_literal(value),
        "symbol" => crate::layout::Symbol::from_wire(value.trim()).is_none(),
        "src" => !is_picture_address(value),
        // A size or an opacity written as text is still a number, and `2px` a width.
        _ if key.to_ascii_lowercase().ends_with("opacity")
            || matches!(
                key,
                "r" | "size" | "strokeWidth" | "rotate" | "length" | "width" | "height"
            ) =>
        {
            let number = value.trim().trim_end_matches('%').trim_end_matches("px");
            number.trim().parse::<f64>().is_err()
        }
        _ => true,
    }
}

/// Whether a grouped computed mark keeps `key` among its `GROUP BY` keys (or,
/// for `"channels"`, keeps the columns in its `channels:` map), given the
/// plot-resolved `facets` for `mark`.
///
/// - Direct channels: a non-aggregating computed channel (other than a bin,
///   which is grouped as a bin span) is kept; a plain string is kept when
///   `key` is in [`FIELD_CHANNELS`] and [`names_a_column`] accepts it, leaving
///   constant values (such as shape words on `symbol`) out; `fx` and `fy` are kept when `facets`
///   holds them (empty when `facet: null` or the enclosing plot cannot split).
/// - `"symbol"`: left out on marks that bin positionally
///   ([`MarkKind::bins_positionally`]), which do not draw `symbol`.
/// - `"channels"`: kept when `mark` does not bin positionally
///   ([`MarkKind::bins_positionally`]), since a binned `rectX` or `rectY`
///   ignores extra channels so they do not split its bars.
///
/// Shared by `computed::grouped` in `brightfield-sql` and `picked_field` in
/// [`crate::analysis`] so a click, hover or region accepts a field when the
/// grouping returns it (`a_pick_reads_no_column_a_computed_mark_leaves_out`).
#[must_use]
pub fn grouped_by_option(mark: &Mark, key: &str, facets: &crate::layout::MarkFacets) -> bool {
    let Some(ValueOrParamRef::Value(value)) = mark.options.get(key) else {
        return false;
    };
    if key == "channels" {
        return !mark.kind.bins_positionally() && matches!(value, SpecValue::Object(_));
    }
    if key == "symbol" && mark.kind.bins_positionally() {
        return false;
    }
    if matches!(key, "fx" | "fy") {
        let kept = match key {
            "fx" => facets.fx.is_some(),
            "fy" => facets.fy.is_some(),
            _ => false,
        };
        if !kept {
            return false;
        }
    }
    match value {
        SpecValue::Transform(channel) => channel.as_bin().is_none() && !channel.expr.aggregates(),
        SpecValue::String(name) => FIELD_CHANNELS.contains(&key) && names_a_column(key, name),
        _ => false,
    }
}

/// The channels that split each bin of a `rectY` or `rectX` into segments, in
/// the order the segments are stacked: `fill` first, then the rest. A channel
/// splits when it holds a column or a value worked out for each row, and a split
/// plot's `fx` and `fy` make panels and not segments.
///
/// The SQL, the renderer and the hover readout each ask this, so a bar is
/// stacked, drawn and read the same way.
#[must_use]
pub fn splitting_channels(mark: &Mark) -> Vec<&str> {
    let splits = |key: &str| match mark.options.get(key) {
        Some(ValueOrParamRef::Value(SpecValue::String(name))) => {
            FIELD_CHANNELS.contains(&key) && names_a_column(key, name)
        }
        Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => !t.expr.aggregates(),
        _ => false,
    };
    let mut keys: Vec<&str> = mark.options.keys().map(String::as_str).collect();
    keys.retain(|key| *key != "symbol" && !PLACING_CHANNELS.contains(key) && splits(key));
    let place = |key: &str| FIELD_CHANNELS.iter().position(|k| *k == key);
    keys.sort_by_key(|key| (*key != "fill", place(key).unwrap_or(usize::MAX)));
    keys
}

/// The channels that say where a mark is drawn, and in which panel.
pub(crate) const PLACING_CHANNELS: &[&str] = &["x", "x1", "x2", "y", "y1", "y2", "fx", "fy"];

// ---------------------------------------------------------------------------
// Reading a channel's map
// ---------------------------------------------------------------------------

/// What a map on a channel turned out to be.
#[derive(Debug, Clone, PartialEq)]
pub enum ChannelMap {
    /// An expression or a transform.
    Computed(Box<ChannelExpr>),
    /// It names a transform and cannot be read as one: the transform's name.
    Malformed(&'static str),
    /// It names no transform.
    Other,
}

/// Read a channel's value, already in [`SpecValue`] form, as an expression or a
/// transform.
#[must_use]
pub fn read_channel(value: &SpecValue) -> ChannelMap {
    let SpecValue::Object(map) = value else {
        return ChannelMap::Other;
    };
    if let Some(sql) = map.get("sql") {
        let label = map.get("label").and_then(text_of);
        return match text_of(sql) {
            Some(text) if !text.trim().is_empty() => {
                ChannelMap::Computed(Box::new(ChannelExpr::Sql(sql_text(text, label))))
            }
            _ => ChannelMap::Malformed("sql"),
        };
    }
    let Some(name) = map.keys().find_map(|key| TransformName::from_wire(key)) else {
        return ChannelMap::Other;
    };
    match read_call(name, map) {
        Some(call) => ChannelMap::Computed(Box::new(ChannelExpr::Call(call))),
        None => ChannelMap::Malformed(name.wire_name()),
    }
}

/// The text a string was written as, params and all.
fn text_of(value: &SpecValue) -> Option<String> {
    match value {
        SpecValue::String(s) => Some(s.clone()),
        SpecValue::Param(param) => Some(param.to_wire()),
        SpecValue::Expression(expr) => Some(expr.to_wire()),
        _ => None,
    }
}

fn sql_text(text: String, label: Option<String>) -> SqlText {
    let params = tokenise(&text).params;
    SqlText {
        text,
        label,
        params,
    }
}

fn read_call(
    name: TransformName,
    map: &indexmap::IndexMap<String, SpecValue>,
) -> Option<TransformCall> {
    let written = map.get(name.wire_name())?;
    let args = match (name, written) {
        (TransformName::Count, SpecValue::Null | SpecValue::Bool(false)) => Vec::new(),
        (_, SpecValue::Null) => Vec::new(),
        _ => read_args(written)?,
    };
    if !name.arity().contains(&args.len()) {
        return None;
    }
    let args = if name == TransformName::Column {
        vec![match args.into_iter().next()? {
            ChannelExpr::Param(param) => ChannelExpr::ColumnParam(param),
            column @ ChannelExpr::Column(_) => column,
            _ => return None,
        }]
    } else {
        args
    };
    let distinct = match map.get("distinct") {
        None | Some(SpecValue::Null) => false,
        Some(SpecValue::Bool(on)) => *on,
        Some(_) => return None,
    };
    if distinct && args.is_empty() {
        return None;
    }
    let keys = |key: &str| match map.get(key) {
        None | Some(SpecValue::Null) => Some(Vec::new()),
        Some(value) => read_args(value),
    };
    Some(TransformCall {
        name,
        args,
        distinct,
        partition_by: keys("partitionby")?,
        order_by: keys("orderby")?,
        frame: read_frame(map)?,
        bin: if name == TransformName::Bin {
            read_bin_options(map)?
        } else {
            BinOptions::default()
        },
    })
}

/// One argument, or a list of them.
fn read_args(value: &SpecValue) -> Option<Vec<ChannelExpr>> {
    match value {
        SpecValue::Array(items) => items.iter().map(read_arg).collect(),
        one => Some(vec![read_arg(one)?]),
    }
}

fn read_arg(value: &SpecValue) -> Option<ChannelExpr> {
    Some(match value {
        // A string is a column, whatever characters it holds: `$` inside a
        // longer string is part of the name.
        SpecValue::String(_) | SpecValue::Expression(_) => ChannelExpr::Column(text_of(value)?),
        SpecValue::Param(param) => ChannelExpr::Param(param.clone()),
        SpecValue::Null => ChannelExpr::Literal("NULL".to_string()),
        SpecValue::Bool(on) => ChannelExpr::Literal(if *on { "TRUE" } else { "FALSE" }.to_string()),
        SpecValue::Integer(n) => ChannelExpr::Literal(n.to_string()),
        SpecValue::Float(n) if n.is_finite() => ChannelExpr::Literal(n.to_string()),
        SpecValue::Object(_) => match read_channel(value) {
            ChannelMap::Computed(expr) => *expr,
            ChannelMap::Malformed(_) | ChannelMap::Other => return None,
        },
        _ => return None,
    })
}

/// The frame a map asks for: `Some(None)` when it writes no frame, `None` when
/// what it wrote cannot be read as a frame.
#[allow(clippy::option_option)]
fn read_frame(map: &indexmap::IndexMap<String, SpecValue>) -> Option<Option<WindowFrame>> {
    let written = [("rows", "ROWS"), ("range", "RANGE"), ("groups", "GROUPS")]
        .into_iter()
        .find_map(|(key, kind)| match map.get(key) {
            None | Some(SpecValue::Null) => None,
            Some(value) => Some((kind, value)),
        });
    let Some((kind, value)) = written else {
        return Some(None);
    };
    let extent = match value {
        SpecValue::Param(param) => FrameExtent::Param(param.clone()),
        pair => {
            let (start, end) = frame_bounds_of(pair)?;
            FrameExtent::Bounds(start, end)
        }
    };
    let exclude = match map.get("exclude") {
        None | Some(SpecValue::Null) => None,
        Some(SpecValue::String(s)) => Some(
            *["CURRENT ROW", "GROUP", "TIES", "NO OTHERS"]
                .iter()
                .find(|known| known.eq_ignore_ascii_case(s))?,
        ),
        Some(_) => return None,
    };
    Some(Some(WindowFrame {
        kind,
        extent,
        exclude,
    }))
}

fn read_bin_options(map: &indexmap::IndexMap<String, SpecValue>) -> Option<BinOptions> {
    let mut options = BinOptions::default();
    for (key, value) in map {
        if matches!(value, SpecValue::Null) {
            continue;
        }
        match key.as_str() {
            "interval" => {
                const UNITS: &[&str] = &[
                    "date",
                    "number",
                    "microsecond",
                    "millisecond",
                    "second",
                    "minute",
                    "hour",
                    "day",
                    "month",
                    "quarter",
                    "year",
                ];
                let unit = value.as_str()?;
                options.interval = Some((*UNITS.iter().find(|u| **u == unit)?).to_string());
            }
            "step" => options.step = Some(number(value).filter(|n| *n > 0.0)?),
            "steps" => options.steps = Some(number(value).filter(|n| *n > 0.0)?),
            "minstep" => options.minstep = Some(number(value).filter(|n| *n >= 0.0)?),
            "offset" => options.offset = Some(number(value)?),
            "nice" => match value {
                SpecValue::Bool(nice) => options.nice = Some(*nice),
                _ => return None,
            },
            _ => {}
        }
    }
    Some(options)
}

// ---------------------------------------------------------------------------
// Reading SQL text for aggregates and windows
// ---------------------------------------------------------------------------

/// The aggregate functions looked for in `{ sql: }` text: Mosaic's list.
const AGGREGATE_FUNCTIONS: &[&str] = &[
    "any_value",
    "approx_count_distinct",
    "approx_quantile",
    "approx_top_k",
    "arbitrary",
    "arg_max",
    "arg_max_null",
    "arg_max_nulls_last",
    "arg_min",
    "arg_min_null",
    "arg_min_nulls_last",
    "argmax",
    "argmin",
    "array_agg",
    "avg",
    "bit_and",
    "bit_or",
    "bit_xor",
    "bitstring_agg",
    "bool_and",
    "bool_or",
    "corr",
    "count",
    "count_if",
    "count_star",
    "countif",
    "covar_pop",
    "covar_samp",
    "datasketch_cpc",
    "datasketch_cpc_union",
    "datasketch_frequent_items",
    "datasketch_hll",
    "datasketch_hll_union",
    "datasketch_kll",
    "datasketch_quantiles",
    "datasketch_req",
    "datasketch_tdigest",
    "datasketch_theta",
    "entropy",
    "favg",
    "first",
    "fsum",
    "geomean",
    "geometric_mean",
    "group_concat",
    "histogram",
    "histogram_exact",
    "histogram_values",
    "kahan_sum",
    "kurtosis",
    "kurtosis_pop",
    "last",
    "list",
    "listagg",
    "lttb",
    "mad",
    "max",
    "max_by",
    "mean",
    "median",
    "min",
    "min_by",
    "mode",
    "product",
    "quantile",
    "quantile_cont",
    "quantile_disc",
    "regr_avgx",
    "regr_avgy",
    "regr_count",
    "regr_intercept",
    "regr_r2",
    "regr_slope",
    "regr_sxx",
    "regr_sxy",
    "regr_syy",
    "reservoir_quantile",
    "sem",
    "skewness",
    "stddev",
    "stddev_pop",
    "stddev_samp",
    "string_agg",
    "sum",
    "sumkahan",
    "var_pop",
    "var_samp",
    "variance",
    "variant_group_object",
    "weighted_avg",
];

/// Whether SQL text holds an aggregate of the rows it is over. A function
/// inside quotes, a comment or a subquery is not one, and neither is an
/// aggregate written over a window.
pub(crate) fn text_aggregates(text: &str) -> bool {
    calls(text)
        .iter()
        .any(|call| !call.windowed && AGGREGATE_FUNCTIONS.contains(&call.name.as_str()))
}

/// Whether SQL text holds a function over a window, outside any subquery.
#[must_use]
pub fn text_has_window(text: &str) -> bool {
    calls(text).iter().any(|call| call.windowed)
}

/// A function call found in SQL text.
struct TextCall {
    /// The function, in lower case.
    name: String,
    /// Whether `OVER` follows its closing bracket.
    windowed: bool,
}

/// The DuckDB extensions the function calls in `text` come from.
#[must_use]
pub fn extensions_in(text: &str) -> BTreeSet<&'static str> {
    calls(text)
        .iter()
        .filter_map(|call| {
            if call.name.starts_with("datasketch_") {
                Some("datasketches")
            } else if call.name.starts_with("st_") {
                Some("spatial")
            } else {
                None
            }
        })
        .collect()
}

/// The function calls in `text`, outside quotes, comments and subqueries.
fn calls(text: &str) -> Vec<TextCall> {
    let words = words(text);
    let mut out: Vec<TextCall> = Vec::new();
    // For each open bracket, the call it belongs to; and the depth at which a
    // subquery opened, inside which nothing is this text's own.
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut subquery: Option<usize> = None;
    for (i, word) in words.iter().enumerate() {
        match word.as_str() {
            "(" => {
                let own = subquery.is_none();
                let named = i
                    .checked_sub(1)
                    .map(|before| words[before].as_str())
                    .filter(|before| before.starts_with(|c: char| c.is_alphabetic() || c == '_'));
                let call = named.filter(|_| own).map(|name| {
                    out.push(TextCall {
                        name: name.to_string(),
                        windowed: false,
                    });
                    out.len() - 1
                });
                open.push(call);
                let selects = words
                    .get(i + 1)
                    .is_some_and(|next| next == "select" || next == "with" || next == "from");
                if own && selects {
                    subquery = Some(open.len());
                }
            }
            ")" => {
                if subquery == Some(open.len()) {
                    subquery = None;
                }
                let call = open.pop().flatten();
                if let Some(call) = call {
                    // `sum(v) FILTER (WHERE …) OVER (…)` is windowed too.
                    let mut next = i + 1;
                    if words.get(next).is_some_and(|w| w == "filter") {
                        next = closing(&words, next + 1).map_or(next, |end| end + 1);
                    }
                    out[call].windowed = words.get(next).is_some_and(|w| w == "over");
                }
            }
            _ => {}
        }
    }
    out
}

/// The index of the bracket closing the one at `start`.
fn closing(words: &[String], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, word) in words.iter().enumerate().skip(start) {
        match word.as_str() {
            "(" => depth += 1,
            ")" => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// SQL text as words and brackets in lower case. Quoted text becomes one
/// `"` word and a comment is left out, so neither can be read as code.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {
                while let Some(inner) = chars.next() {
                    if inner == c && chars.next_if_eq(&c).is_none() {
                        break;
                    }
                }
                out.push("\"".to_string());
            }
            '-' if chars.peek() == Some(&'-') => {
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for skipped in chars.by_ref() {
                    if last == '*' && skipped == '/' {
                        break;
                    }
                    last = skipped;
                }
            }
            c if c.is_alphanumeric() || c == '_' => {
                let mut word = c.to_lowercase().to_string();
                while let Some(next) = chars.next_if(|n| n.is_alphanumeric() || *n == '_') {
                    word.extend(next.to_lowercase());
                }
                out.push(word);
            }
            c if c.is_whitespace() => {}
            c => out.push(c.to_string()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Component;
    use crate::{parse_spec, serialise_spec, Format, ParseWarning};

    /// The value of `y` on a dot, as parsed.
    fn channel(y: &str) -> SpecValue {
        let out = parse_spec(&format!("mark: dot\ny: {y}\n"), Format::Yaml).expect("parses");
        let Some(Component::Mark(mark)) = out.spec.root else {
            panic!("a mark");
        };
        match mark.options.get("y") {
            Some(ValueOrParamRef::Value(value)) => value.clone(),
            other => panic!("y is a value: {other:?}"),
        }
    }

    fn expr(y: &str) -> ChannelExpr {
        match channel(y) {
            SpecValue::Transform(computed) => computed.expr,
            other => panic!("`{y}` is computed: {other:?}"),
        }
    }

    fn sql(y: &str) -> String {
        expr(y).to_sql().expect("has SQL")
    }

    /// A value may need two extensions, and each is named however it is written.
    #[test]
    fn a_value_names_each_extension_it_needs() {
        let both = BTreeSet::from(["datasketches", "spatial"]);
        let text = "{ sql: 'datasketch_hll_estimate(datasketch_hll(12, st_x(geom)))' }";
        assert_eq!(expr(text).extensions(), both);
        let nested =
            "{ max: { sql: 'datasketch_hll(12, v)' }, partitionby: [{ centroidX: geom }] }";
        assert_eq!(expr(nested).extensions(), both);
        assert_eq!(expr("{ max: v }").extensions(), BTreeSet::new());
    }

    #[test]
    fn an_outline_is_what_the_whole_value_gives() {
        for (written, outline) in [
            ("{ geojson: geom }", true),
            ("{ sql: 'ST_AsGeoJSON(geom)' }", true),
            (
                "{ sql: 'ST_AsGeoJSON(ST_Simplify(geom, 1))::VARCHAR' }",
                true,
            ),
            ("{ sql: 'ST_GeomFromGeoJSON(ST_AsGeoJSON(geom))' }", false),
            ("{ sql: 'CAST((ST_AsGeoJSON(geom)) AS VARCHAR)' }", true),
            (
                "{ sql: 'coalesce(ST_AsGeoJSON(a), ST_AsGeoJSON(b))' }",
                true,
            ),
            ("{ sql: 'ST_Centroid(geom)' }", false),
            ("{ centroid: geom }", false),
        ] {
            assert_eq!(expr(written).is_outline(), outline, "{written}");
        }
    }

    fn malformed(y: &str) -> Vec<String> {
        parse_spec(&format!("mark: dot\ny: {y}\n"), Format::Yaml)
            .expect("parses")
            .warnings
            .into_iter()
            .filter_map(|w| match w {
                ParseWarning::MalformedTransform { transform, .. } => Some(transform),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn each_kind_of_transform_is_written_as_mosaic_writes_it() {
        for (y, want) in [
            ("{ median: v }", r#"median("v")"#),
            ("{ quantile: [v, 0.9] }", r#"quantile("v", 0.9)"#),
            ("{ count: v, distinct: true }", r#"count(DISTINCT "v")"#),
            ("{ count: , orderby: d }", r#"count(*) OVER (ORDER BY "d")"#),
            ("{ variance: v }", r#"var_samp("v")"#),
            (
                "{ dateMonthDay: d }",
                r#"make_date(2012, month(make_timestamp(epoch_us("d"))), day(make_timestamp(epoch_us("d"))))"#,
            ),
            ("{ centroidX: geom }", r#"st_x(st_centroid("geom"))"#),
            ("{ kllSketch: v }", r#"datasketch_kll(200, "v")"#),
            ("{ row_number: }", "row_number() OVER ()"),
            ("{ lag: [v, 2, 0] }", r#"lag("v", 2, 0) OVER ()"#),
            (
                "{ sum: { sum: v }, orderby: { dateMonth: d } }",
                r#"sum(sum("v")) OVER (ORDER BY make_date(2012, month(make_timestamp(epoch_us("d"))), 1))"#,
            ),
            ("{ avg: { sql: 'a / b' } }", "avg(a / b)"),
            ("{ column: $c }", "$$c"),
        ] {
            assert_eq!(sql(y), want, "{y}");
        }
    }

    #[test]
    fn a_frame_takes_counts_intervals_nothing_and_a_param() {
        for (frame, want) in [
            ("rows: [6, 0]", "ROWS BETWEEN 6 PRECEDING AND CURRENT ROW"),
            (
                "rows: [null, 2]",
                "ROWS BETWEEN UNBOUNDED PRECEDING AND 2 FOLLOWING",
            ),
            (
                "range: [{ days: 15 }, { months: 1 }]",
                "RANGE BETWEEN INTERVAL 15 DAYS PRECEDING AND INTERVAL 1 MONTHS FOLLOWING",
            ),
            (
                "groups: [1, 1], exclude: ties",
                "GROUPS BETWEEN 1 PRECEDING AND 1 FOLLOWING EXCLUDE TIES",
            ),
            ("rows: $frame", "ROWS $#frame"),
        ] {
            assert_eq!(
                sql(&format!("{{ avg: v, orderby: d, {frame} }}")),
                format!(r#"avg("v") OVER (ORDER BY "d" {want})"#),
                "{frame}"
            );
        }
    }

    #[test]
    fn what_groups_rows_and_what_reads_a_window_are_told_apart() {
        // (channel, aggregates, holds a window)
        for (y, aggregates, window) in [
            ("{ median: v }", true, false),
            ("{ avg: v, orderby: d }", false, true),
            ("{ sum: { sum: v }, orderby: d }", true, true),
            ("{ dateMonth: d }", false, false),
            ("{ sql: 'sum(v)' }", true, false),
            ("{ sql: 'sum (v) / count(*)' }", true, false),
            ("{ sql: 'sum(v) OVER (ORDER BY d)' }", false, true),
            ("{ sql: 'sum(v) FILTER (WHERE a) OVER w' }", false, true),
            ("{ sql: 'v / sum(v) OVER () + max(v)' }", true, true),
            (
                "{ sql: 'Close / (SELECT max(Close) FROM t WHERE a = source.a)' }",
                false,
                false,
            ),
            ("{ sql: '(SELECT max(v) FROM t) - min(v)' }", true, false),
            (r#"{ sql: '"sum(v)" + 1 -- sum(v)' }"#, false, false),
            ("{ sql: \"concat(a, 'max(v)')\" }", false, false),
            ("{ sql: 'year(d)' }", false, false),
        ] {
            let expr = expr(y);
            assert_eq!(expr.aggregates(), aggregates, "{y} aggregates");
            assert_eq!(expr.has_window(), window, "{y} holds a window");
            assert_eq!(expr.is_row_level(), !aggregates && !window, "{y}");
        }
    }

    #[test]
    fn a_dotted_string_is_one_column_and_a_struct_field_is_read_by_sql() {
        assert_eq!(
            channel("category.name"),
            SpecValue::String("category.name".into())
        );
        assert_eq!(
            sql("{ median: category.name }"),
            r#"median("category.name")"#
        );
        assert_eq!(
            sql(r#"{ sql: '"category"."name"' }"#),
            r#""category"."name""#
        );
    }

    #[test]
    fn a_param_anywhere_in_a_transform_is_found() {
        for (y, want) in [
            ("{ sql: 'v + $a - $$b' }", vec!["a", "b"]),
            ("{ column: $c }", vec!["c"]),
            (
                "{ avg: { sql: 'v * $k' }, orderby: d, rows: $f }",
                vec!["k", "f"],
            ),
            ("{ sql: \"'$no' || v\" }", vec![]),
        ] {
            let mut found = Vec::new();
            expr(y).for_each_param(&mut |p| found.push(p.0.clone()));
            assert_eq!(found, want, "{y}");
        }
    }

    #[test]
    fn a_param_in_a_transform_re_runs_the_mark() {
        for (mark, channels) in [
            ("dot", "x: a\n  y: { avg: v, orderby: d, rows: $p }"),
            ("dot", "x: a\n  y: { sql: v + $p }"),
            ("rectY", "x: { bin: { sql: v / $p } }\n  y: { count: }"),
        ] {
            let source = format!(
                "params: {{ p: 2 }}\ndata: {{ t: {{ file: t.parquet }} }}\nplot:\n- mark: {mark}\n  \
                 data: {{ from: t }}\n  {channels}\n"
            );
            let out = parse_spec(&source, Format::Yaml).expect("parses");
            let analysis = crate::analysis::analyse_spec(&out.spec).expect("analyses");
            assert!(
                analysis.subscriber_graph.contains_key("p"),
                "{channels} reads $p: {:?}",
                analysis.subscriber_graph
            );
        }
    }

    #[test]
    fn a_transform_that_cannot_be_read_is_said_and_kept_as_written() {
        for (y, name) in [
            ("{ argmax: v }", "argmax"),
            ("{ quantile: v }", "quantile"),
            ("{ row_number: v }", "row_number"),
            ("{ count: , distinct: true }", "count"),
            ("{ avg: v, rows: [1, 2, 3] }", "avg"),
            ("{ avg: { nonsense: v } }", "avg"),
            ("{ bin: v, step: -1 }", "bin"),
            ("{ column: 3 }", "column"),
            ("{ sql: 3 }", "sql"),
        ] {
            assert_eq!(malformed(y), [name], "{y}");
            assert!(matches!(channel(y), SpecValue::Object(_)), "{y}");
        }
        assert!(malformed("{ median: v }").is_empty());
    }

    #[test]
    fn a_transform_is_written_back_as_it_was_read() {
        for y in [
            "{ sql: 'v + $k', label: Total }",
            "{ avg: v, orderby: d, rows: [6, 0] }",
            "{ argmax: [a, { sql: b * 2 }], partitionby: [c, d] }",
            "{ bin: v, interval: month, step: 2 }",
        ] {
            let out = parse_spec(&format!("mark: dot\ny: {y}\n"), Format::Yaml).expect("parses");
            let text = serialise_spec(&out.spec).expect("serialises");
            let again = parse_spec(&text, Format::Yaml).expect("parses again");
            assert_eq!(out.spec, again.spec, "{y} read back from:\n{text}");
            let written: serde_yaml::Value = serde_yaml::from_str(&text).expect("yaml");
            let asked: serde_yaml::Value = serde_yaml::from_str(y).expect("yaml");
            assert_eq!(written["y"], asked, "{y}");
        }
    }

    #[test]
    fn an_aggregate_of_an_expression_on_a_colour_is_not_a_row_count() {
        let out = parse_spec(
            "mark: hexbin\nfill: { avg: { sql: 'a / b' } }\nr: { median: v }\n",
            Format::Yaml,
        )
        .expect("parses");
        let Some(Component::Mark(mark)) = out.spec.root else {
            panic!("a mark");
        };
        for (channel, want) in [("fill", "avg(a / b)"), ("r", r#"median("v")"#)] {
            let Some(ValueOrParamRef::Value(SpecValue::Transform(t))) = mark.options.get(channel)
            else {
                panic!("{channel} is computed: {:?}", mark.options.get(channel));
            };
            assert_eq!(t.expr.to_sql().as_deref(), Some(want));
        }
    }

    #[test]
    fn a_label_names_the_channel_and_its_column_does_not_move() {
        let out = parse_spec(
            "mark: dot\nx: { sql: 'a + $k', label: Adjusted }\ny: { median: wind }\n",
            Format::Yaml,
        )
        .expect("parses");
        let Some(Component::Mark(mark)) = out.spec.root else {
            panic!("a mark");
        };
        let x = channel_output(&mark, "x").expect("x");
        assert_eq!(
            (x.column.as_str(), x.label.as_str()),
            ("__bf_ch_x", "Adjusted")
        );
        let y = channel_output(&mark, "y").expect("y");
        assert_eq!(
            (y.column.as_str(), y.label.as_str()),
            ("__bf_ch_y", "wind, median")
        );
    }

    #[test]
    fn struct_field_helpers_parse_build_and_round_trip() {
        assert_eq!(
            parse_struct_sql_path(r#""category"."name""#),
            Some(vec!["category".into(), "name".into()])
        );
        assert_eq!(
            parse_struct_sql_path(r#""look ups"."a""b"."c""#),
            Some(vec!["look ups".into(), "a\"b".into(), "c".into()])
        );
        assert_eq!(parse_struct_sql_path(r#""solo""#), None);
        assert_eq!(parse_struct_sql_path(r#""a"."b" + 1"#), None);

        let path = vec!["category".to_string(), "margin".to_string()];
        let plain = ComputedChannel::struct_field(&path, "category.margin");
        assert_eq!(
            plain.as_struct_field(),
            Some((path.clone(), "category.margin".to_string()))
        );
        assert_eq!(plain.as_aggregate_struct_field(), None);

        let agg =
            ComputedChannel::aggregate_struct_field(AggregateFunc::Avg, &path, "category.margin");
        assert_eq!(agg.as_struct_field(), None);
        assert_eq!(
            agg.as_aggregate_struct_field(),
            Some((AggregateFunc::Avg, path, "category.margin".to_string()))
        );

        let yaml = "mark: barY\nx: { sql: '\"category\".\"name\"', label: category.name }\ny: { avg: { sql: '\"category\".\"margin\"', label: category.margin } }\n";
        let parsed = parse_spec(yaml, Format::Yaml).expect("parses");
        let Some(Component::Mark(mark)) = &parsed.spec.root else {
            panic!("mark");
        };
        assert!(crate::analysis::mark_could_summarise(mark, "y"));
        let again = parse_spec(
            &serialise_spec(&parsed.spec).expect("serialise"),
            Format::Yaml,
        )
        .expect("reparses");
        assert_eq!(parsed.spec, again.spec);

        // `mark_could_summarise` stays in parity with `banded_aggregate`:
        // windowed or arbitrary SQL group expressions are refused; matching
        // struct paths compare parsed segments regardless of `label:`.
        let parse_mark = |src: &str| {
            let parsed = parse_spec(src, Format::Yaml).expect("parses");
            let Some(Component::Mark(mark)) = parsed.spec.root else {
                panic!("mark");
            };
            mark
        };
        assert!(!crate::analysis::mark_could_summarise(
            &parse_mark("mark: barY\nx: { lag: a, orderby: b }\ny: margin\n"),
            "y"
        ));
        assert!(!crate::analysis::mark_could_summarise(
            &parse_mark("mark: barY\nx: { sql: 'upper(name)' }\ny: margin\n"),
            "y"
        ));
        assert!(crate::analysis::mark_could_summarise(
            &parse_mark(
                "mark: barY\nx: { sql: '\"category\".\"name\"', label: category.name }\nfill: { sql: '\"category\".\"name\"' }\ny: margin\n"
            ),
            "y"
        ));
        assert!(!crate::analysis::mark_could_summarise(
            &parse_mark(
                "mark: barY\nx: { sql: '\"category\".\"name\"', label: category.name }\ny: { avg: { sql: '\"category\".\"name\"' } }\n"
            ),
            "y"
        ));
        // Facet columns (`fx`/`fy`) are refused as value targets, and are not
        // exempted from `splits` or `text` (matching `banded_aggregate`).
        assert!(!crate::analysis::mark_could_summarise(
            &parse_mark("mark: barY\nx: category\ny: sales\nfx: region\nfill: region\n"),
            "y"
        ));
        assert!(!crate::analysis::mark_could_summarise(
            &parse_mark("mark: text\nx: category\ny: sales\nfx: region\ntext: region\n"),
            "y"
        ));
        assert!(!crate::analysis::mark_could_summarise(
            &parse_mark("mark: barY\nx: category\ny: { avg: region }\nfx: region\n"),
            "y"
        ));
    }
}
