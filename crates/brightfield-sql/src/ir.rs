//! QueryPlan intermediate representation for DuckDB SQL emission.
//!
//! The IR is a typed tree that mirrors DuckDB's grammar. Each variant maps
//! directly to a SQL clause. The tree is the substrate for optimisation passes
//! (`passes.rs`) and the rendering step (`render.rs`).

use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash, Hasher};

use crate::clause::{list_sql, match_sql, point_set_sql, ListMatch, MatchMethod};
use crate::regions::GridExtent;

/// Resolution strategy for multi-view selections.
///
/// Independent from `brightfield_spec::ast::SelectionResolution` so the IR is
/// not coupled to AST serde changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionResolution {
    Crossfilter,
    Intersect,
    Union,
    Single,
}

impl From<brightfield_spec::vocab::SelectionResolution> for SelectionResolution {
    fn from(ast: brightfield_spec::vocab::SelectionResolution) -> Self {
        match ast {
            brightfield_spec::vocab::SelectionResolution::Crossfilter => Self::Crossfilter,
            brightfield_spec::vocab::SelectionResolution::Intersect => Self::Intersect,
            brightfield_spec::vocab::SelectionResolution::Union => Self::Union,
            brightfield_spec::vocab::SelectionResolution::Single => Self::Single,
        }
    }
}

/// One selection's compiled predicates: the selection's name, paired with the
/// predicates it contributes per source table (`(table, predicate)`).
///
/// Named because the bare tuple appears in a dozen signatures across
/// `brightfield-sql` and `brightfield-engine`, where it read as noise rather
/// than as "the selection filters to apply".
pub type SelectionPredicate = (String, Vec<(String, Predicate)>);

/// A typed SQL scalar literal carried by the structured clause variants
/// ([`Predicate::Interval`] / [`Predicate::Point`]).
///
/// [`ScalarValue::to_sql_literal`] produces exactly the literal text the
/// string-predicate path produces today (bare `Display` numbers, single-quoted
/// strings with embedded quotes doubled, `make_timestamp(us)` timestamps), so
/// a structured clause and its hand-written string form render byte-identical
/// SQL.
///
/// `PartialEq`/`Eq`/`Hash` are hand-written because of the `f64` payload:
/// floats compare and hash by bit pattern (`f64::to_bits`), which keeps the
/// derived `Eq + Hash` on [`QueryPlan`] sound (reflexive even for NaN; `0.0`
/// and `-0.0` are distinct, matching their distinct SQL literals).
#[derive(Debug, Clone)]
pub enum ScalarValue {
    /// A floating-point value — bare literal via Rust `Display` (`10`, `0.5`).
    Float(f64),
    /// An exact integer value — bare literal.
    Int(i64),
    /// An exact numeric SQL literal (e.g. high-precision `DECIMAL` or
    /// `UBIGINT` exceeding `i64::MAX`) emitted verbatim without `f64` rounding.
    RawNumber(String),
    /// A string / categorical value — single-quoted, embedded quotes doubled.
    Text(String),
    /// A naive-`TIMESTAMP` microsecond epoch — `make_timestamp(us)`.
    TimestampMicros(i64),
    /// A `TIMESTAMPTZ` UTC microsecond epoch.
    TimestampTzMicros(i64),
    /// A boolean: `TRUE` or `FALSE`.
    Bool(bool),
}

/// SQL for the `TIMESTAMPTZ` at `micros`, a SQL integer of microseconds since
/// 1970 in UTC. It is written as text with its offset, since `AT TIME ZONE` is
/// a function of an extension, which DuckDB would have to download first.
pub(crate) fn zoned_instant(micros: &str) -> String {
    format!("CAST(make_timestamp({micros})::VARCHAR || '+00' AS TIMESTAMPTZ)")
}

impl ScalarValue {
    /// Format as a SQL literal — the exact text the string-predicate path
    /// interpolates into its expression strings.
    #[must_use]
    pub fn to_sql_literal(&self) -> String {
        match self {
            Self::Float(n) => n.to_string(),
            Self::Int(i) => i.to_string(),
            Self::RawNumber(s) => s.clone(),
            Self::Text(s) => format!("'{}'", s.replace('\'', "''")),
            Self::TimestampMicros(us) => format!("make_timestamp({us})"),
            Self::TimestampTzMicros(us) => zoned_instant(&us.to_string()),
            Self::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        }
    }
}

impl PartialEq for ScalarValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Float(a), Self::Float(b)) => a.to_bits() == b.to_bits(),
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::RawNumber(a), Self::RawNumber(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::TimestampMicros(a), Self::TimestampMicros(b)) => a == b,
            (Self::TimestampTzMicros(a), Self::TimestampTzMicros(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for ScalarValue {}

impl Hash for ScalarValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Float(n) => n.to_bits().hash(state),
            Self::Int(i) | Self::TimestampMicros(i) | Self::TimestampTzMicros(i) => i.hash(state),
            Self::RawNumber(s) | Self::Text(s) => s.hash(state),
            Self::Bool(b) => b.hash(state),
        }
    }
}

/// The scale context a structured clause was produced under — how the brushed
/// axis maps data to pixels. Captured so a downstream consumer can derive
/// pixel-resolution binned columns from the clause; SQL emission ignores it
/// entirely.
#[derive(Debug, Clone)]
pub struct ScaleDescriptor {
    /// Scale transform kind — e.g. `"linear"`, `"band"`, `"time"`.
    pub kind: String,
    /// Data-space domain `[lo, hi]` of the axis, when continuous
    /// (a time axis carries its microsecond epochs as `f64`).
    pub domain: Option<(f64, f64)>,
    /// Pixel-space range `[lo, hi]` of the axis.
    pub range: Option<(f64, f64)>,
}

/// Bit-pattern equality for the `f64` pairs (`Eq`-sound; see [`ScalarValue`]).
fn pair_bits(pair: &Option<(f64, f64)>) -> Option<(u64, u64)> {
    pair.map(|(a, b)| (a.to_bits(), b.to_bits()))
}

impl PartialEq for ScaleDescriptor {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && pair_bits(&self.domain) == pair_bits(&other.domain)
            && pair_bits(&self.range) == pair_bits(&other.range)
    }
}

impl Eq for ScaleDescriptor {}

impl Hash for ScaleDescriptor {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.kind.hash(state);
        pair_bits(&self.domain).hash(state);
        pair_bits(&self.range).hash(state);
    }
}

/// Optional scale/pixel metadata on a structured clause. Optional end to end:
/// a producer that cannot supply it yet passes `None` and the clause is no
/// less valid — data-unit consumers work without it; pixel-resolution
/// consumers check for it and degrade gracefully.
#[derive(Debug, Clone, Default)]
pub struct ClauseMeta {
    /// The scale that mapped the gesture's pixels to this clause's data bounds.
    pub scale: Option<ScaleDescriptor>,
    /// The interactive-pixel granularity of the selection along its axis — how
    /// many screen pixels one selection step spans (`1.0` = per-pixel).
    pub pixel_size: Option<f64>,
}

impl PartialEq for ClauseMeta {
    fn eq(&self, other: &Self) -> bool {
        self.scale == other.scale
            && self.pixel_size.map(f64::to_bits) == other.pixel_size.map(f64::to_bits)
    }
}

impl Eq for ClauseMeta {}

impl Hash for ClauseMeta {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.scale.hash(state);
        self.pixel_size.map(f64::to_bits).hash(state);
    }
}

/// A predicate in the IR — used in `Filter` and selection compilation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Predicate {
    /// A raw SQL expression string (from AST, trusted content).
    Expr(String),
    /// A parameterised placeholder — renders as `?` in prepared mode.
    Param {
        name: String,
        /// Position of this `?` in the overall statement (0-indexed).
        placeholder_index: usize,
    },
    /// Conjunction — `AND` of sub-predicates. Empty → `TRUE`.
    And(Vec<Predicate>),
    /// Disjunction — `OR` of sub-predicates. Empty → `FALSE`.
    Or(Vec<Predicate>),
    /// Literal `TRUE`.
    True,
    /// Literal `FALSE`.
    False,
    /// A structured interval clause — `column` within `[lo, hi]`, both bounds
    /// inclusive. Renders exactly as its hand-written string form
    /// `And([Expr("col >= lo"), Expr("col <= hi")])` renders —
    /// `(col >= lo AND col <= hi)` — so substituting one for the other
    /// anywhere in a predicate tree emits byte-identical SQL. Unlike that
    /// string form, the column, bounds, and scale/pixel context stay
    /// machine-readable for downstream analysis. `column` is a trusted SQL
    /// expression, exactly like `Expr`.
    Interval {
        /// The column expression the interval constrains.
        column: String,
        /// Inclusive lower bound.
        lo: ScalarValue,
        /// Inclusive upper bound.
        hi: ScalarValue,
        /// Scale/pixel context, when the producer has it (optional end to end).
        meta: Option<ClauseMeta>,
    },
    /// A structured point/membership clause — `column` equal to one of
    /// `values`. Renders exactly as its hand-written string forms render: one
    /// value as `col = v` (a bare `Expr`), several as `(col = v1 OR col = v2)`
    /// (an `Or` of equalities), none as `FALSE` (the empty `Or`).
    Point {
        /// The column expression the membership tests.
        column: String,
        /// The selected values (equality members).
        values: Vec<ScalarValue>,
        /// Scale/pixel context, when the producer has it (optional end to end).
        meta: Option<ClauseMeta>,
    },
    /// Rows whose point falls in one of a set of cells of a grid laid over the
    /// plot's view: `x` and `y` are column names (quoted when rendered) and
    /// `cells` are indices as [`crate::regions::cell_index_sql`] defines them.
    /// Build it with [`Predicate::cells`], which sorts and deduplicates `cells`
    /// so two predicates over the same cells are equal
    /// (`cells_predicate_is_canonical` checks it).
    Cells {
        x: String,
        y: String,
        extent: GridExtent,
        cells: Vec<u32>,
    },
    /// Rows whose `fields` together equal one of `tuples`, a null (`None`)
    /// equalling a null. Every tuple has one value for each field. No tuples is
    /// `FALSE`, as for a rectangle drawn over no mark.
    PointSet {
        /// Trusted SQL expressions, as [`Predicate::Point`]'s column is.
        fields: Vec<String>,
        tuples: Vec<Vec<Option<ScalarValue>>>,
    },
    /// Rows whose `column` matches `text`, whatever the case of either.
    Match {
        column: String,
        method: MatchMethod,
        text: String,
    },
    /// Rows whose list `column` holds any, or all, of `values`.
    ListContains {
        column: String,
        how: ListMatch,
        values: Vec<ScalarValue>,
    },
}

impl Predicate {
    /// A [`Predicate::Cells`] with `cells` sorted and deduplicated, or `None`
    /// for an extent that [`crate::regions::region_grid_sql`] would also refuse.
    #[must_use]
    pub fn cells(x: &str, y: &str, extent: GridExtent, mut cells: Vec<u32>) -> Option<Self> {
        if !extent.is_usable() {
            return None;
        }
        cells.sort_unstable();
        cells.dedup();
        Some(Self::Cells {
            x: x.to_string(),
            y: y.to_string(),
            extent,
            cells,
        })
    }
}

impl fmt::Display for Predicate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Expr(s) => f.write_str(s),
            Self::Param { .. } => f.write_str("?"),
            Self::And(preds) => {
                if preds.is_empty() {
                    return f.write_str("TRUE");
                }
                let parts: Vec<String> = preds.iter().map(|p| format!("{p}")).collect();
                write!(f, "({})", parts.join(" AND "))
            }
            Self::Or(preds) => {
                if preds.is_empty() {
                    return f.write_str("FALSE");
                }
                let parts: Vec<String> = preds.iter().map(|p| format!("{p}")).collect();
                write!(f, "({})", parts.join(" OR "))
            }
            Self::True => f.write_str("TRUE"),
            Self::False => f.write_str("FALSE"),
            Self::Interval { column, lo, hi, .. } => write!(
                f,
                "({column} >= {} AND {column} <= {})",
                lo.to_sql_literal(),
                hi.to_sql_literal()
            ),
            Self::Point { column, values, .. } => match values.as_slice() {
                [] => f.write_str("FALSE"),
                [v] => write!(f, "{column} = {}", v.to_sql_literal()),
                vs => {
                    let parts: Vec<String> = vs
                        .iter()
                        .map(|v| format!("{column} = {}", v.to_sql_literal()))
                        .collect();
                    write!(f, "({})", parts.join(" OR "))
                }
            },
            Self::Cells {
                x,
                y,
                extent,
                cells,
            } => {
                if cells.is_empty() {
                    return f.write_str("FALSE");
                }
                // The range tests bound the scan to the view; the membership
                // test then picks the cells.
                let list: Vec<String> = cells.iter().map(u32::to_string).collect();
                write!(
                    f,
                    "({} AND {})",
                    crate::regions::in_extent_sql(x, y, extent),
                    format_args!(
                        "{} IN ({})",
                        crate::regions::cell_index_sql(x, y, extent),
                        list.join(", ")
                    )
                )
            }
            Self::PointSet { fields, tuples } => f.write_str(&point_set_sql(fields, tuples)),
            Self::Match {
                column,
                method,
                text,
            } => f.write_str(&match_sql(column, *method, text)),
            Self::ListContains {
                column,
                how,
                values,
            } => f.write_str(&list_sql(column, *how, values)),
        }
    }
}

/// Sort direction for `Order` clauses.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SortDir {
    Asc,
    Desc,
}

/// An aggregate function the mark lowerers emit as a typed call.
///
/// The variant set is scoped to what the lowerers actually produce today —
/// `COUNT`/`sum`/`avg`/`min`/`max` plus the linear-regression
/// sufficient-statistics family — and grows with the lowerers. A function
/// outside this set stays a raw string ([`AggregateExpr::Raw`]).
///
/// [`Self::sql_name`] pins the exact historical spelling of each function
/// (`COUNT` uppercase, everything else lowercase), so a typed call renders
/// byte-identically to the string the lowerers used to format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AggregateFunction {
    /// `COUNT` — `args == ["*"]` is count-star (row count); a column argument
    /// counts non-NULL values of that column.
    Count,
    Sum,
    Avg,
    Min,
    Max,
    /// `regr_slope(y, x)` — slope of the least-squares fit.
    RegrSlope,
    /// `regr_intercept(y, x)` — intercept of the least-squares fit.
    RegrIntercept,
    /// `regr_count(y, x)` — rows where both arguments are non-NULL.
    RegrCount,
    /// `regr_avgx(y, x)` — mean of the independent variable.
    RegrAvgx,
    /// `regr_sxx(y, x)` — sum of squared deviations of x.
    RegrSxx,
    /// `regr_sxy(y, x)` — sum of co-deviations of x and y.
    RegrSxy,
    /// `regr_syy(y, x)` — sum of squared deviations of y.
    RegrSyy,
}

impl AggregateFunction {
    /// The exact SQL spelling the string-formatting path has always emitted.
    /// `COUNT` is uppercase (the historical density/hexbin/cell form); every
    /// other function is lowercase. Changing a spelling here changes emitted
    /// SQL bytes — don't.
    #[must_use]
    pub fn sql_name(&self) -> &'static str {
        match self {
            Self::Count => "COUNT",
            Self::Sum => "sum",
            Self::Avg => "avg",
            Self::Min => "min",
            Self::Max => "max",
            Self::RegrSlope => "regr_slope",
            Self::RegrIntercept => "regr_intercept",
            Self::RegrCount => "regr_count",
            Self::RegrAvgx => "regr_avgx",
            Self::RegrSxx => "regr_sxx",
            Self::RegrSxy => "regr_sxy",
            Self::RegrSyy => "regr_syy",
        }
    }
}

/// A typed aggregate call — function identity and argument expressions carried
/// as data, not as unparsed text.
///
/// # The decomposition contract
///
/// This type exists so a later automatic pre-aggregation pass can decompose an
/// aggregate into sufficient statistics over the cells of a derived cube
/// (global `sum` = sum of per-cell sums; `avg` = summed sums over summed
/// counts; `min`/`max` = min/max of per-cell extrema; the `regr_*` family from
/// per-cell moment sums). What that pass needs, and what this type guarantees:
///
/// - **`func` is an enum**, so decomposability is a `match`, not a string
///   parse.
/// - **`args` are individually addressable expressions** (each element is
///   trusted raw SQL, exactly like [`Predicate::Expr`]; `["*"]` is
///   count-star), so the derivation can re-aggregate the same argument
///   expression at cube-cell grain.
/// - **`filter`**, when present, is the predicate text of a
///   `FILTER (WHERE …)` clause and must propagate onto *every* statistic the
///   aggregate decomposes into.
/// - **`cast` / `alias` are carried, not interpreted** — they reproduce
///   today's emission byte-exactly ([`Display`](fmt::Display) renders
///   `CAST(func(args) FILTER (WHERE …) AS cast) AS alias`, omitting the
///   absent parts) and the output column keeps its name across a rewrite.
///
/// An expression that does not fit this shape stays an
/// [`AggregateExpr::Raw`] string: opaque to analysis, which simply bails
/// derivation for that query and falls back to the direct query — the
/// designed fallback, not a failure.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AggregateCall {
    /// The aggregate function.
    pub func: AggregateFunction,
    /// Argument expressions, in call order. Each is a trusted SQL expression
    /// (typically a quoted column like `"delay"`); `["*"]` is count-star.
    pub args: Vec<String>,
    /// `FILTER (WHERE …)` predicate text, when present. No lowerer emits one
    /// today; the field is carried for derivation, which must propagate it
    /// onto every decomposed statistic.
    pub filter: Option<String>,
    /// `CAST(… AS <this>)` wrapped around the call (e.g. `DOUBLE`), when
    /// present.
    pub cast: Option<String>,
    /// Output alias — the exact text after ` AS `, including any quoting
    /// (`__bf_count`, `"score"`, `slope`).
    pub alias: Option<String>,
}

impl fmt::Display for AggregateCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut call = format!("{}({})", self.func.sql_name(), self.args.join(", "));
        if let Some(pred) = &self.filter {
            call = format!("{call} FILTER (WHERE {pred})");
        }
        if let Some(ty) = &self.cast {
            call = format!("CAST({call} AS {ty})");
        }
        f.write_str(&call)?;
        if let Some(alias) = &self.alias {
            write!(f, " AS {alias}")?;
        }
        Ok(())
    }
}

/// One aggregate output expression in an [`QueryPlan::Aggregation`] /
/// [`QueryPlan::AggregateScalar`] — either a typed, analyzable call or the
/// raw-string escape hatch.
///
/// The two forms render identically wherever both can express the same SQL
/// (see [`AggregateCall`]'s `Display`), so migrating a lowerer from `Raw` to
/// `Call` never changes emitted bytes — only what downstream analysis can see.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AggregateExpr {
    /// A raw SQL expression string, rendered verbatim. The escape hatch for
    /// anything unanalyzable (or not yet analyzed) — e.g. hexbin's
    /// constant-per-group geometry columns, which are scalar expressions, not
    /// aggregate calls. Derivation treats `Raw` as opaque and bails to the
    /// direct query.
    Raw(String),
    /// A typed aggregate call — see [`AggregateCall`] for the contract.
    Call(AggregateCall),
}

impl fmt::Display for AggregateExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Raw(s) => f.write_str(s),
            Self::Call(call) => write!(f, "{call}"),
        }
    }
}

impl From<String> for AggregateExpr {
    fn from(raw: String) -> Self {
        Self::Raw(raw)
    }
}

impl From<&str> for AggregateExpr {
    fn from(raw: &str) -> Self {
        Self::Raw(raw.to_string())
    }
}

/// A typed intermediate representation for DuckDB query emission.
///
/// Variants compose via `Box<QueryPlan>` nesting — a `Filter` wraps its
/// `input` source, a `Projection` wraps its input, etc.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QueryPlan {
    /// Leaf node referencing a named view (from the DDL).
    Source { table: String },

    /// A constant single-row select with no `FROM` — the minimal named
    /// dataless-mark pathway (hexgrid). Renders `SELECT <columns>`, yielding one
    /// row so a decorative mark that draws from the plot extent (not data) still
    /// produces a batch and is not skipped downstream.
    Singleton {
        /// Column expressions (e.g. `"1 AS __bf_hexgrid"`).
        columns: Vec<String>,
    },

    /// Inline row literals carried directly on a mark (`data: [{ ... }]`).
    /// Renders `SELECT * FROM (VALUES (...), ...) AS _i("col1", ...)`, so a
    /// mark carrying its own literal rows (such as annotation labels) executes
    /// through the same batch and channel pipeline as a named table.
    InlineRows {
        /// Unquoted column names, in table order.
        columns: Vec<String>,
        /// Pre-formatted SQL literal expressions for each row, matching `columns`.
        rows: Vec<Vec<String>>,
    },

    /// `WHERE` clause with a predicate tree.
    Filter {
        input: Box<QueryPlan>,
        predicate: Predicate,
    },

    /// `SELECT` column list.
    Projection {
        input: Box<QueryPlan>,
        /// Column expressions (e.g. `"x"`, `"SUM(y)"`, `"*"`).
        columns: Vec<String>,
    },

    /// The input's columns and some worked out from them:
    /// `SELECT source.*, <columns> FROM (<input>) AS source`.
    ///
    /// The alias is part of the contract. A channel's SQL may write
    /// `source.Symbol`, as published Mosaic specs do.
    Compute {
        input: Box<QueryPlan>,
        /// Each `<expression> AS <name>`.
        columns: Vec<String>,
        /// Whether a column reads the rows around it. A selection then goes
        /// beneath this node, so that a window covers the rows it keeps.
        windowed: bool,
    },

    /// `GROUP BY` with aggregate expressions.
    Aggregation {
        input: Box<QueryPlan>,
        /// Group-by column expressions.
        group_by: Vec<String>,
        /// Aggregate output expressions — typed calls where the lowerer's
        /// output is analyzable ([`AggregateExpr::Call`]), raw strings
        /// otherwise ([`AggregateExpr::Raw`], e.g. `"SUM(y) AS total"`).
        aggregates: Vec<AggregateExpr>,
    },

    /// Scalar aggregation — produces a single row, no `GROUP BY`.
    ///
    /// Renders as `SELECT <aggregates> FROM (<input>)`. Used for
    /// regression statistics (regr_slope, regr_intercept, ...) where
    /// the output is a single row of summary statistics.
    AggregateScalar {
        input: Box<QueryPlan>,
        /// Aggregate output expressions — same convention as the
        /// [`QueryPlan::Aggregation`] `aggregates` field (e.g. a typed
        /// `regr_slope("y", "x") AS slope` call).
        aggregates: Vec<AggregateExpr>,
    },

    /// Binning via `width_bucket()` or `CASE` expression.
    Bin {
        input: Box<QueryPlan>,
        /// The column to bin.
        column: String,
        /// Bin width (or bucket count) as a SQL-safe string representation.
        /// Stored as string to preserve `Eq + Hash` on `QueryPlan`.
        width: String,
        /// Alias for the binned column.
        alias: String,
    },

    /// `ORDER BY` clause.
    Order {
        input: Box<QueryPlan>,
        /// (column_expr, direction) pairs.
        keys: Vec<(String, SortDir)>,
    },

    /// The rows of the top `limit` bands, bands ordered by the total of their
    /// rows: what `sort: { y: -x, limit: n }` asks of a bar that stacks the
    /// rows sharing a category. An `ORDER BY` and `LIMIT` over the rows would
    /// rank a band by its largest row and cut a stack short.
    ///
    /// Rows keep their order within a band, and a tie between two totals is
    /// broken by the band. The totals are measured on `input`, so a selection
    /// belongs beneath this node.
    RankBands {
        input: Box<QueryPlan>,
        /// The band column, quoted.
        band: String,
        /// The column added up, quoted.
        value: String,
        dir: SortDir,
        /// How many bands to keep, when a `limit:` was written.
        limit: Option<usize>,
    },

    /// `LIMIT` / `OFFSET` clause.
    Limit {
        input: Box<QueryPlan>,
        limit: usize,
        offset: Option<usize>,
    },

    /// A **pushed-down deterministic sample**: keep one row in `modulus`,
    /// chosen by a hash of the row's own bytes.
    ///
    /// Renders `SELECT * FROM ({inner}) AS _s WHERE hash(_s) % {modulus} = 0`.
    /// Three properties, each load-bearing rather than incidental:
    ///
    /// - **Pushed down, not truncated.** It is a predicate DuckDB evaluates, so
    ///   the rows never cross the seam. Dropping Arrow batches after the fact
    ///   would cut the drawn primitive count and leave the memory cost intact.
    /// - **Row-determined.** `hash` over the row's values means the surviving
    ///   set does not depend on scan order, on how many rows reached the
    ///   operator, or on a seed. A drag cannot reshuffle which points are
    ///   drawn; the sample changes only when the rows do. `TABLESAMPLE
    ///   reservoir` and seeded `bernoulli` both fail this — measured against
    ///   the linked DuckDB in `brightfield-engine`'s `sample_determinism`
    ///   tests, not assumed.
    /// - **`modulus` MUST be a power of two,** and that is not stylistic.
    ///   Power-of-two moduli NEST: every row kept at `% 8 = 0` is also kept at
    ///   `% 4 = 0`, so halving the modulus can only ADD points and a later
    ///   change of sample rate densifies the picture rather than reshuffling
    ///   it. Any other modulus forecloses that permanently. Construct through
    ///   [`SampleRate`], which is the only thing that can produce one.
    Sample {
        input: Box<QueryPlan>,
        /// The power-of-two modulus; one row in `modulus` survives.
        modulus: u32,
        /// The column whose rows are kept or left out together, for an area
        /// whose series stack: `hash(_s."<column>")` stands in for `hash(_s)`,
        /// so one value in `modulus` survives, with the rows that hold it.
        whole: Option<String>,
    },

    /// The rows of `input` added up over a grid of pixel-sized cells, one row
    /// for each cell that is not empty ([`crate::pixel_grid`]).
    ///
    /// It aggregates, so a selection narrows `input`; a range it sets on the
    /// grid's own columns moves the ends of the grid instead.
    PixelGrid {
        input: Box<QueryPlan>,
        grid: Box<crate::pixel_grid::PixelGrid>,
    },

    /// Each row of a table of shapes, with the grouped rows that match it
    /// attached: `SELECT s.<shape_columns>, a.<values> FROM <shapes> AS s LEFT
    /// JOIN (<input>) AS a ON s.<shapes_key> = a.<key>`.
    ///
    /// The shapes come first, so a shape no row matches is still in the result
    /// with null values, and a group whose key matches no shape is not. `input`
    /// is the aggregation that groups the rows by `key`; a selection narrows
    /// the rows inside it, so it moves the values and never the shapes.
    AttachShapes {
        /// The grouped rows, one per `key`.
        input: Box<QueryPlan>,
        /// The table of shapes.
        shapes: String,
        /// The column of `shapes` that `key` matches.
        shapes_key: String,
        /// The column of `input` that names its shape.
        key: String,
        /// Columns of `shapes` carried into the result, by name.
        shape_columns: Vec<String>,
        /// A condition on `shapes` that leaves some shapes out, as SQL over
        /// the shapes' own columns; `None` leaves the shapes unfiltered.
        shapes_filter: Option<String>,
        /// Columns of `input` carried into the result, as the SQL that names
        /// them there (an aggregate's alias, such as `__bf_count` or `"sales"`).
        values: Vec<String>,
    },
}

impl QueryPlan {
    /// This plan with each named source replaced where `leaf` gives another
    /// plan for it, and each piece of SQL text replaced where `text` gives
    /// another text.
    #[must_use]
    pub(crate) fn map_leaves_and_text(
        self,
        leaf: &dyn Fn(&str) -> Option<QueryPlan>,
        text: &dyn Fn(&str) -> Option<String>,
    ) -> QueryPlan {
        let inner = |input: Box<QueryPlan>| Box::new(input.map_leaves_and_text(leaf, text));
        let one = |sql: String| text(&sql).unwrap_or(sql);
        let all = |sql: Vec<String>| sql.into_iter().map(one).collect::<Vec<_>>();
        let aggregates = |exprs: Vec<AggregateExpr>| {
            exprs
                .into_iter()
                .map(|expr| match expr {
                    AggregateExpr::Raw(sql) => AggregateExpr::Raw(one(sql)),
                    AggregateExpr::Call(call) => AggregateExpr::Call(AggregateCall {
                        args: all(call.args),
                        filter: call.filter.map(one),
                        ..call
                    }),
                })
                .collect::<Vec<_>>()
        };
        match self {
            Self::Source { table } => leaf(&table).unwrap_or(Self::Source { table }),
            Self::Singleton { columns } => Self::Singleton {
                columns: all(columns),
            },
            // Literals written in the spec: they read no table and no column.
            Self::InlineRows { .. } => self,
            Self::Filter { input, predicate } => Self::Filter {
                input: inner(input),
                predicate: match predicate {
                    Predicate::Expr(sql) => Predicate::Expr(one(sql)),
                    other => other,
                },
            },
            Self::Projection { input, columns } => Self::Projection {
                input: inner(input),
                columns: all(columns),
            },
            Self::Compute {
                input,
                columns,
                windowed,
            } => Self::Compute {
                input: inner(input),
                columns: all(columns),
                windowed,
            },
            Self::Aggregation {
                input,
                group_by,
                aggregates: exprs,
            } => Self::Aggregation {
                input: inner(input),
                group_by: all(group_by),
                aggregates: aggregates(exprs),
            },
            Self::AggregateScalar {
                input,
                aggregates: exprs,
            } => Self::AggregateScalar {
                input: inner(input),
                aggregates: aggregates(exprs),
            },
            Self::Bin {
                input,
                column,
                width,
                alias,
            } => Self::Bin {
                input: inner(input),
                column,
                width,
                alias,
            },
            Self::Order { input, keys } => Self::Order {
                input: inner(input),
                keys,
            },
            Self::RankBands {
                input,
                band,
                value,
                dir,
                limit,
            } => Self::RankBands {
                input: inner(input),
                band,
                value,
                dir,
                limit,
            },
            Self::Limit {
                input,
                limit,
                offset,
            } => Self::Limit {
                input: inner(input),
                limit,
                offset,
            },
            Self::PixelGrid { input, grid } => Self::PixelGrid {
                input: inner(input),
                grid: Box::new(crate::pixel_grid::PixelGrid {
                    rows: inner(grid.rows),
                    ..*grid
                }),
            },
            Self::Sample {
                input,
                modulus,
                whole,
            } => Self::Sample {
                input: inner(input),
                modulus,
                whole,
            },
            Self::AttachShapes {
                input,
                shapes,
                shapes_key,
                key,
                shape_columns,
                shapes_filter,
                values,
            } => Self::AttachShapes {
                input: inner(input),
                shapes,
                shapes_key,
                key,
                shape_columns,
                shapes_filter,
                values,
            },
        }
    }
}

/// A sample rate that can only be a power of two.
///
/// Stored as the exponent, so the invariant [`QueryPlan::Sample`] depends on is
/// unrepresentable-if-wrong rather than asserted. `SampleRate::from_modulus`
/// exists for the CLI, and rejects anything that is not a power of two instead
/// of rounding — a silently rounded rate would make the nesting guarantee true
/// while the operator's stated rate was false.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SampleRate {
    exponent: u32,
}

impl SampleRate {
    /// The largest modulus that stays inside `u32`, and therefore the largest
    /// exponent [`Self::from_exponent`] accepts.
    pub const MAX_EXPONENT: u32 = 31;

    /// A rate of `1 / 2^exponent`. `exponent = 0` is "keep everything", which
    /// is a legal rate and renders as a clause that keeps every row — callers
    /// that mean "do not sample at all" pass `None`, not this.
    #[must_use]
    pub fn from_exponent(exponent: u32) -> Option<Self> {
        (exponent <= Self::MAX_EXPONENT).then_some(Self { exponent })
    }

    /// A rate from the modulus itself. `None` unless `modulus` is a power of
    /// two in `1..=2^31`.
    #[must_use]
    pub fn from_modulus(modulus: u32) -> Option<Self> {
        modulus
            .is_power_of_two()
            .then(|| Self {
                exponent: modulus.trailing_zeros(),
            })
            .filter(|r| r.exponent <= Self::MAX_EXPONENT)
    }

    /// The modulus this rate renders with — always a power of two.
    #[must_use]
    pub fn modulus(self) -> u32 {
        1u32 << self.exponent
    }

    /// The exponent, for callers that need to compare or step rates.
    #[must_use]
    pub fn exponent(self) -> u32 {
        self.exponent
    }
}

impl QueryPlan {
    /// Compute a structural hash that excludes bound parameter values.
    ///
    /// `?` placeholder positions are included in the hash; their current
    /// runtime values are not. Two plans differing only in scalar param
    /// values produce identical structural hashes.
    pub fn hash_structural(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_variant_constructs() {
        let plan = QueryPlan::Source {
            table: "flights".to_string(),
        };
        assert!(format!("{plan:?}").contains("flights"));
    }

    #[test]
    fn filter_variant_constructs() {
        let plan = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            predicate: Predicate::Expr("x > 1".to_string()),
        };
        assert!(format!("{plan:?}").contains("Filter"));
    }

    #[test]
    fn all_variants_construct() {
        let src = QueryPlan::Source {
            table: "t".to_string(),
        };
        let _filter = QueryPlan::Filter {
            input: Box::new(src.clone()),
            predicate: Predicate::True,
        };
        let _proj = QueryPlan::Projection {
            input: Box::new(src.clone()),
            columns: vec!["x".to_string()],
        };
        let _agg = QueryPlan::Aggregation {
            input: Box::new(src.clone()),
            group_by: vec!["x".to_string()],
            aggregates: vec![AggregateExpr::Raw("SUM(y)".to_string())],
        };
        let _bin = QueryPlan::Bin {
            input: Box::new(src.clone()),
            column: "x".to_string(),
            width: "10".to_string(),
            alias: "x_bin".to_string(),
        };
        let _order = QueryPlan::Order {
            input: Box::new(src.clone()),
            keys: vec![("x".to_string(), SortDir::Asc)],
        };
        let _limit = QueryPlan::Limit {
            input: Box::new(src),
            limit: 100,
            offset: Some(10),
        };
    }

    #[test]
    fn hash_stability() {
        let plan_a = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            predicate: Predicate::Expr("x > 1".to_string()),
        };
        let plan_b = plan_a.clone();
        assert_eq!(plan_a.hash_structural(), plan_b.hash_structural());
    }

    #[test]
    fn selection_resolution_from_ast() {
        use brightfield_spec::vocab::SelectionResolution as AstRes;
        assert_eq!(
            SelectionResolution::from(AstRes::Crossfilter),
            SelectionResolution::Crossfilter
        );
        assert_eq!(
            SelectionResolution::from(AstRes::Union),
            SelectionResolution::Union
        );
    }

    #[test]
    fn predicate_display_expr() {
        let p = Predicate::Expr("x > 1".to_string());
        assert_eq!(format!("{p}"), "x > 1");
    }

    #[test]
    fn predicate_display_param() {
        let p = Predicate::Param {
            name: "lo".to_string(),
            placeholder_index: 0,
        };
        assert_eq!(format!("{p}"), "?");
    }

    #[test]
    fn predicate_display_and() {
        let p = Predicate::And(vec![
            Predicate::Expr("x > 1".to_string()),
            Predicate::Expr("x < 10".to_string()),
        ]);
        assert_eq!(format!("{p}"), "(x > 1 AND x < 10)");
    }

    #[test]
    fn predicate_display_or() {
        let p = Predicate::Or(vec![
            Predicate::Expr("a = 1".to_string()),
            Predicate::Expr("b = 2".to_string()),
        ]);
        assert_eq!(format!("{p}"), "(a = 1 OR b = 2)");
    }

    #[test]
    fn predicate_empty_and_is_true() {
        assert_eq!(format!("{}", Predicate::And(vec![])), "TRUE");
    }

    #[test]
    fn predicate_empty_or_is_false() {
        assert_eq!(format!("{}", Predicate::Or(vec![])), "FALSE");
    }

    #[test]
    fn hash_structural_same_structure_same_hash() {
        let plan_a = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            predicate: Predicate::Param {
                name: "lo".to_string(),
                placeholder_index: 0,
            },
        };
        // Same structure, same param name/position — should hash identically
        let plan_b = plan_a.clone();
        assert_eq!(plan_a.hash_structural(), plan_b.hash_structural());
    }

    #[test]
    fn hash_structural_different_structure_different_hash() {
        let plan_a = QueryPlan::Source {
            table: "t".to_string(),
        };
        let plan_b = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            predicate: Predicate::True,
        };
        assert_ne!(plan_a.hash_structural(), plan_b.hash_structural());
    }

    // --- structured clause variants (Interval / Point) ---

    fn hash_of(p: &Predicate) -> u64 {
        let mut h = DefaultHasher::new();
        p.hash(&mut h);
        h.finish()
    }

    /// Every ScalarValue variant formats the exact literal text the
    /// string-predicate path interpolates (bare Display numbers, quoted +
    /// doubled strings, make_timestamp forms).
    #[test]
    fn scalar_value_literals_match_string_path_formatting() {
        assert_eq!(ScalarValue::Float(10.0).to_sql_literal(), "10");
        assert_eq!(ScalarValue::Float(0.5).to_sql_literal(), "0.5");
        assert_eq!(ScalarValue::Int(42).to_sql_literal(), "42");
        assert_eq!(
            ScalarValue::Text("O'Hara".to_string()).to_sql_literal(),
            "'O''Hara'"
        );
        assert_eq!(
            ScalarValue::TimestampMicros(1_700_000_000_000_000).to_sql_literal(),
            "make_timestamp(1700000000000000)"
        );
        assert_eq!(
            ScalarValue::TimestampTzMicros(1_700_000_000_000_000).to_sql_literal(),
            "CAST(make_timestamp(1700000000000000)::VARCHAR || '+00' AS TIMESTAMPTZ)"
        );
    }

    /// Float equality/hashing is by bit pattern: reflexive for NaN (Eq-sound
    /// inside the derived Eq on QueryPlan) and distinguishing 0.0 from -0.0
    /// (their SQL literals differ).
    #[test]
    fn scalar_value_float_bitwise_eq_and_hash() {
        let nan_a = ScalarValue::Float(f64::NAN);
        let nan_b = ScalarValue::Float(f64::NAN);
        assert_eq!(nan_a, nan_b, "NaN == NaN by bit pattern (Eq reflexivity)");
        assert_ne!(
            ScalarValue::Float(0.0),
            ScalarValue::Float(-0.0),
            "0.0 and -0.0 are distinct values with distinct literals"
        );
        assert_ne!(
            ScalarValue::Int(5),
            ScalarValue::TimestampMicros(5),
            "same payload, different variant: not equal"
        );
    }

    /// Display of a structured Interval is byte-identical to the Display of
    /// its hand-written string form (the two-clause And).
    #[test]
    fn interval_display_matches_string_form() {
        let structured = Predicate::Interval {
            column: "speed".to_string(),
            lo: ScalarValue::Float(10.0),
            hi: ScalarValue::Float(90.0),
            meta: None,
        };
        let string_form = Predicate::And(vec![
            Predicate::Expr("speed >= 10".to_string()),
            Predicate::Expr("speed <= 90".to_string()),
        ]);
        assert_eq!(format!("{structured}"), format!("{string_form}"));
        assert_eq!(format!("{structured}"), "(speed >= 10 AND speed <= 90)");
    }

    /// Display of a structured Point matches its string forms across all three
    /// cardinalities: none → FALSE (empty Or), one → the bare equality Expr,
    /// several → the Or of equalities.
    #[test]
    fn point_display_matches_string_forms() {
        let none = Predicate::Point {
            column: "sport".to_string(),
            values: vec![],
            meta: None,
        };
        assert_eq!(format!("{none}"), format!("{}", Predicate::Or(vec![])));

        let one = Predicate::Point {
            column: "sport".to_string(),
            values: vec![ScalarValue::Text("Athletics".to_string())],
            meta: None,
        };
        assert_eq!(
            format!("{one}"),
            format!("{}", Predicate::Expr("sport = 'Athletics'".to_string()))
        );

        let many = Predicate::Point {
            column: "sport".to_string(),
            values: vec![
                ScalarValue::Text("Athletics".to_string()),
                ScalarValue::Text("Rowing".to_string()),
            ],
            meta: None,
        };
        let string_form = Predicate::Or(vec![
            Predicate::Expr("sport = 'Athletics'".to_string()),
            Predicate::Expr("sport = 'Rowing'".to_string()),
        ]);
        assert_eq!(format!("{many}"), format!("{string_form}"));
        assert_eq!(
            format!("{many}"),
            "(sport = 'Athletics' OR sport = 'Rowing')"
        );
    }

    /// Metadata is carried (participating in Eq/Hash — two clauses differing
    /// only in scale context are different values) but never rendered.
    #[test]
    fn clause_meta_participates_in_identity_but_not_display() {
        let meta = ClauseMeta {
            scale: Some(ScaleDescriptor {
                kind: "linear".to_string(),
                domain: Some((0.0, 100.0)),
                range: Some((40.0, 340.0)),
            }),
            pixel_size: Some(1.0),
        };
        let with_meta = Predicate::Interval {
            column: "x".to_string(),
            lo: ScalarValue::Float(3.0),
            hi: ScalarValue::Float(7.0),
            meta: Some(meta),
        };
        let without_meta = Predicate::Interval {
            column: "x".to_string(),
            lo: ScalarValue::Float(3.0),
            hi: ScalarValue::Float(7.0),
            meta: None,
        };
        assert_ne!(with_meta, without_meta, "meta is part of the clause value");
        assert_ne!(hash_of(&with_meta), hash_of(&without_meta));
        assert_eq!(
            format!("{with_meta}"),
            format!("{without_meta}"),
            "meta never leaks into the rendered SQL"
        );
        assert_eq!(
            with_meta,
            with_meta.clone(),
            "clone preserves meta identity"
        );
    }

    // --- typed aggregates (AggregateExpr / AggregateCall) ---

    fn call(
        func: AggregateFunction,
        args: &[&str],
        cast: Option<&str>,
        alias: Option<&str>,
    ) -> AggregateCall {
        AggregateCall {
            func,
            args: args.iter().map(ToString::to_string).collect(),
            filter: None,
            cast: cast.map(ToString::to_string),
            alias: alias.map(ToString::to_string),
        }
    }

    /// Every typed-call shape a lowerer emits today renders byte-identically
    /// to the string it used to format — the byte-stability contract at the
    /// single-expression level.
    #[test]
    fn aggregate_call_renders_historical_strings() {
        // density / hexbin / cell count-star.
        assert_eq!(
            call(
                AggregateFunction::Count,
                &["*"],
                Some("DOUBLE"),
                Some("__bf_count")
            )
            .to_string(),
            "CAST(COUNT(*) AS DOUBLE) AS __bf_count"
        );
        // hexbin / cell column aggregate aliased to its source column.
        assert_eq!(
            call(
                AggregateFunction::Avg,
                &["\"score\""],
                Some("DOUBLE"),
                Some("\"score\"")
            )
            .to_string(),
            "CAST(avg(\"score\") AS DOUBLE) AS \"score\""
        );
        // regression sufficient statistics (two-argument family, no cast).
        assert_eq!(
            call(
                AggregateFunction::RegrSlope,
                &["\"height\"", "\"weight\""],
                None,
                Some("slope")
            )
            .to_string(),
            "regr_slope(\"height\", \"weight\") AS slope"
        );
        // regression data extents (cast, plain alias).
        assert_eq!(
            call(
                AggregateFunction::Min,
                &["\"weight\""],
                Some("DOUBLE"),
                Some("x_min")
            )
            .to_string(),
            "CAST(min(\"weight\") AS DOUBLE) AS x_min"
        );
        // bare call: no cast, no alias.
        assert_eq!(
            call(AggregateFunction::Sum, &["\"y\""], None, None).to_string(),
            "sum(\"y\")"
        );
    }

    /// A FILTER clause renders inside the CAST (it attaches to the aggregate
    /// call itself) and before the alias.
    #[test]
    fn aggregate_call_renders_filter_clause() {
        let mut c = call(
            AggregateFunction::Sum,
            &["\"y\""],
            Some("DOUBLE"),
            Some("total"),
        );
        c.filter = Some("\"y\" > 0".to_string());
        assert_eq!(
            c.to_string(),
            "CAST(sum(\"y\") FILTER (WHERE \"y\" > 0) AS DOUBLE) AS total"
        );
        let mut bare = call(AggregateFunction::Count, &["*"], None, Some("n"));
        bare.filter = Some("\"ok\"".to_string());
        assert_eq!(bare.to_string(), "COUNT(*) FILTER (WHERE \"ok\") AS n");
    }

    /// Raw is a verbatim pass-through, and the From impls build it.
    #[test]
    fn aggregate_expr_raw_passthrough() {
        let raw: AggregateExpr = "SUM(y) AS total".into();
        assert_eq!(raw.to_string(), "SUM(y) AS total");
        assert_eq!(raw, AggregateExpr::Raw("SUM(y) AS total".to_string()));
        let owned: AggregateExpr = String::from("COUNT(*)").into();
        assert_eq!(owned.to_string(), "COUNT(*)");
    }

    /// A typed call and the raw string that renders the same SQL are
    /// DIFFERENT IR values (analysis can tell them apart) even though their
    /// rendered bytes are identical.
    #[test]
    fn aggregate_expr_typed_and_raw_render_same_but_differ() {
        let typed = AggregateExpr::Call(call(
            AggregateFunction::Count,
            &["*"],
            Some("DOUBLE"),
            Some("__bf_count"),
        ));
        let raw = AggregateExpr::Raw("CAST(COUNT(*) AS DOUBLE) AS __bf_count".to_string());
        assert_eq!(typed.to_string(), raw.to_string(), "same rendered bytes");
        assert_ne!(typed, raw, "different IR values");
        let mut h1 = DefaultHasher::new();
        let mut h2 = DefaultHasher::new();
        typed.hash(&mut h1);
        raw.hash(&mut h2);
        assert_ne!(h1.finish(), h2.finish(), "hash follows the IR value");
    }

    /// A plan whose aggregates are typed still hashes structurally, and the
    /// hash moves when the aggregate value changes.
    #[test]
    fn hash_structural_covers_typed_aggregates() {
        let plan = |alias: &str| QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            group_by: vec!["\"x\"".to_string()],
            aggregates: vec![AggregateExpr::Call(call(
                AggregateFunction::Sum,
                &["\"y\""],
                None,
                Some(alias),
            ))],
        };
        assert_eq!(plan("a").hash_structural(), plan("a").hash_structural());
        assert_ne!(plan("a").hash_structural(), plan("b").hash_structural());
    }

    /// A QueryPlan containing a structured clause still hashes structurally
    /// (the derived Eq + Hash stay sound with the f64 payloads).
    #[test]
    fn hash_structural_covers_structured_clauses() {
        let plan = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source {
                table: "t".to_string(),
            }),
            predicate: Predicate::Interval {
                column: "x".to_string(),
                lo: ScalarValue::Float(1.5),
                hi: ScalarValue::Float(2.5),
                meta: None,
            },
        };
        assert_eq!(plan.hash_structural(), plan.clone().hash_structural());
    }
}
