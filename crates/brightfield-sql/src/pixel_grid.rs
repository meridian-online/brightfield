//! Marks drawn as a grid of pixel-sized cells over the plot: `denseLine`, which
//! adds up the lines that cross each cell, `rasterTile`, which counts the rows
//! that fall in it, and a `raster`, `heatmap`, `contour` or `density` whose file
//! sizes or groups its cells ([`density_in_pixels`]).
//!
//! Each query follows Mosaic's own: the same bins, the same line steps and the
//! same normalisation. They return one row for each cell that holds anything,
//! as whole numbers counted from the low end of each axis, beside the two ends
//! of each axis in the column's own type, so a date axis stays one. Ends the plot
//! rounds come back as numbers.

use brightfield_spec::ast::{MarkData, SpecValue, ValueOrParamRef};
use brightfield_spec::layout::{
    density_groups, density_in_pixels, density_option_takes, grid_defaults, DomainReading,
    PlotAxis, ScaleType, FILLING_WORDS,
};
use brightfield_spec::vocab::{is_colour_literal, MarkKind};

use crate::error::EmitError;
use crate::ir::{Predicate, QueryPlan, ScalarValue};
use crate::lower::{
    apply_data_filter, bin_space_expr, quoted_name, LowerCtx, MarkLower, FALLBACK_PLOT_PX,
};
use brightfield_spec::ast::Mark;

/// The low and high ends of the grid on x, in the column's own type.
pub const GRID_X_ENDS: [&str; 2] = ["__bf_grid_x0", "__bf_grid_x1"];
/// The low and high ends of the grid on y, in the column's own type.
pub const GRID_Y_ENDS: [&str; 2] = ["__bf_grid_y0", "__bf_grid_y1"];
/// How many cells the grid has across and up.
pub const GRID_SIZE: [&str; 2] = ["__bf_grid_nx", "__bf_grid_ny"];
/// Which cell a row is, across from the low end of x and up from that of y.
pub const GRID_CELL: [&str; 2] = ["__bf_grid_i", "__bf_grid_j"];

/// What a cell's own rows come to where the mark sums them up, in the type the
/// summary has: a number, or the name that stands for the cell.
pub const GRID_VALUE: &str = "__bf_grid_value";

/// The word that asks for a cell's density where a column's name would go.
pub const DENSITY: &str = "density";

/// The most cells on one side. A grid is drawn as one picture, and this is well
/// past the pixels of any plot.
const MOST_CELLS: u32 = 4096;

/// One axis of a [`PixelGrid`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GridAxis {
    /// The column, quoted.
    pub column: String,
    /// What a calculated column is calculated from, as a selection's range on it
    /// names it. `None` for a column of the table.
    pub calculated: Option<String>,
    /// The two ends as SQL, where the plot or a selection sets them; the
    /// column's own least and greatest values otherwise.
    pub ends: Option<(String, String)>,
    /// Whether the column's own least and greatest values are rounded outward,
    /// as `xNice` and `yNice` ask. Ends that are set are left as they are.
    pub nice: bool,
    /// Whether the axis has a place for numbers above zero alone, as a log one
    /// does, so that its ends are taken from those.
    pub above_zero: bool,
    /// How many cells it has, as SQL.
    pub cells: String,
    /// The plot's scale over `{}`, a number: the space the cells are even in.
    pub space: String,
}

/// What each cell of a [`PixelGrid`] adds up.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GridCells {
    /// The lines that cross it, one line for each value of `series`.
    Lines {
        /// The columns that tell one line from another, quoted.
        series: Vec<String>,
        /// Whether a line adds one to each column of cells it crosses, however
        /// steep it is there, as SQL.
        normalize: String,
    },
    /// The rows that fall in it.
    Points {
        /// The column added up in place of counting rows, quoted.
        weight: Option<String>,
        /// Whether a row is shared among the four cells nearest it, as SQL.
        linear: String,
        /// Where the cells are counted from on x and on y, as SQL.
        origin: [String; 2],
        /// The summary of a cell's rows it holds in place of adding them up, as
        /// SQL over the input's columns. Such a row is in one cell, whatever
        /// `linear` says.
        value: Option<String>,
    },
}

/// A grid of cells over two columns. See the module documentation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PixelGrid {
    /// The horizontal axis.
    pub x: GridAxis,
    /// The vertical axis.
    pub y: GridAxis,
    /// The rows the axes' ends are taken from: the mark's rows before any
    /// selection, so the grid holds still while one moves.
    pub rows: Box<QueryPlan>,
    /// The columns that each have a grid of their own, quoted.
    pub groups: Vec<String>,
    /// How much less than its cells an axis is measured by: 1 gives the
    /// greatest value a cell of its own. As SQL.
    pub pad: String,
    /// What each cell adds up.
    pub cells: GridCells,
}

impl GridAxis {
    /// The column's own least (`min`) or greatest (`max`) value with a place on
    /// the axis, as SQL over the rows.
    fn own_end(&self, which: &str) -> String {
        let column = &self.column;
        if self.above_zero {
            let number = as_number(column);
            format!("{which}({column}) FILTER (WHERE {number} > 0)")
        } else {
            format!("{which}({column})")
        }
    }
}

impl PixelGrid {
    /// Take from `predicate` the ranges it sets on the grid's own columns, which
    /// become the ends of the axes, and return what is left for the rows.
    ///
    /// A line is cut at the edge of the grid and not at the last of its points
    /// inside, so its rows are not narrowed by them. An axis whose ends the plot
    /// writes keeps them whatever the range on it, for either mark: it
    /// is what Mosaic does, whose `plotExtent` returns a written domain before
    /// it reads the filter.
    pub fn narrow(&mut self, predicate: Predicate) -> Predicate {
        match predicate {
            Predicate::And(parts) => {
                let mut left: Vec<Predicate> = parts
                    .into_iter()
                    .map(|p| self.narrow(p))
                    .filter(|p| *p != Predicate::True)
                    .collect();
                match left.len() {
                    0 => Predicate::True,
                    1 => left.remove(0),
                    _ => Predicate::And(left),
                }
            }
            Predicate::Interval {
                column,
                lo,
                hi,
                meta,
            } => {
                for axis in [&mut self.x, &mut self.y] {
                    let quoted = quoted_name(&column);
                    let named = |name: &String| *name == column || *name == quoted;
                    if named(&axis.column) || axis.calculated.as_ref().is_some_and(named) {
                        if axis.ends.is_none() {
                            // A range may come from a chart whose axis reaches
                            // zero; this one starts at its least value above it.
                            let through_zero = !matches!(lo, ScalarValue::Text(_))
                                && lo.to_sql_literal().parse().is_ok_and(|n: f64| n <= 0.0);
                            let lo = if axis.above_zero && through_zero {
                                axis.own_end("min")
                            } else {
                                lo.to_sql_literal()
                            };
                            axis.ends = Some((lo, hi.to_sql_literal()));
                        }
                        return Predicate::True;
                    }
                }
                Predicate::Interval {
                    column,
                    lo,
                    hi,
                    meta,
                }
            }
            other => other,
        }
    }

    /// The query over `input`, the rows the cells are filled from, with `rows`
    /// the rows the axes' ends are taken from.
    #[must_use]
    pub fn sql(&self, input: &str, rows: &str) -> String {
        let end = |axis: &GridAxis, which: usize| match &axis.ends {
            Some((lo, hi)) => [lo, hi][which].clone(),
            None => axis.own_end(["min", "max"][which]),
        };
        let place = |axis: &GridAxis, value: &str| {
            format!("TRY({})", axis.space.replace("{}", &as_number(value)))
        };
        let (x, y, pad) = (&self.x, &self.y, &self.pad);
        let groups = keys("g", self.groups.len());
        let (mut rounded, mut ends) = (String::new(), "e".to_string());
        for (axis, name) in [(x, "x"), (y, "y")] {
            if axis.nice && axis.ends.is_none() {
                rounded.push_str(&rounded_ends(name, &ends));
                ends = format!("{name}_nice");
            }
        }
        // One row of ends, whether they are the least and greatest values or all
        // four are written and the query would give them again for each row.
        let head = format!(
            "WITH e AS (SELECT {} AS x0, {} AS x1, {} AS y0, {} AS y1 FROM ({rows}) AS _e \
             LIMIT 1), {rounded}\
             n AS (SELECT *, {} AS nx, {} AS ny, {} AS xl, {} AS xh, {} AS yl, {} AS yh \
             FROM {ends}), \
             s AS (SELECT *, CASE WHEN xh = xl THEN 0 ELSE (nx - {pad}) / (xh - xl) END AS xs, \
             CASE WHEN yh = yl THEN 0 ELSE (ny - {pad}) / (yh - yl) END AS ys FROM n)",
            end(x, 0),
            end(x, 1),
            end(y, 0),
            end(y, 1),
            x.cells,
            y.cells,
            place(x, "x0"),
            place(x, "x1"),
            place(y, "y0"),
            place(y, "y1"),
        );
        let named = |prefix: &str, columns: &[String]| -> String {
            columns
                .iter()
                .enumerate()
                .map(|(i, c)| format!("q.{c} AS {prefix}{i}, "))
                .collect()
        };
        let (px, py) = (
            place(x, &format!("q.{}", x.column)),
            place(y, &format!("q.{}", y.column)),
        );
        let cells = match &self.cells {
            // Mosaic makes every step of a line and then drops those outside the
            // grid. The steps here are the ones inside, so a brush over a small
            // part of a steep line costs no more than the grid is high. A step
            // that starts and ends in the first column or row is left out, by
            // the strict `> 0`, because Mosaic leaves it out.
            GridCells::Lines { series, normalize } => {
                let all = format!("{groups}{}", keys("z", series.len()));
                let own = all.trim_end_matches(", ");
                let split = if own.is_empty() {
                    String::new()
                } else {
                    format!("PARTITION BY {own} ")
                };
                format!(
                    "p AS (SELECT {}{}({px} - s.xl) * s.xs AS xp, ({py} - s.yl) * s.ys AS yp \
                     FROM ({input}) AS q, s), \
                     b AS (SELECT *, TRY_CAST(floor(xp) AS BIGINT) AS x, \
                     TRY_CAST(floor(yp) AS BIGINT) AS y FROM p), \
                     pairs AS (SELECT {all}x AS xa, y AS ya, lead(x) OVER w - x AS dx, \
                     lead(y) OVER w - y AS dy FROM b WINDOW w AS ({split}ORDER BY x, xp, yp)), \
                     kept AS (SELECT pairs.* FROM pairs, s \
                     WHERE (xa < nx OR xa + dx < nx) AND (ya < ny OR ya + dy < ny) \
                     AND (xa > 0 OR xa + dx > 0) AND (ya > 0 OR ya + dy > 0)), \
                     flat AS (SELECT kept.*, unnest(range(greatest(0, -xa), \
                     least(dx, nx - xa))) AS i FROM kept, s WHERE abs(dy) <= dx), \
                     steep AS (SELECT kept.*, unnest(CASE WHEN dy > 0 \
                     THEN range(greatest(0, -ya), least(dy, ny - ya)) \
                     ELSE range(greatest(0, ya - ny + 1), least(-dy, ya + 1)) END) AS i \
                     FROM kept, s WHERE abs(dy) > dx), \
                     drawn AS (SELECT {all}xa + i AS x, \
                     ya + CAST(round(i::DOUBLE * dy / dx) AS BIGINT) AS y FROM flat \
                     UNION ALL SELECT {all}\
                     xa + CAST(round(sign(dy) * i::DOUBLE * dx / dy) AS BIGINT) AS x, \
                     ya + sign(dy) * i AS y FROM steep \
                     UNION ALL SELECT {all}xa AS x, ya AS y FROM kept WHERE dx IS NULL), \
                     inside AS (SELECT {all}x, y, 1 / count(*) OVER (PARTITION BY {all}x) AS w \
                     FROM drawn, s WHERE 0 <= x AND x < nx AND 0 <= y AND y < ny), \
                     c AS (SELECT {groups}x::INTEGER AS i, y::INTEGER AS j, \
                     CASE WHEN {normalize} THEN sum(w) ELSE count(*) END AS density \
                     FROM inside GROUP BY ALL)",
                    named("g", &self.groups),
                    named("z", series),
                )
            }
            GridCells::Points {
                value: Some(value),
                origin: [ox, oy],
                ..
            } => {
                let grouped: String = (0..self.groups.len())
                    .map(|i| format!("__bf_g{i} AS g{i}, "))
                    .collect();
                format!(
                    "p AS (SELECT {}q.*, floor((v.__bf_vx - ({ox})) * s.xs) \
                     - floor((s.xl - ({ox})) * s.xs) AS __bf_cx, \
                     floor((v.__bf_vy - ({oy})) * s.ys) \
                     - floor((s.yl - ({oy})) * s.ys) AS __bf_cy \
                     FROM ({input}) AS q, s, \
                     LATERAL (SELECT {px} AS __bf_vx, {py} AS __bf_vy) AS v \
                     WHERE {}), \
                     c AS (SELECT {grouped}TRY_CAST(__bf_cx AS INTEGER) AS i, \
                     TRY_CAST(__bf_cy AS INTEGER) AS j, \
                     {value} AS held, TRY_CAST(held AS DOUBLE) AS density FROM p \
                     GROUP BY {keys_only}__bf_cx, __bf_cy)",
                    named("__bf_g", &self.groups),
                    inside("v.__bf_vx", "v.__bf_vy", pad),
                    keys_only = keys("__bf_g", self.groups.len()),
                )
            }
            GridCells::Points {
                weight,
                linear,
                origin: [ox, oy],
                value: None,
            } => {
                let weight = weight
                    .as_ref()
                    .map_or_else(|| "1".to_string(), |w| format!("q.{w}"));
                // The cell a value is in is counted from the origin, and the
                // grid starts at the cell its low end is in.
                format!(
                    "p AS (SELECT {}{weight} AS w, (v.vx - ({ox})) * s.xs AS xp, \
                     (v.vy - ({oy})) * s.ys AS yp, floor((s.xl - ({ox})) * s.xs) AS xb, \
                     floor((s.yl - ({oy})) * s.ys) AS yb \
                     FROM ({input}) AS q, s, LATERAL (SELECT {px} AS vx, {py} AS vy) AS v \
                     WHERE {}), \
                     o AS (SELECT * FROM (VALUES (0, 0), (1, 0), (0, 1), (1, 1)) AS t(a, b) \
                     WHERE ({linear}) OR (a = 0 AND b = 0)), \
                     c AS (SELECT {groups}TRY_CAST(floor(xp) - xb AS INTEGER) + a AS i, \
                     TRY_CAST(floor(yp) - yb AS INTEGER) + b AS j, \
                     sum(CASE WHEN {linear} THEN w * abs(1 - a - (xp - floor(xp))) \
                     * abs(1 - b - (yp - floor(yp))) ELSE w END) AS density \
                     FROM p, o GROUP BY ALL)",
                    named("g", &self.groups),
                    inside("v.vx", "v.vy", pad),
                )
            }
        };
        let columns: String = self
            .groups
            .iter()
            .enumerate()
            .map(|(i, c)| format!("c.g{i} AS {c}, "))
            .collect();
        let order: String = (0..self.groups.len())
            .map(|i| format!("c.g{i}, "))
            .collect();
        // A cell that adds up to nothing is an empty one. A summary of nothing
        // is a value like any other.
        let (own, held) = match &self.cells {
            GridCells::Points { value: Some(_), .. } => {
                (format!("c.held AS {GRID_VALUE}, "), "c.held IS NOT NULL")
            }
            _ => (String::new(), "c.density <> 0"),
        };
        let [x0, x1] = GRID_X_ENDS;
        let [y0, y1] = GRID_Y_ENDS;
        let [nx, ny] = GRID_SIZE;
        let [i, j] = GRID_CELL;
        format!(
            "{head}, {cells} SELECT {columns}s.x0 AS {x0}, s.x1 AS {x1}, s.y0 AS {y0}, \
             s.y1 AS {y1}, s.nx AS {nx}, s.ny AS {ny}, c.i AS {i}, c.j AS {j}, {own}\
             CAST(c.density AS DOUBLE) AS __bf_count FROM c, s \
             WHERE {held} AND c.i >= 0 AND c.i < s.nx AND c.j >= 0 AND c.j < s.ny \
             ORDER BY {order}c.j, c.i"
        )
    }
}

/// Steps that take the one row of `from` and round the ends of `axis` outward
/// into `<axis>_nice`, by the rule of d3's `scaleLinear().nice()`, which is the
/// one Mosaic uses here: outward to a multiple of the step ten ticks would be
/// drawn at, and again if the wider range has a larger step. The second time
/// settles it, since a range widened by less than two of its own steps moves up
/// one size of step and no more
/// (`rounded_ends_are_the_ones_d3_gives` holds this to d3's own answers).
///
/// As in d3, a step below one is held as the number of steps in one, written as
/// a negative number, so a multiple of a tenth is a whole number divided by ten
/// and two equal steps compare as equal.
fn rounded_ends(axis: &str, from: &str) -> String {
    let (lo, hi) = (format!("{axis}0"), format!("{axis}1"));
    let step = |lo: &str, hi: &str, from: &str| {
        format!(
            "SELECT *, ({hi} - {lo}) / 10 AS raw, floor(log10(nullif(raw, 0))) AS ten, \
             raw / pow(10, ten) AS rest, CASE WHEN rest >= sqrt(50) THEN 10 \
             WHEN rest >= sqrt(10) THEN 5 WHEN rest >= sqrt(2) THEN 2 ELSE 1 END AS size, \
             CASE WHEN ten < 0 THEN pow(10, -ten) / size END AS parts, \
             coalesce(-parts, pow(10, ten) * size) AS step FROM {from}"
        )
    };
    let round = |to: &str, value: &str| {
        format!(
            "coalesce(CASE WHEN parts IS NULL THEN {to}({value} / step) * step \
             ELSE {to}({value} * parts) / parts END, {value})"
        )
    };
    format!(
        "{axis}_a AS (SELECT {} AS lo, {} AS hi FROM {from}), \
         {axis}_b AS ({}), \
         {axis}_c AS (SELECT {} AS lo, {} AS hi, step AS was FROM {axis}_b), \
         {axis}_d AS ({}), \
         {axis}_nice AS (SELECT {from}.* REPLACE ( \
         CASE WHEN step = was THEN d.lo ELSE {} END AS {lo}, \
         CASE WHEN step = was THEN d.hi ELSE {} END AS {hi}) FROM {from}, {axis}_d AS d), ",
        as_number(&lo),
        as_number(&hi),
        step("lo", "hi", &format!("{axis}_a")),
        round("floor", "lo"),
        round("ceil", "hi"),
        step("lo", "hi", &format!("{axis}_c")),
        round("floor", "d.lo"),
        round("ceil", "d.hi"),
    )
}

/// The rows of `v` inside the grid: from the low end of each axis up to its high
/// end, which has a cell where the grid is `pad` cells short.
fn inside(x: &str, y: &str, pad: &str) -> String {
    format!(
        "{x} >= s.xl AND {y} >= s.yl \
         AND ({x} < s.xh OR ({pad} > 0 AND {x} = s.xh)) \
         AND ({y} < s.yh OR ({pad} > 0 AND {y} = s.yh))"
    )
}

/// `g0, g1, ` for two columns, and nothing for none.
fn keys(prefix: &str, n: usize) -> String {
    (0..n).map(|i| format!("{prefix}{i}, ")).collect()
}

/// `value` as a number whatever its type: a date or a time in milliseconds, as
/// Mosaic counts it. A date casts to no number, and a number to no time, so one
/// expression reads either without the column's type being known here.
fn as_number(value: &str) -> String {
    format!(
        "COALESCE(TRY_CAST({value} AS DOUBLE), \
         epoch_us(TRY_CAST(CAST({value} AS VARCHAR) AS TIMESTAMP)) / 1000.0)"
    )
}

/// A written option as the mark reads it: `None` where it holds a value the mark
/// does not take, which the parser has named.
fn option<'a>(mark: &'a Mark, key: &str) -> Option<&'a ValueOrParamRef<SpecValue>> {
    mark.options.get(key).filter(|written| match written {
        ValueOrParamRef::Value(value) => density_option_takes(mark.kind, key, value) != Some(false),
        ValueOrParamRef::Param(_) => true,
    })
}

/// The name of the param an option is given through.
fn param_of(written: &ValueOrParamRef<SpecValue>) -> Option<&str> {
    match written {
        ValueOrParamRef::Param(p) | ValueOrParamRef::Value(SpecValue::Param(p)) => Some(&p.0),
        ValueOrParamRef::Value(_) => None,
    }
}

/// A number option as SQL: the one written, or the one its `$param` holds when
/// the query runs, where that is a number above zero or, for `or_zero`, zero
/// itself. `default` stands in for anything else.
fn number_sql(mark: &Mark, key: &str, or_zero: bool, default: &str) -> String {
    let Some(written) = option(mark, key) else {
        return default.to_string();
    };
    let Some(param) = param_of(written) else {
        return match written {
            ValueOrParamRef::Value(value) => literal_sql(value),
            ValueOrParamRef::Param(_) => None,
        }
        .unwrap_or_else(|| default.to_string());
    };
    if grid_defaults(mark.kind).is_none() {
        return tile_number_sql(param, key, default);
    }
    // Through text, since a list or a switch casts to no number there, and a
    // word that spells one is no number in the file either.
    let held = format!("TRY_CAST(CAST(${param} AS VARCHAR) AS DOUBLE)");
    let above = if or_zero { ">=" } else { ">" };
    format!(
        "CASE WHEN typeof(${param}) <> 'VARCHAR' AND isfinite({held}) AND {held} {above} 0 \
         THEN {held} ELSE {default} END"
    )
}

/// The number a `denseLine` or a `rasterTile` reads from a param, whatever its
/// sign. Nothing is one cell, or no grid as the `pad`, and a count of cells may be
/// a switch or a number in quotes, as DuckDB casts either. A count of cells, and a
/// `pad` in quotes, is a whole number, a half rounded away from zero. `default`
/// stands in for what it cannot read.
fn tile_number_sql(param: &str, key: &str, default: &str) -> String {
    let held = format!("TRY_CAST(CAST(${param} AS VARCHAR) AS DOUBLE)");
    let quoted = format!("typeof(${param}) = 'VARCHAR'");
    let read = match key {
        "width" | "height" => format!(
            "WHEN typeof(${param}) = 'BOOLEAN' THEN 1 WHEN isfinite({held}) THEN round({held})"
        ),
        "pixelSize" => format!("WHEN isfinite({held}) AND NOT {quoted} THEN {held}"),
        _ => format!(
            "WHEN isfinite({held}) THEN CASE WHEN {quoted} THEN round({held}) ELSE {held} END"
        ),
    };
    format!("CASE WHEN ${param} IS NULL THEN NULL {read} ELSE {default} END")
}

/// Whether each row is shared among the four cells nearest it, as SQL. The ways
/// that fill empty cells share none, and a word none of them is, or a null, leaves
/// the mark's own way, `default`.
fn linear_sql(mark: &Mark, default: bool) -> String {
    let written = match option(mark, "interpolate") {
        None | Some(ValueOrParamRef::Value(SpecValue::Null)) => return default.to_string(),
        Some(written) => written,
    };
    if let Some(param) = param_of(written) {
        let word = format!("lower(CAST(${param} AS VARCHAR))");
        return if default {
            let others = FILLING_WORDS.map(|word| format!("'{word}'")).join(", ");
            format!("coalesce({word} NOT IN ('none', {others}), true)")
        } else {
            format!("coalesce({word} = 'linear', false)")
        };
    }
    matches!(written, ValueOrParamRef::Value(SpecValue::String(word))
        if word.eq_ignore_ascii_case("linear"))
    .to_string()
}

fn literal_sql(value: &SpecValue) -> Option<String> {
    match value {
        SpecValue::Integer(i) => Some(i.to_string()),
        SpecValue::Float(f) if f.is_finite() => Some(f.to_string()),
        SpecValue::Bool(b) => Some(b.to_string()),
        SpecValue::Param(p) => Some(p.to_wire()),
        _ => None,
    }
}

/// The column an option names, or `None` for a constant or [`DENSITY`].
fn option_column(mark: &Mark, key: &str) -> Option<String> {
    match mark.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::String(s))
            if s != DENSITY && !(matches!(key, "fill" | "stroke") && is_colour_literal(s)) =>
        {
            Some(quoted_name(s))
        }
        _ => None,
    }
}

/// The summary a density's `fill` asks for in each cell, as SQL with no name:
/// `None` for a count of rows, which the cells are filled with already.
fn summed_fill(mark: &Mark) -> Option<String> {
    use crate::ir::AggregateExpr;
    let counted = matches!(
        mark.options.get("fill")?,
        ValueOrParamRef::Value(SpecValue::Aggregate { column: None, .. })
    );
    if counted || !matches!(mark.kind, MarkKind::Raster | MarkKind::Heatmap) {
        return None;
    }
    Some(match crate::lower::opt_aggregate(&mark.options, "fill")? {
        AggregateExpr::Call(call) => crate::ir::AggregateCall {
            alias: None,
            ..call
        }
        .to_string(),
        AggregateExpr::Raw(sql) => {
            let alias = quoted_name(&brightfield_spec::transform::computed_column("fill"));
            sql.strip_suffix(&format!(" AS {alias}"))?.to_string()
        }
    })
}

/// Lowers a two-way density mark: to the grid its file sizes, and with the
/// lowerer it wraps where the file says nothing of its cells.
pub struct SizedGridLowerer<L>(pub L);

impl<L: MarkLower> MarkLower for SizedGridLowerer<L> {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        if density_in_pixels(mark) {
            PixelGridLowerer.lower(mark, ctx)
        } else {
            self.0.lower(mark, ctx)
        }
    }
}

/// Lowers a mark to a [`PixelGrid`].
pub struct PixelGridLowerer;

impl MarkLower for PixelGridLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let missing = |what: &str| EmitError::UnsupportedMark {
            kind: format!("{} ({what})", mark.kind.wire_name()),
        };
        let Some(MarkData::From { source, extras, .. }) = &mark.data else {
            return Err(missing("requires data: { from: ... }"));
        };
        let column =
            |key| option_column(mark, key).ok_or_else(|| missing(&format!("missing {key}")));
        let rows = apply_data_filter(
            extras,
            QueryPlan::Source {
                table: source.clone(),
            },
        );
        let (width, height) = ctx.plot_px.unwrap_or(FALLBACK_PLOT_PX);
        let defaults = grid_defaults(mark.kind);
        let side = defaults.map_or(1.0, |d| d.pixel_size).to_string();
        let pixel = number_sql(mark, "pixelSize", false, &side);
        let axis = |column: String, pixels: f64, key: &str, on: PlotAxis| {
            let scale = ctx.scales.axis(on);
            let nice = match on {
                PlotAxis::X => ctx.axis_ends.x.nice,
                PlotAxis::Y => ctx.axis_ends.y.nice,
            };
            let operand = (source.clone(), column.clone());
            let dated = ctx.dates.contains(&operand);
            // A date's axis is written in milliseconds, and stays a date's.
            let written = |value: f64| {
                if !dated {
                    return value.to_string();
                }
                let micros = format!("CAST({value} * 1000 AS BIGINT)");
                if ctx.zoned.contains(&operand) {
                    crate::ir::zoned_instant(&micros)
                } else {
                    format!("make_timestamp({micros})")
                }
            };
            // A `denseLine` and a `rasterTile` are older than these two, and draw
            // as they did: on the curve of the scale over dates, and an empty grid
            // where a log axis has an end at zero or below
            // (`the_tiled_marks_keep_their_cells_on_a_log_axis`).
            let density = defaults.is_some();
            let above_zero = density && !dated && scale.kind.drops_nonpositive();
            let sized = format!("round({pixels} / nullif({pixel}, 0))");
            let cells = number_sql(mark, key, false, &sized);
            GridAxis {
                column,
                calculated: None,
                ends: match ctx.domains.axis(on) {
                    // The axis leaves ends a log scale has no place for, and runs
                    // over its rows.
                    DomainReading::Ends { lo, .. } if above_zero && *lo <= 0.0 => None,
                    DomainReading::Ends { lo, hi, .. } => Some((written(*lo), written(*hi))),
                    _ => None,
                },
                // The axis itself rounds the ends of a linear or power scale over
                // numbers and of no other, so the grid does the same.
                nice: nice
                    && matches!(
                        scale.kind,
                        ScaleType::Linear | ScaleType::Pow | ScaleType::Sqrt
                    )
                    && !dated,
                cells: format!("CAST(least({MOST_CELLS}, greatest(1, {cells})) AS INTEGER)"),
                above_zero,
                // An axis of dates is even in time whatever scale the plot names.
                space: if density && dated {
                    "{}".to_string()
                } else {
                    bin_space_expr("{}", scale)
                },
            }
        };
        let cells = if mark.kind == MarkKind::DenseLine {
            GridCells::Lines {
                series: option_column(mark, "z").into_iter().collect(),
                normalize: match option(mark, "normalize") {
                    None => "true".to_string(),
                    Some(written) => match (param_of(written), written) {
                        // Nothing turns it off, and a word that is no switch
                        // leaves it on.
                        (Some(p), _) => {
                            let text = format!("CAST(${p} AS VARCHAR)");
                            format!(
                                "${p} IS NOT NULL AND coalesce(TRY_CAST({text} AS BOOLEAN), \
                                 TRY_CAST({text} AS DOUBLE) <> 0, true)"
                            )
                        }
                        (None, ValueOrParamRef::Value(value)) => {
                            literal_sql(value).unwrap_or_else(|| "true".to_string())
                        }
                        _ => "true".to_string(),
                    },
                },
            }
        } else {
            let origin = |at: usize| {
                let written = match option(mark, "origin") {
                    Some(ValueOrParamRef::Value(SpecValue::Array(ends))) => {
                        ends.get(at).and_then(literal_sql)
                    }
                    Some(
                        ValueOrParamRef::Param(p) | ValueOrParamRef::Value(SpecValue::Param(p)),
                    ) => match ctx.params.get(&p.0) {
                        // Read where the query is written, so a new value moves
                        // the grid. DuckDB counts a list from one.
                        Some(brightfield_spec::ast::ParamNode::Value(SpecValue::Array(_))) => {
                            let end = format!("TRY_CAST((${})[{}] AS DOUBLE)", p.0, at + 1);
                            Some(format!("CASE WHEN isfinite({end}) THEN {end} ELSE 0 END"))
                        }
                        _ => None,
                    },
                    _ => None,
                };
                written.unwrap_or_else(|| "0".to_string())
            };
            GridCells::Points {
                weight: option_column(mark, "weight").filter(|_| defaults.is_none()),
                linear: linear_sql(mark, defaults.is_some_and(|d| d.linear)),
                // A tile is counted from a fixed point, so its cells stay put as
                // the axes move. A density is counted from where its axes start.
                origin: if defaults.is_some() {
                    ["s.xl".to_string(), "s.yl".to_string()]
                } else {
                    [origin(0), origin(1)]
                },
                value: defaults.and_then(|_| summed_fill(mark)),
            }
        };
        Ok(QueryPlan::PixelGrid {
            input: Box::new(rows.clone()),
            grid: Box::new(PixelGrid {
                x: axis(column("x")?, width, "width", PlotAxis::X),
                y: axis(column("y")?, height, "height", PlotAxis::Y),
                rows: Box::new(rows),
                groups: if defaults.is_some() {
                    density_groups(mark).into_iter().map(quoted_name).collect()
                } else {
                    option_column(mark, "fill").into_iter().collect()
                },
                pad: number_sql(
                    mark,
                    "pad",
                    true,
                    &defaults.map_or(1.0, |d| d.pad).to_string(),
                ),
                cells,
            }),
        })
    }
}
