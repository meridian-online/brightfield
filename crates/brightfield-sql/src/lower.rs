//! AST → IR lowering.
//!
//! The `MarkLower` trait is the extension point for per-mark lowering: a mark
//! that has a query has an impl of it registered in `default_lowerers`.

use indexmap::IndexMap;

use brightfield_spec::analysis::{stacked_bar, StackedRows};
use brightfield_spec::ast::{
    AggregateFunc, BinOperand, Mark, MarkData, ParamNode, SelectionNode, SpecValue, ValueOrParamRef,
};
use brightfield_spec::contributor::spares;
use brightfield_spec::layout::{
    curve_bins, density_groups, density_in_pixels, DomainReadings, MarkFacets, MarkStackOffset,
    MarkStyle, PlotAxis, PlotCurves, ScaleCurve, ScaleType, StackOffset, StackOrder,
};
use brightfield_spec::vocab::MarkKind;

use crate::bins::NumberScheme;
use crate::density_curve::{curve_plan, CurveAxis};
use crate::error::EmitError;
use crate::ir::{
    AggregateCall, AggregateExpr, AggregateFunction, Predicate, QueryPlan, SelectionResolution,
    SortDir,
};
use crate::pixel_grid::{PixelGridLowerer, SizedGridLowerer};

/// Context available during lowering — spec-level data sources, params, selections.
#[derive(Debug)]
pub struct LowerCtx<'a> {
    /// All named data sources from the spec.
    pub data_sources: &'a IndexMap<String, brightfield_spec::ast::DataSource>,
    /// All named params from the spec.
    pub params: &'a IndexMap<String, ParamNode>,
    /// The mark's enclosing plot AREA in pixels `(width, height)` — the plot's
    /// declared `width`/`height` minus the Observable-default margins — computed
    /// at emit time from the spec. `HexbinLowerer` needs it to bin in
    /// **pixel space** (Mosaic's `binWidth` is a pixel quantity, so hexes look
    /// regular on screen). `None` when the mark has no enclosing plot (rare) —
    /// the lowerer then falls back to the default plot area. Other lowerers
    /// ignore it.
    pub plot_px: Option<(f64, f64)>,
    /// The transform each positional axis of the mark's enclosing plot asked
    /// for (`xScale` / `yScale`), resolved at emit time. [`RectLowerer`] bins
    /// in that space: Mosaic's bin transform applies the scale's transform to
    /// the column before it picks the bin scheme, so a log axis's bins are
    /// equal RATIOS and not equal widths. Linear on both axes when the plot
    /// named nothing, which is every spec written before the key was read.
    pub scales: PlotCurves,
    /// The explicit positional domains (`xDomain`, `yDomain`, `xyDomain`) the
    /// mark's enclosing plot declared, resolved at emit time. [`DensityLowerer`]
    /// bins numeric axes over these ends and excludes rows outside them so a
    /// raster keeps to the plot's declared extent rather than spreading over
    /// out-of-domain outliers.
    pub domains: DomainReadings,
    /// What the mark's enclosing plot asked its stacks to be measured against
    /// (`stackOffset`), resolved at emit time. Under
    /// [`StackOffset::Normalize`] the rect lowerer divides each stacked segment
    /// by its own bin's total, so an occupied bin reads as a composition —
    /// `an_occupied_bin_reaches_the_full_height_under_normalise` reads the
    /// tops off the raster. [`StackOffset::None`] for a plot that named no
    /// offset, which is the reading a spec written before this key had.
    pub stack_offset: StackOffset,
    /// Whether the mark's enclosing plot rounds the ends of its axes (`xNice` /
    /// `yNice`), resolved at emit time. A grid of pixel-sized cells spans the rounded ends.
    pub axis_ends: brightfield_spec::layout::AxisEnds,
    /// The columns the mark is split into small multiples by (`fx` / `fy`),
    /// resolved against its enclosing plot at emit time. A lowerer that groups
    /// adds them to its keys, so each panel has its own groups; one that
    /// passes rows through already returns the columns. Empty for a mark that
    /// is not split.
    pub facets: MarkFacets,
    /// The tables whose geometry comes from another table through a key,
    /// keyed by the table a mark reads. A `geo` layer over one of these that
    /// aggregates groups its rows by the key and then attaches each shape,
    /// rather than grouping every row by its copy of the geometry text, which
    /// is the slow part of a choropleth. Empty when nothing declares a key;
    /// the layer then groups by the geometry, which any Mosaic reader does.
    pub geometry_keys: &'a IndexMap<String, GeometryKey>,
    /// See [`SourceFacts::dates`].
    pub dates: &'a std::collections::BTreeSet<(String, String)>,
    /// See [`SourceFacts::zoned`].
    pub zoned: &'a std::collections::BTreeSet<(String, String)>,
}

/// A finite numeric domain `[lo, hi]` carried in [`SourceFacts`] for runtime
/// parameterized or navigated grid bounds. Compares by `f64::to_bits` so
/// [`SourceFacts`] keeps `Eq`.
#[derive(Debug, Clone, Copy)]
pub struct DomainBounds {
    pub lo: f64,
    pub hi: f64,
}

impl DomainBounds {
    /// Construct bounds when both ends are finite and `lo < hi`.
    #[must_use]
    pub fn new(lo: f64, hi: f64) -> Option<Self> {
        (lo.is_finite() && hi.is_finite() && lo < hi).then_some(Self { lo, hi })
    }
}

impl PartialEq for DomainBounds {
    fn eq(&self, other: &Self) -> bool {
        self.lo.to_bits() == other.lo.to_bits() && self.hi.to_bits() == other.hi.to_bits()
    }
}

impl Eq for DomainBounds {}

/// What a spec's tables hold that its text does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceFacts {
    /// See [`LowerCtx::geometry_keys`].
    pub geometry_keys: IndexMap<String, GeometryKey>,
    /// The binned values that are dates or times, each as the table it is read
    /// from and its SQL ([`crate::bins::binned_operands`], [`grid_operands`]). A
    /// value missing from here is cut as a number.
    pub dates: std::collections::BTreeSet<(String, String)>,
    /// Those of [`SourceFacts::dates`] that carry a time zone.
    pub zoned: std::collections::BTreeSet<(String, String)>,
    /// The table and name of each of [`crate::readout_keys::readout_operands`] not held.
    pub absent: std::collections::BTreeSet<(String, String)>,
    /// The table each parameter a mark reads from (`from: $param`) names now.
    /// One missing from here has the value the file gives it.
    pub tables: std::collections::BTreeMap<String, String>,
    /// Active settled navigation extents per mark index `(x, y)`. On a grid
    /// axis that declared explicit numeric ends (`xDomain`/`yDomain`), a
    /// navigated extent replaces those ends so panning past them includes newly
    /// visible rows; clearing navigation restores the written ends.
    pub nav_domains:
        std::collections::BTreeMap<usize, (Option<DomainBounds>, Option<DomainBounds>)>,
    /// Runtime numeric `[lo, hi]` overrides for parameters referenced by plot
    /// `xDomain` / `yDomain` / `xyDomain` attributes (`None` clears a boot-time
    /// default when a live `SetParam` sets a non-domain value), keeping direct
    /// queries and pre-aggregation cube derivation in sync with `SetParam`.
    pub domain_params: std::collections::BTreeMap<String, Option<DomainBounds>>,
}

impl SourceFacts {
    /// The table a mark's `from` reads now.
    #[must_use]
    pub fn table<'a>(&'a self, from: &'a str, params: &'a IndexMap<String, ParamNode>) -> &'a str {
        brightfield_spec::ast::table_param(from)
            .and_then(|name| self.tables.get(name))
            .map_or_else(
                || brightfield_spec::ast::declared_table(from, params),
                String::as_str,
            )
    }
}

/// How a table takes its geometry from another table: `key`, a column of the
/// table a mark reads, matches `shapes_key` in `shapes`, which holds one row
/// per shape with its `geom` (GeoJSON text) and `name`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GeometryKey {
    /// The column of the mark's table that names its shape.
    pub key: String,
    /// The table of shapes, one row per shape.
    pub shapes: String,
    /// The column of `shapes` that `key` matches.
    pub shapes_key: String,
}

impl LowerCtx<'_> {
    /// The split's columns as quoted names, without the ones `held` already
    /// has: a bar split by its own category is grouped by it once.
    pub(crate) fn facet_keys(&self, held: &[&str]) -> Vec<String> {
        self.facets
            .columns()
            .into_iter()
            .map(quoted_name)
            .filter(|key| !held.contains(&key.as_str()))
            .collect()
    }
}

/// Trait for per-mark AST → IR lowering.
///
/// Each `MarkKind` that brightfield can emit SQL for gets a `MarkLower` impl.
/// The default implementation returns `EmitError::UnsupportedMark`.
pub trait MarkLower: Send + Sync {
    /// Lower a mark to a `QueryPlan`.
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError>;
}

/// Default lowerer that rejects all marks as unsupported.
pub struct DefaultLowerer;

impl MarkLower for DefaultLowerer {
    fn lower(&self, mark: &Mark, _ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        Err(EmitError::UnsupportedMark {
            kind: mark.kind.wire_name().to_string(),
        })
    }
}

/// Simple lowerer for marks with `data: { from: table }` or inline row arrays
/// (`data: [{ ... }]`).
///
/// Emits `QueryPlan::Source { table }` for named sources (or
/// `QueryPlan::Singleton` for a literal-position `ruleX`/`ruleY` with no
/// data-bound channels or filters, which draws one line without reading rows)
/// and `QueryPlan::InlineRows` for non-empty object/array inline rows. Returns
/// `UnsupportedMark` for marks without data or with empty/scalar inline data.
pub struct SimpleLowerer;

/// Whether `mark` is a `ruleX` or `ruleY` positioned at a single numeric
/// literal with no data filter, selection filter, facets, or data-bound
/// channels. `RuleRenderer` draws one line for such a mark without reading any
/// columns from its batch, so lowering it to `QueryPlan::Singleton` avoids
/// scanning the table or triggering automatic sampling on large tables.
fn is_constant_rule(mark: &Mark, ctx: &LowerCtx<'_>) -> bool {
    let pos_key = match mark.kind {
        MarkKind::RuleX => "x",
        MarkKind::RuleY => "y",
        _ => return false,
    };
    if !ctx.facets.columns().is_empty() {
        return false;
    }
    let Some(MarkData::From {
        filter_by: None,
        extras,
        ..
    }) = &mark.data
    else {
        return false;
    };
    if !extras.is_empty() {
        return false;
    }
    let Some(ValueOrParamRef::Value(SpecValue::Integer(_) | SpecValue::Float(_))) =
        mark.options.get(pos_key)
    else {
        return false;
    };
    mark.options.iter().all(|(k, v)| {
        if k == pos_key {
            return true;
        }
        match v {
            ValueOrParamRef::Value(
                SpecValue::Integer(_) | SpecValue::Float(_) | SpecValue::Bool(_),
            ) => true,
            ValueOrParamRef::Value(SpecValue::String(s)) => match k.as_str() {
                "stroke" | "fill" => brightfield_spec::vocab::is_colour_literal(s),
                "strokeDasharray" | "strokeLinecap" | "strokeLinejoin" | "mixBlendMode"
                | "pointerEvents" => true,
                _ => false,
            },
            _ => false,
        }
    })
}

/// Reserved output column emitted for `ruleX`/`ruleY` (and inline scalar
/// `dotX`/`dotY`/`textX`/`textY`) marks with inline scalar array data
/// (`data: [0]`). Must match `brightfield-render::channel`'s `RULE_VALUE_COL`.
pub(crate) const RULE_VALUE_COL: &str = "__bf_rule_value";

/// Reserved output column emitted when a `text`/`textX`/`textY` mark binds
/// `text:` to a `$param` reference. Must match `brightfield-render::channel`'s
/// `TEXT_VALUE_COL`.
pub(crate) const TEXT_VALUE_COL: &str = "__bf_text";

/// Maximum number of inline rows/scalars accepted on a mark (`source.rs` limit).
const MAX_INLINE_RULE_ITEMS: usize = 1000;

/// Whether `name` in `params` holds a Mosaic `{ date: '...' }` value.
fn is_date_param(name: &str, params: &IndexMap<String, ParamNode>) -> bool {
    matches!(
        params.get(name),
        Some(ParamNode::Value(SpecValue::Object(map)))
            if map.len() == 1 && matches!(map.get("date"), Some(SpecValue::String(_)))
    )
}

/// Projection SQL for a positional `$param` channel, leaving `{ date: ... }`
/// params typed as `DATE`/`TIMESTAMP` instead of casting them to `DOUBLE`.
fn param_channel_expr(name: &str, params: &IndexMap<String, ParamNode>) -> String {
    if is_date_param(name, params) {
        format!("${name} AS {}", quoted_name(name))
    } else {
        format!("CAST(${name} AS DOUBLE) AS {}", quoted_name(name))
    }
}

/// Lower a `ruleX`/`ruleY`, inline-scalar `dotX`/`dotY`/`textX`/`textY`, or
/// dataless `text`/`textX`/`textY`/`dot`/`dotX`/`dotY`/`circle` mark without a
/// table source. Returns `None` for any other mark or data shape.
fn lower_mark_without_table(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
) -> Option<Result<QueryPlan, EmitError>> {
    match &mark.data {
        Some(data @ MarkData::Inline(items))
            if matches!(
                mark.kind,
                MarkKind::RuleX
                    | MarkKind::RuleY
                    | MarkKind::DotX
                    | MarkKind::DotY
                    | MarkKind::TextX
                    | MarkKind::TextY
            ) && data.lists_values() =>
        {
            if items.len() > MAX_INLINE_RULE_ITEMS {
                return Some(Err(EmitError::InlineRowLimit { count: items.len() }));
            }
            let rows = items
                .iter()
                .map(|v| vec![crate::emit::param_literal(v)])
                .collect();
            let base = QueryPlan::InlineRows {
                columns: vec![RULE_VALUE_COL.to_string()],
                rows,
            };
            Some(Ok(project_param_channels(mark, base, ctx.params)))
        }
        None if matches!(mark.kind, MarkKind::RuleX | MarkKind::RuleY) => {
            let pos_key = match mark.kind {
                MarkKind::RuleX => "x",
                _ => "y",
            };
            let mut columns = collect_param_singleton_columns(mark, ctx.params);
            if columns.is_empty() {
                if matches!(
                    mark.options.get(pos_key),
                    Some(ValueOrParamRef::Value(
                        SpecValue::Integer(_) | SpecValue::Float(_)
                    ))
                ) {
                    columns.push("1 AS __bf_rule".to_string());
                } else {
                    return None;
                }
            }
            Some(Ok(QueryPlan::Singleton { columns }))
        }
        None if matches!(
            mark.kind,
            MarkKind::Text | MarkKind::TextX | MarkKind::TextY
        ) =>
        {
            let mut columns = collect_param_singleton_columns(mark, ctx.params);
            if let Some(ValueOrParamRef::Param(pr)) = mark.options.get("text") {
                columns.push(format!(
                    "CAST(${} AS VARCHAR) AS {}",
                    pr.0,
                    quoted_name(TEXT_VALUE_COL)
                ));
            }
            if columns.is_empty() {
                columns.push("1 AS __bf_text_row".to_string());
            }
            Some(Ok(QueryPlan::Singleton { columns }))
        }
        None if matches!(
            mark.kind,
            MarkKind::Dot | MarkKind::DotX | MarkKind::DotY | MarkKind::Circle
        ) =>
        {
            let has_column_pos = ["x", "y"].iter().any(|k| {
                matches!(
                    mark.options.get(*k),
                    Some(ValueOrParamRef::Value(SpecValue::String(_)))
                )
            });
            if has_column_pos {
                return None;
            }
            let has_constant_or_anchor = mark.options.contains_key("frameAnchor")
                || ["x", "y"].iter().any(|k| {
                    matches!(
                        mark.options.get(*k),
                        Some(
                            ValueOrParamRef::Param(_)
                                | ValueOrParamRef::Value(
                                    SpecValue::Integer(_) | SpecValue::Float(_)
                                )
                        )
                    )
                });
            if !has_constant_or_anchor {
                return None;
            }
            let mut columns = collect_param_singleton_columns(mark, ctx.params);
            if columns.is_empty() {
                columns.push("1 AS __bf_row".to_string());
            }
            Some(Ok(QueryPlan::Singleton { columns }))
        }
        _ => None,
    }
}

/// Collect deduplicated positional `$param` projection columns for a singleton
/// mark plan.
fn collect_param_singleton_columns(
    mark: &Mark,
    params: &IndexMap<String, ParamNode>,
) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut columns: Vec<String> = Vec::new();
    for key in POSITIONAL_CHANNEL_KEYS {
        if let Some(ValueOrParamRef::Param(pr)) = mark.options.get(*key) {
            if !seen.iter().any(|s| s == &pr.0) {
                seen.push(pr.0.clone());
                columns.push(param_channel_expr(&pr.0, params));
            }
        }
    }
    columns
}

impl MarkLower for SimpleLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        if is_constant_rule(mark, ctx) {
            return Ok(QueryPlan::Singleton {
                columns: vec!["1 AS __bf_rule".to_string()],
            });
        }
        if let Some(plan) = lower_mark_without_table(mark, ctx) {
            return plan;
        }
        match &mark.data {
            Some(MarkData::From { source, extras, .. }) => {
                let base = QueryPlan::Source {
                    table: source.clone(),
                };
                let filtered = apply_data_filter(extras, base);
                Ok(project_param_channels(mark, filtered, ctx.params))
            }
            Some(MarkData::Inline(rows)) => {
                let (columns, values) =
                    match crate::source::inline_rows_table(mark.kind.wire_name(), rows) {
                        Ok(table) => table,
                        Err(e @ EmitError::InlineRowLimit { .. }) => return Err(e),
                        Err(_) => {
                            return Err(EmitError::UnsupportedMark {
                                kind: mark.kind.wire_name().to_string(),
                            })
                        }
                    };
                let base = QueryPlan::InlineRows {
                    columns,
                    rows: values,
                };
                Ok(project_param_channels(mark, base, ctx.params))
            }
            None => Err(EmitError::UnsupportedMark {
                kind: mark.kind.wire_name().to_string(),
            }),
        }
    }
}

/// Lowerer for the geo mark — projected GeoJSON basemap / choropleth
/// (last mark).
///
/// Two paths, chosen by whether `fill` (or else `r`) is an aggregate.
///
/// **An aggregate** groups in SQL. With no key declared for the mark's table
/// in [`LowerCtx::geometry_keys`], `portable_geo_plan` groups the rows by
/// their geometry and leaves out rows whose geometry is null. With one,
/// `keyed_geo_plan` groups the rows by the key and attaches each shape from
/// the shapes table.
///
/// **No aggregate** keeps the row-level form, a near-clone of
/// [`SimpleLowerer`] (`SELECT *`, the private `apply_data_filter` /
/// `project_param_channels`) with ONE projection, described in the rest of
/// this comment. When the mark's source is a SPATIAL source
/// (`type: spatial` → `ST_Read`, a DuckDB `GEOMETRY` column), the geometry
/// column is wrapped in `ST_AsGeoJSON(...)` so the `GEOMETRY` crosses
/// `query_arrow` as GeoJSON `VARCHAR` (the renderer parses it with serde_json).
/// An INLINE source whose geom column is already `VARCHAR` GeoJSON text passes
/// through unwrapped — `ST_AsGeoJSON` on a `VARCHAR` errors and would need the
/// spatial extension anyway; that pass-through is exactly what lets the
/// hermetic inline example baseline with no spatial extension / network.
///
/// The SOURCE geometry column is
/// [`resolve_geometry_column`](brightfield_spec::layout::resolve_geometry_column)
/// (default `geom`), but the OUTPUT is always aliased to the canonical
/// [`DEFAULT_GEOMETRY_COLUMN`](brightfield_spec::layout::DEFAULT_GEOMETRY_COLUMN)
/// (`geom`) — the reserved-column idiom the density / hexbin lowerers already
/// use (`__bf_count`, `__bf_hex_*`). So the renderer reads one fixed column name
/// and never depends on the author's `geometry:` choice: a `geometry: shape`
/// mark still renders (its `shape` column is renamed to `geom`), and no
/// launch-anchored rebuild or colour-cycle can blank it on a name mismatch. The
/// default `geometry: geom` path keeps the byte-identical `* REPLACE` form.
pub struct GeoLowerer;

impl MarkLower for GeoLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let (source, extras) = match &mark.data {
            Some(MarkData::From { source, extras, .. }) => (source.clone(), extras),
            Some(MarkData::Inline(_)) | None => {
                return Err(EmitError::UnsupportedMark {
                    kind: "geo (requires data: { from: ... })".to_string(),
                })
            }
        };
        let src = brightfield_spec::layout::resolve_geometry_column(mark);
        let canon = brightfield_spec::layout::DEFAULT_GEOMETRY_COLUMN;

        if let Some(agg) =
            opt_aggregate(&mark.options, "fill").or_else(|| opt_aggregate(&mark.options, "r"))
        {
            let filter = data_filter_sql(extras);
            return Ok(match ctx.geometry_keys.get(&source) {
                Some(key) => keyed_geo_plan(&source, filter.as_deref(), key, &agg),
                None => portable_geo_plan(
                    &source,
                    filter.as_deref(),
                    &src,
                    source_is_spatial(ctx, &source),
                    &agg,
                ),
            });
        }

        let base = QueryPlan::Source {
            table: source.clone(),
        };
        let filtered = apply_data_filter(extras, base);

        let src_q = quoted_name(&src);
        let canon_q = quoted_name(canon);

        if source_is_spatial(ctx, &source) {
            // GEOMETRY → GeoJSON VARCHAR, canonicalised to `geom`. The default
            // column keeps the `* REPLACE` form (preserves order, byte-identical);
            // a custom `geometry:` column is EXCLUDEd and added under `geom`, ahead
            // of the rest: a source may hold a `geom` as well, and the first
            // column of a name is the one read.
            let col = if src == canon {
                format!("* REPLACE (ST_AsGeoJSON({src_q}) AS {canon_q})")
            } else {
                format!("ST_AsGeoJSON({src_q}) AS {canon_q}, * EXCLUDE ({src_q})")
            };
            let mut columns = vec![col];
            if let Some(filter_col) = mark_filter_projection(mark) {
                columns.push(filter_col);
            }
            Ok(QueryPlan::Projection {
                input: Box::new(filtered),
                columns,
            })
        } else if src == canon {
            // Inline VARCHAR GeoJSON, default column — pass through unwrapped,
            // exactly like SimpleLowerer (byte-identical).
            Ok(project_param_channels(mark, filtered, ctx.params))
        } else {
            // Inline VARCHAR GeoJSON under a custom `geometry:` column — rename it
            // to the canonical `geom` so the renderer finds it (no ST_AsGeoJSON:
            // it is already text).
            let mut columns = vec![format!("{src_q} AS {canon_q}, * EXCLUDE ({src_q})")];
            if let Some(filter_col) = mark_filter_projection(mark) {
                columns.push(filter_col);
            }
            Ok(QueryPlan::Projection {
                input: Box::new(filtered),
                columns,
            })
        }
    }
}

/// The column of a shapes table that names each shape. A keyed geo layer
/// carries it into its result for the tip to show, beside the geometry it
/// draws and the key a click selects by.
pub const SHAPE_NAME_COLUMN: &str = "name";

/// A geo layer that aggregates over a table with no key to its shapes: the
/// rows grouped by their own geometry, the form any Mosaic reader draws.
///
/// Rows with no geometry are left out rather than gathered into a group of
/// their own, which would have no shape to fill. The groups are ordered by
/// their geometry, since `GROUP BY` output order is unspecified and the
/// renderer draws in row order.
fn portable_geo_plan(
    source: &str,
    filter: Option<&str>,
    src: &str,
    spatial: bool,
    agg: &AggregateExpr,
) -> QueryPlan {
    let canon = quoted_name(brightfield_spec::layout::DEFAULT_GEOMETRY_COLUMN);
    let column = quoted_name(src);
    let row_filter = filter.map(|f| format!(" AND ({f})")).unwrap_or_default();
    let rows = QueryPlan::Filter {
        input: Box::new(QueryPlan::Source {
            table: source.to_string(),
        }),
        predicate: Predicate::Expr(format!("{column} IS NOT NULL{row_filter}")),
    };
    let geometry = if spatial {
        format!("ST_AsGeoJSON({column}) AS {canon}")
    } else if column == canon {
        canon.clone()
    } else {
        format!("{column} AS {canon}")
    };
    QueryPlan::Order {
        input: Box::new(QueryPlan::Aggregation {
            input: Box::new(rows),
            group_by: vec![geometry],
            aggregates: vec![agg.clone()],
        }),
        keys: vec![(canon, SortDir::Asc)],
    }
}

/// A geo layer that aggregates over a table whose geometry comes from a table
/// of shapes through a key: the rows grouped by the key, then each shape
/// attached.
///
/// Grouping the rows by a short key and attaching each shape once is far
/// cheaper than grouping every row by its own copy of the shape's text; the
/// engine's `geo_key_timing` test holds it within three times a plain
/// `GROUP BY` of the same rows. A filter or a selection narrows the rows inside the
/// grouping, under the join, so it moves the values.
///
/// The shapes come first, so a shape with no rows is drawn with a null value
/// (`a_keyed_geo_layer_draws_every_shape_and_quotes_its_names`). A filter that
/// names no column but the key also says which shapes the layer is of, and
/// leaves the others out of the shapes ([`shapes_filter`],
/// `a_filter_on_the_key_alone_leaves_the_shapes_out_too`). The result is ordered by the shapes' key, so the
/// shapes draw in the same order every time.
fn keyed_geo_plan(
    source: &str,
    filter: Option<&str>,
    key: &GeometryKey,
    agg: &AggregateExpr,
) -> QueryPlan {
    let base = QueryPlan::Source {
        table: source.to_string(),
    };
    let rows = match filter {
        Some(f) => QueryPlan::Filter {
            input: Box::new(base),
            predicate: Predicate::Expr(f.to_string()),
        },
        None => base,
    };
    let aggregate = agg.clone();
    let value = aggregate_output_column(&aggregate);
    let mut shape_columns = vec![brightfield_spec::layout::DEFAULT_GEOMETRY_COLUMN.to_string()];
    for column in [key.shapes_key.as_str(), SHAPE_NAME_COLUMN] {
        if !shape_columns.iter().any(|c| c == column) {
            shape_columns.push(column.to_string());
        }
    }
    let shapes_filter = filter.and_then(|f| shapes_filter(f, key));
    QueryPlan::Order {
        input: Box::new(QueryPlan::AttachShapes {
            input: Box::new(QueryPlan::Aggregation {
                input: Box::new(rows),
                group_by: vec![quoted_name(&key.key)],
                aggregates: vec![aggregate],
            }),
            shapes: key.shapes.clone(),
            shapes_key: key.shapes_key.clone(),
            key: key.key.clone(),
            shape_columns,
            shapes_filter,
            values: vec![value],
        }),
        keys: vec![(quoted_name(&key.shapes_key), SortDir::Asc)],
    }
}

/// The filter `filter`, written over a keyed layer's rows, as a filter on its
/// shapes, when the one column it names is the rows' key, renamed to the
/// shapes' key: `iso_a3 <> 'ATA'` over a table joined to the countries leaves
/// Antarctica out of the shapes as well as the rows. The key is the one column
/// whose values the rows and the shapes share, so the condition means the
/// same over both. `None` for a filter naming any other column, holding a
/// `$param`, or holding a double-quoted name: it stays on the rows alone.
///
/// The names are read as SQL reads them, outside single-quoted strings: a run
/// of letters, digits and `_` not led by a digit. SQL's own words in a
/// condition (`AND`, `NOT`, `IS`, `NULL`, `IN`, `LIKE` and the like) are not
/// names.
fn shapes_filter(filter: &str, key: &GeometryKey) -> Option<String> {
    const WORDS: &[&str] = &[
        "and", "or", "not", "is", "null", "in", "like", "ilike", "between", "true", "false",
    ];
    if filter.contains('$') || filter.contains('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = filter.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c == '\'' {
            out.push(c);
            for (_, c) in chars.by_ref() {
                out.push(c);
                if c == '\'' {
                    break;
                }
            }
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut end = start + c.len_utf8();
            while let Some(&(i, n)) = chars.peek() {
                if n.is_ascii_alphanumeric() || n == '_' {
                    end = i + n.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let word = &filter[start..end];
            if WORDS.iter().any(|w| w.eq_ignore_ascii_case(word)) {
                out.push_str(word);
            } else if word == key.key {
                out.push_str(&quoted_name(&key.shapes_key));
            } else {
                return None;
            }
        } else if c.is_ascii_digit() {
            out.push(c);
            while let Some(&(_, n)) = chars.peek() {
                if n.is_ascii_alphanumeric() || n == '_' || n == '.' {
                    out.push(n);
                    chars.next();
                } else {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Whether the named source is a `type: spatial` source (`ST_Read`, a DuckDB
/// `GEOMETRY` column) — the same signal `brightfield_sql::source::emit_spatial`
/// dispatches on. Checks the parsed [`DataSource`](brightfield_spec::ast::DataSource)
/// `kind`/`extras`. A source absent from the map (rare) reads as non-spatial.
fn source_is_spatial(ctx: &LowerCtx<'_>, source: &str) -> bool {
    ctx.data_sources.get(source).is_some_and(|ds| {
        matches!(&ds.kind, brightfield_spec::ast::DataSourceKind::Typed(t) if t == "spatial")
            || matches!(ds.extras.get("type"), Some(SpecValue::String(t)) if t == "spatial")
    })
}

/// Positional-channel option keys whose `$param` binding is projected into the
/// query (Decision 2). Kept in sync with brightfield-render's
/// positional `Channel` set (x/y/x1/y1/x2/y2); non-positional channels
/// (fill/stroke/size/text) bound to a param are the deferred render-only case.
pub(crate) const POSITIONAL_CHANNEL_KEYS: &[&str] = &["x", "y", "x1", "y1", "x2", "y2"];

/// The projected SQL expression for a mark's `{ sql: ... }` `filter:` option,
/// aliased to [`brightfield_spec::layout::MARK_FILTER_COLUMN`]. `None` when
/// the mark writes no `filter:` or names a plain column (already carried by `*`).
pub(crate) fn mark_filter_projection(mark: &Mark) -> Option<String> {
    let filter = brightfield_spec::layout::resolve_mark_filter(mark)?;
    let sql = filter.sql_expression()?;
    Some(format!(
        "({sql}) AS {}",
        brightfield_spec::layout::MARK_FILTER_COLUMN
    ))
}

/// If `mark` binds any positional channel to a bare `$param`, or declares a
/// `{ sql: ... }` `filter:` expression, wrap `base` in a Projection that keeps
/// `*` and adds each projected column. A no-op when neither is present, leaving
/// the plain `SELECT *` plan (and every existing test) untouched.
fn project_param_channels(
    mark: &Mark,
    base: QueryPlan,
    params: &IndexMap<String, ParamNode>,
) -> QueryPlan {
    let mut seen: Vec<String> = Vec::new();
    let mut cols: Vec<String> = vec!["*".to_string()];
    for key in POSITIONAL_CHANNEL_KEYS {
        if let Some(ValueOrParamRef::Param(pr)) = mark.options.get(*key) {
            if !seen.iter().any(|s| s == &pr.0) {
                seen.push(pr.0.clone());
                // CAST numeric params to DOUBLE so a fractional value does not
                // type as DECIMAL (which `column_as_f64` skips); keep
                // `{ date: ... }` params typed as `DATE`/`TIMESTAMP`.
                cols.push(param_channel_expr(&pr.0, params));
            }
        }
    }
    if matches!(
        mark.kind,
        MarkKind::Text | MarkKind::TextX | MarkKind::TextY
    ) {
        if let Some(ValueOrParamRef::Param(pr)) = mark.options.get("text") {
            cols.push(format!(
                "CAST(${} AS VARCHAR) AS {}",
                pr.0,
                quoted_name(TEXT_VALUE_COL)
            ));
        }
    }
    if let Some(filter_col) = mark_filter_projection(mark) {
        cols.push(filter_col);
    }
    if cols.len() == 1 {
        base
    } else {
        QueryPlan::Projection {
            input: Box::new(base),
            columns: cols,
        }
    }
}

/// If `extras` carries a `filter` (`data: { from, filter: "..." }`), wrap `plan`
/// in a WHERE (Decision 2). A no-op when there is no filter.
///
/// A filter that references a `$param` parses to an `Expression` (rendered to raw
/// SQL text with the `$name` preserved for emit-time interpolation, so the param
/// re-filters rows on propagate_param); a param-FREE filter (e.g. `"x > 2"`)
/// parses to a plain `String` that is already raw predicate text, used verbatim
/// (NOT quoted — quoting would turn the WHERE into a constant-string no-op that
/// silently passes every row).
pub(crate) fn apply_data_filter(
    extras: &IndexMap<String, SpecValue>,
    plan: QueryPlan,
) -> QueryPlan {
    match data_filter_sql(extras) {
        Some(predicate) => QueryPlan::Filter {
            input: Box::new(plan),
            predicate: Predicate::Expr(predicate),
        },
        None => plan,
    }
}

/// The raw SQL predicate text of a `data: { from, filter: "..." }` clause, or
/// `None` when there is no filter. A `$param` filter is an `Expression`
/// (rendered with the `$name` preserved for emit-time interpolation); a
/// param-free filter is a plain `String` used verbatim. The self-binning marks
/// (hexbin / self-aggregating cell) need this text — not just the plan wrapper
/// [`apply_data_filter`] returns — so they can push it into their extent
/// subqueries as well as the row WHERE.
pub(crate) fn data_filter_sql(extras: &IndexMap<String, SpecValue>) -> Option<String> {
    match extras.get("filter") {
        Some(expr @ SpecValue::Expression(_)) => Some(crate::emit::spec_value_to_sql_literal(expr)),
        Some(SpecValue::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// Helper: extract a literal string-valued option (skips ParamRef).
fn opt_string<'a>(
    options: &'a IndexMap<String, ValueOrParamRef<SpecValue>>,
    key: &str,
) -> Option<&'a str> {
    match options.get(key)? {
        ValueOrParamRef::Value(SpecValue::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

/// Helper: extract a literal numeric option as f64.
fn opt_f64(options: &IndexMap<String, ValueOrParamRef<SpecValue>>, key: &str) -> Option<f64> {
    match options.get(key)? {
        ValueOrParamRef::Value(SpecValue::Float(f)) => Some(*f),
        ValueOrParamRef::Value(SpecValue::Integer(i)) => Some(*i as f64),
        _ => None,
    }
}

/// Lowerer for regression marks (regressionY, regressionX).
///
/// Emits a one-row AggregateScalar with regr_* aggregates. When `z` or a
/// non-constant `stroke` names a column, wraps in an Aggregation with that
/// grouping (one row per group), ordered deterministically by group keys.
/// `z: null` suppresses grouping. A mark split by `fx` or `fy` has a fit for each
/// of its panels as well. A colour written out (`stroke: steelblue`)
/// is the ink of one line. The lowerer rejects polynomial/exponential
/// regression upfront.
pub struct RegressionLowerer;

impl MarkLower for RegressionLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        // Reject non-linear regression types.
        if let Some(t) = opt_string(&mark.options, "type") {
            if t != "linear" {
                return Err(EmitError::UnsupportedMark {
                    kind: format!(
                        "{} (type='{}' — only linear is supported)",
                        mark.kind.wire_name(),
                        t
                    ),
                });
            }
        }

        let (source, data_filter) = match &mark.data {
            Some(MarkData::From { source, extras, .. }) => {
                (source.clone(), data_filter_sql(extras))
            }
            _ => {
                return Err(EmitError::UnsupportedMark {
                    kind: mark.kind.wire_name().to_string(),
                })
            }
        };

        let x_col = opt_string(&mark.options, "x").ok_or_else(|| EmitError::UnsupportedMark {
            kind: format!("{} (missing x)", mark.kind.wire_name()),
        })?;
        let y_col = opt_string(&mark.options, "y").ok_or_else(|| EmitError::UnsupportedMark {
            kind: format!("{} (missing y)", mark.kind.wire_name()),
        })?;

        let x_q = quoted_name(x_col);
        let y_q = quoted_name(y_col);

        // Filter out NULLs in x or y (plus any data-level filter) so DuckDB's
        // regr_* aggregates run cleanly.
        let extra = data_filter
            .map(|f| format!(" AND ({f})"))
            .unwrap_or_default();
        let filtered = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source { table: source }),
            predicate: Predicate::Expr(format!("{x_q} IS NOT NULL AND {y_q} IS NOT NULL{extra}")),
        };

        // Typed aggregate calls (function + arguments as data) — every
        // expression this lowerer emits is analyzable, so nothing stays a raw
        // string. The regr_* family takes (y, x) in that order.
        let regr = |func: AggregateFunction, alias: &str| {
            AggregateExpr::Call(AggregateCall {
                func,
                args: vec![y_q.clone(), x_q.clone()],
                filter: None,
                cast: None,
                alias: Some(alias.to_string()),
            })
        };
        let extent = |func: AggregateFunction, col: &str, alias: &str| {
            AggregateExpr::Call(AggregateCall {
                func,
                args: vec![quoted_name(col)],
                filter: None,
                cast: Some("DOUBLE".to_string()),
                alias: Some(alias.to_string()),
            })
        };
        let aggregates = vec![
            regr(AggregateFunction::RegrSlope, "slope"),
            regr(AggregateFunction::RegrIntercept, "intercept"),
            regr(AggregateFunction::RegrCount, "n"),
            regr(AggregateFunction::RegrAvgx, "x_bar"),
            regr(AggregateFunction::RegrSxx, "sxx"),
            regr(AggregateFunction::RegrSxy, "sxy"),
            regr(AggregateFunction::RegrSyy, "syy"),
            // Data extents for render-time scale construction. The executed
            // batch holds only coefficients (no raw x/y rows), so the renderer
            // can't infer x/y scales from a column — it builds them from these
            // extents instead (see `RegressionRenderer::augment_scales`). The
            // filter above already drops NULL x/y, so min/max are over the
            // fitted sample.
            extent(AggregateFunction::Min, x_col, "x_min"),
            extent(AggregateFunction::Max, x_col, "x_max"),
            extent(AggregateFunction::Min, y_col, "y_min"),
            extent(AggregateFunction::Max, y_col, "y_max"),
        ];

        // Group by `z` and/or non-constant `stroke`, unless `z: null` explicitly
        // forces a single fit. Order deterministically by the group keys.
        let z_is_null = matches!(
            mark.options.get("z"),
            Some(ValueOrParamRef::Value(SpecValue::Null))
        );
        let mut group_by = Vec::new();
        if !z_is_null {
            if let Some(z_col) = opt_string(&mark.options, "z") {
                group_by.push(quoted_name(z_col));
            }
            if let Some(stroke_col) = opt_string(&mark.options, "stroke")
                .filter(|stroke| !brightfield_spec::vocab::is_colour_literal(stroke))
            {
                let q = quoted_name(stroke_col);
                if !group_by.contains(&q) {
                    group_by.push(q);
                }
            }
        }
        let held: Vec<&str> = group_by.iter().map(String::as_str).collect();
        let panels = ctx.facet_keys(&held);
        group_by.extend(panels);
        if !group_by.is_empty() {
            let keys = group_by.iter().map(|k| (k.clone(), SortDir::Asc)).collect();
            return Ok(QueryPlan::Order {
                input: Box::new(QueryPlan::Aggregation {
                    input: Box::new(filtered),
                    group_by,
                    aggregates,
                }),
                keys,
            });
        }

        Ok(QueryPlan::AggregateScalar {
            input: Box::new(filtered),
            aggregates,
        })
    }
}

/// Output column holding each error-bar group's mean (matches Mosaic's `ErrorBarMark`).
pub(crate) const ERRORBAR_AVG_COL: &str = "__avg__";

/// Output column holding each error-bar group's standard error (matches Mosaic's `ErrorBarMark`).
pub(crate) const ERRORBAR_SE_COL: &str = "__se__";

/// Lowerer for `errorbarX` and `errorbarY`.
///
/// Aggregates the value column (`x` for `errorbarX`, `y` for `errorbarY`) per
/// group into `AVG(val) AS "__avg__"` and
/// `CAST(STDDEV_SAMP(val) / SQRT(COUNT(val)) AS DOUBLE) AS "__se__"`, matching
/// Mosaic's `ErrorBarMark` SQL columns. `ci` is intentionally not baked into
/// SQL so parameter updates re-render intervals without re-querying DuckDB.
pub struct ErrorbarLowerer;

impl MarkLower for ErrorbarLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let (value_key, band_key) = match mark.kind {
            MarkKind::ErrorbarX => ("x", "y"),
            MarkKind::ErrorbarY => ("y", "x"),
            _ => return SimpleLowerer.lower(mark, ctx),
        };
        let (source, data_filter) = match &mark.data {
            Some(MarkData::From { source, extras, .. }) => {
                (source.clone(), data_filter_sql(extras))
            }
            _ => {
                return Err(EmitError::UnsupportedMark {
                    kind: format!("{} (requires data: {{ from: ... }})", mark.kind.wire_name()),
                })
            }
        };
        let value_col =
            opt_string(&mark.options, value_key).ok_or_else(|| EmitError::UnsupportedMark {
                kind: format!("{} (missing {value_key})", mark.kind.wire_name()),
            })?;
        let value_q = quoted_name(value_col);
        let mut predicates = vec![format!("{value_q} IS NOT NULL")];
        let mut group_by: Vec<String> = Vec::new();
        let mut push_group = |col: &str| {
            let q = quoted_name(col);
            if !group_by.contains(&q) {
                group_by.push(q);
            }
        };
        let band_q = opt_string(&mark.options, band_key).map(|col| {
            let q = quoted_name(col);
            predicates.push(format!("{q} IS NOT NULL"));
            push_group(col);
            q
        });
        let z_is_null = matches!(
            mark.options.get("z"),
            Some(ValueOrParamRef::Value(SpecValue::Null))
        );
        if !z_is_null {
            for key in ["stroke", "fill"] {
                if let Some(col) = opt_string(&mark.options, key)
                    .filter(|s| !brightfield_spec::vocab::is_colour_literal(s))
                {
                    push_group(col);
                }
            }
            if let Some(z_col) = opt_string(&mark.options, "z") {
                push_group(z_col);
            }
        }
        let existing: Vec<&str> = group_by.iter().map(String::as_str).collect();
        let facets = ctx.facet_keys(&existing);
        group_by.extend(facets.iter().cloned());

        if let Some(f) = data_filter {
            predicates.push(format!("({f})"));
        }
        let filtered = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source { table: source }),
            predicate: Predicate::Expr(predicates.join(" AND ")),
        };

        let aggregates = vec![
            AggregateExpr::Call(AggregateCall {
                func: AggregateFunction::Avg,
                args: vec![value_q.clone()],
                filter: None,
                cast: Some("DOUBLE".to_string()),
                alias: Some(quoted_name(ERRORBAR_AVG_COL)),
            }),
            AggregateExpr::Raw(format!(
                "CAST(STDDEV_SAMP({value_q}) / SQRT(COUNT({value_q})) AS DOUBLE) AS {}",
                quoted_name(ERRORBAR_SE_COL)
            )),
        ];

        if group_by.is_empty() {
            return Ok(QueryPlan::AggregateScalar {
                input: Box::new(filtered),
                aggregates,
            });
        }

        let avg_q = quoted_name(ERRORBAR_AVG_COL);
        let sort = opt_sort(&mark.options);
        let aggregated = QueryPlan::Aggregation {
            input: Box::new(filtered),
            group_by: group_by.clone(),
            aggregates,
        };
        if let (Some(sort), Some(band)) = (sort, band_q.as_deref()) {
            let extra_groups: Vec<String> = group_by
                .iter()
                .filter(|k| k.as_str() != band)
                .cloned()
                .collect();
            if !facets.is_empty() || (sort.1.is_some() && !extra_groups.is_empty()) {
                return Ok(apply_split_sort(
                    aggregated,
                    &avg_q,
                    Some(band),
                    sort,
                    &extra_groups,
                ));
            }
            let dir = if sort.0 { SortDir::Desc } else { SortDir::Asc };
            let mut keys = vec![(avg_q, dir), (band.to_string(), SortDir::Asc)];
            for key in extra_groups {
                keys.push((key, SortDir::Asc));
            }
            let ordered = QueryPlan::Order {
                input: Box::new(aggregated),
                keys,
            };
            return Ok(match sort.1 {
                Some(n) => QueryPlan::Limit {
                    input: Box::new(ordered),
                    limit: usize::try_from(n).unwrap_or(usize::MAX),
                    offset: None,
                },
                None => ordered,
            });
        }

        Ok(QueryPlan::Order {
            input: Box::new(aggregated),
            keys: group_by.into_iter().map(|k| (k, SortDir::Asc)).collect(),
        })
    }
}

/// Lowerer for density marks (density, densityX, densityY).
///
/// Emits a binning + group-count plan whose binned axis is the bucket **centre
/// in data units, aliased to the channel column name** (so it flows through
/// generic scale inference like an ordinary positional column):
///   1D: SELECT <centre(x)> AS "x", COUNT(*) FROM source GROUP BY 1
///   2D: same with both x and y centres
///
/// The lowerer reads `bins` (or `thresholds`) from the mark's option bag.
/// Default is 100 to match Mosaic's reference implementation (spec 2026-04-28
/// statistical-marks implementation note). The bin width is computed
/// from the column extent at render time — for the SQL pass we use a fixed
/// bucket count and let DuckDB compute extents via subqueries.
pub struct DensityLowerer {
    pub kind: DensityLowerKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DensityLowerKind {
    /// `densityY`: bins x, and the curve rises along y.
    BinX,
    /// `densityX`: bins y, and the curve rises along x.
    BinY,
    /// `density` — 2D density on both axes.
    #[allow(clippy::upper_case_acronyms)]
    TwoD,
}

/// Each column or expression a mark cuts into a grid of cells, as the table it
/// is read from and its SQL. A binned one is given as the value it bins. The
/// engine asks DuckDB which are dates and hands the answer back as
/// [`SourceFacts::dates`].
#[must_use]
pub fn grid_operands(
    spec: &brightfield_spec::ast::Spec,
    facts: &SourceFacts,
) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for mark in crate::emit::collect_marks(spec) {
        let cuts_a_grid = matches!(
            mark.kind,
            MarkKind::Density
                | MarkKind::DensityX
                | MarkKind::DensityY
                | MarkKind::Raster
                | MarkKind::Heatmap
                | MarkKind::Contour
                | MarkKind::DenseLine
                | MarkKind::RasterTile
        );
        let Some(MarkData::From { source, .. }) = mark.data.as_ref().filter(|_| cuts_a_grid) else {
            continue;
        };
        for channel in ["x", "y"] {
            let value = match mark.options.get(channel) {
                Some(ValueOrParamRef::Value(SpecValue::String(column))) => {
                    Some(quoted_name(column))
                }
                Some(ValueOrParamRef::Value(SpecValue::Transform(t))) => match t.as_bin() {
                    Some((operand, _)) => operand.to_sql(),
                    None => t.expr.to_sql(),
                },
                _ => None,
            };
            if let Some(value) = value {
                let operand = (facts.table(source, &spec.params).to_string(), value);
                if !found.contains(&operand) {
                    found.push(operand);
                }
            }
        }
    }
    found
}

/// How a grid's axis measures its column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GridAxis {
    /// By the number itself.
    Number,
    /// By its time in microseconds, since DuckDB cannot divide one span of
    /// time by another. A cell's centre is given back as a time.
    Time { zoned: bool },
}

impl GridAxis {
    fn of(ctx: &LowerCtx<'_>, table: &str, column: &str) -> Self {
        let operand = (table.to_string(), quoted_name(column));
        if ctx.dates.contains(&operand) {
            Self::Time {
                zoned: ctx.zoned.contains(&operand),
            }
        } else {
            Self::Number
        }
    }
}

impl MarkLower for DensityLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let source = match &mark.data {
            Some(MarkData::From { source, .. }) => source.clone(),
            _ => {
                return Err(EmitError::UnsupportedMark {
                    kind: mark.kind.wire_name().to_string(),
                })
            }
        };

        // A count below one is none, here as in the renderer's own reading of it.
        let count = |key| opt_f64(&mark.options, key).filter(|n| *n >= 1.0);
        let bin_count = count("thresholds")
            .or_else(|| count("bins"))
            .map(|f| f as i64)
            .unwrap_or(100);

        // Resolve required columns.
        let x_col = opt_string(&mark.options, "x");
        let y_col = opt_string(&mark.options, "y");

        let usable_domain =
            |axis: GridAxis,
             scale: ScaleCurve,
             reading: &brightfield_spec::layout::DomainReading| {
                (axis == GridAxis::Number)
                    .then(|| reading.ends())
                    .flatten()
                    .filter(|&(lo, _)| !(scale.kind == ScaleType::Log && lo <= 0.0))
            };

        let one_way = |column: &str, measured, curve, domain| {
            if !density_in_pixels(mark) {
                return build_density_1d(&source, column, measured, domain, bin_count);
            }
            let axis = CurveAxis {
                column,
                measured,
                curve,
                domain,
            };
            curve_plan(&source, &axis, curve_bins(mark), &density_groups(mark))
        };

        match self.kind {
            DensityLowerKind::BinX => {
                let x = x_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "densityY (missing x: it takes its values from x, and densityX takes them from y)".to_string(),
                })?;
                let x_axis = GridAxis::of(ctx, &source, x);
                let x_domain = usable_domain(x_axis, ctx.scales.x, &ctx.domains.x);
                Ok(one_way(x, x_axis, ctx.scales.x, x_domain))
            }
            DensityLowerKind::BinY => {
                let y = y_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "densityX (missing y: it takes its values from y, and densityY takes them from x)".to_string(),
                })?;
                let y_axis = GridAxis::of(ctx, &source, y);
                let y_domain = usable_domain(y_axis, ctx.scales.y, &ctx.domains.y);
                Ok(one_way(y, y_axis, ctx.scales.y, y_domain))
            }
            DensityLowerKind::TwoD => {
                let x = x_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "density (missing x)".to_string(),
                })?;
                let y = y_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "density (missing y)".to_string(),
                })?;
                let measured = (mark.kind == MarkKind::Raster)
                    .then(|| opt_aggregate(&mark.options, "fill"))
                    .flatten()
                    .map(|measured| match measured {
                        AggregateExpr::Call(call)
                            if call.alias.as_deref() != Some(HEX_COUNT_COL) =>
                        {
                            AggregateExpr::Call(AggregateCall {
                                alias: brightfield_spec::transform::measured_apart(mark)
                                    .map(|name| quoted_name(&name))
                                    .or(call.alias),
                                ..call
                            })
                        }
                        measured => measured,
                    });
                let x_axis = GridAxis::of(ctx, &source, x);
                let y_axis = GridAxis::of(ctx, &source, y);
                let x_domain = usable_domain(x_axis, ctx.scales.x, &ctx.domains.x);
                let y_domain = usable_domain(y_axis, ctx.scales.y, &ctx.domains.y);
                Ok(build_density_2d(
                    &source,
                    (x, x_axis, x_domain),
                    (y, y_axis, y_domain),
                    bin_count,
                    measured,
                ))
            }
        }
    }
}

/// Format a finite float as a SQL DOUBLE literal so `FLOAT` columns widen to
/// `DOUBLE` before bin subtraction/division and negative values stay unambiguous.
pub(crate) fn sql_f64_literal(v: f64) -> String {
    format!("CAST({v:?} AS DOUBLE)")
}

/// Portable data-unit **centre** of the equiwidth bucket containing `col`, over
/// `domain` (when the plot fixed the axis's numeric ends) or the column's
/// `[min, max]` range split into `bins` buckets, cast to DOUBLE.
///
/// The statistical-mark renderers expect bin centres *in data units* — the
/// curve then maps through the ordinary positional scale and the axis reads in
/// data units. The earlier lowerer emitted the 1-based bucket *index*, which the
/// renderer never positioned correctly: half of the statistical-mark contract
/// bug (the other half — aliasing the output to the channel column, below).
/// DuckDB's `width_bucket` is also absent from the bundled libduckdb (first-
/// render follow-up #4), so this stays expressed with portable `floor`.
///
/// With `w = (hi - lo)/bins` and 0-based bucket `b = floor((v - lo)/(hi - lo)·bins)`,
/// the centre is `lo + (b + 0.5)·w`, i.e.
/// `lo + (floor((v - lo)/(hi - lo)·bins) + 0.5)·(hi - lo)/bins`. `nullif` guards
/// the all-equal (`hi == lo`) degenerate case. `least(b, bins - 1)` folds the
/// maximum value (where `(v - lo)/(hi - lo) == 1` ⇒ `floor == bins`) into the top
/// legitimate bucket instead of a phantom bucket centred half a bin past `hi`.
///
/// Over dates and times the same sum is done in microseconds and the centre is
/// a timestamp, so the axis is a time axis and a brush on it compares times.
pub(crate) fn equiwidth_bin_centre(
    table: &str,
    col: &str,
    axis: GridAxis,
    domain: Option<(f64, f64)>,
    bins: i64,
) -> String {
    let col_q = quoted_name(col);
    let table_q = quoted_name(table);
    let measured = |value: String| match axis {
        GridAxis::Number => value,
        GridAxis::Time { .. } => format!("epoch_us({value})"),
    };
    let (lo, hi) = match (axis, domain) {
        (GridAxis::Number, Some((lo, hi))) => (sql_f64_literal(lo), sql_f64_literal(hi)),
        _ => (
            measured(format!("(SELECT min({col_q}) FROM {table_q})")),
            measured(format!("(SELECT max({col_q}) FROM {table_q})")),
        ),
    };
    let index = equiwidth_bin_index(&measured(col_q), &lo, &hi, bins);
    let centre = format!("{lo} + ({index} + 0.5) * ({hi} - {lo}) / {bins}");
    match axis {
        GridAxis::Number => format!("CAST({centre} AS DOUBLE)"),
        GridAxis::Time { zoned: false } => format!("make_timestamp(CAST({centre} AS BIGINT))"),
        GridAxis::Time { zoned: true } => {
            crate::ir::zoned_instant(&format!("CAST({centre} AS BIGINT)"))
        }
    }
}

/// Row filter for one grid axis: non-null, and bounded to `[lo, hi]` when the
/// plot fixed the axis's numeric domain.
pub(crate) fn grid_axis_filter(col_q: &str, domain: Option<(f64, f64)>) -> String {
    match domain {
        Some((lo, hi)) => format!(
            "{col_q} IS NOT NULL AND {col_q} >= {} AND {col_q} <= {}",
            sql_f64_literal(lo),
            sql_f64_literal(hi)
        ),
        None => format!("{col_q} IS NOT NULL"),
    }
}

/// The 0-based equiwidth bucket of `value` over `[lo, hi]` split into `bins`
/// buckets, as a SQL expression (DOUBLE, not yet cast to an integer).
///
/// `value`, `lo` and `hi` are SQL expressions. The density lowerers pass
/// whole-table min/max subqueries as the edges; the region grid passes the
/// plot's view extent as literals, and both bin by this one expression so a
/// grid cell and a density cell agree. `least(.., bins - 1)` folds the top edge
/// into the last bucket, and `nullif` guards a zero-width range.
pub(crate) fn equiwidth_bin_index(value: &str, lo: &str, hi: &str, bins: i64) -> String {
    let top = bins - 1;
    format!("least(floor(({value} - {lo}) / nullif({hi} - {lo}, 0) * {bins}), {top})")
}

/// The per-bucket occupancy count as a typed aggregate call — renders
/// `CAST(COUNT(*) AS DOUBLE) AS __bf_count`, byte-identical to the string form
/// it replaced. Shared by the density lowerers and by [`RectLowerer`]'s binned
/// histogram, which reads the same reserved column on the renderer side.
pub(crate) fn density_count_expr() -> AggregateExpr {
    AggregateExpr::Call(AggregateCall {
        func: AggregateFunction::Count,
        args: vec!["*".to_string()],
        filter: None,
        cast: Some("DOUBLE".to_string()),
        alias: Some("__bf_count".to_string()),
    })
}

/// Build a 1D density plan: bin `col` into equiwidth buckets, group by bucket,
/// and emit the bucket **centre aliased to the channel column name** (so generic
/// scale inference and `ChannelMap::get` treat it like any positional column)
/// alongside the per-bucket `count`.
fn build_density_1d(
    table: &str,
    col: &str,
    axis: GridAxis,
    domain: Option<(f64, f64)>,
    bins: i64,
) -> QueryPlan {
    let col_q = quoted_name(col);
    let centre_expr = format!(
        "{} AS {col_q}",
        equiwidth_bin_centre(table, col, axis, domain, bins)
    );
    // Occupancy is aliased to the reserved `__bf_count` (not `count`) so it can't
    // collide with the bin centre when a density channel is bound to a column
    // literally named `count`. The renderer reads it as `DENSITY_COUNT_COL`.
    let count_expr = density_count_expr();

    // ORDER BY the bucket centre: GROUP BY output order is unspecified in
    // DuckDB, and the density/raster renderers draw in row order — a different
    // draw order blends anti-aliased cell edges differently, so unordered rows
    // make repeated renders differ at the byte level.
    QueryPlan::Order {
        input: Box::new(QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Filter {
                input: Box::new(QueryPlan::Source {
                    table: table.to_string(),
                }),
                predicate: Predicate::Expr(grid_axis_filter(&col_q, domain)),
            }),
            group_by: vec![centre_expr],
            aggregates: vec![count_expr],
        }),
        keys: vec![(col_q, SortDir::Asc)],
    }
}

/// Build a 2D density plan: equiwidth-bin both x and y, group by both, and emit
/// each axis's bucket centre aliased to its channel column name (plus `count`,
/// and `measured`, a raster's own value for each cell).
fn build_density_2d(
    table: &str,
    (x_col, x_axis, x_domain): (&str, GridAxis, Option<(f64, f64)>),
    (y_col, y_axis, y_domain): (&str, GridAxis, Option<(f64, f64)>),
    bins: i64,
    measured: Option<AggregateExpr>,
) -> QueryPlan {
    let x_q = quoted_name(x_col);
    let y_q = quoted_name(y_col);
    let x_centre = format!(
        "{} AS {x_q}",
        equiwidth_bin_centre(table, x_col, x_axis, x_domain, bins)
    );
    let y_centre = format!(
        "{} AS {y_q}",
        equiwidth_bin_centre(table, y_col, y_axis, y_domain, bins)
    );
    // Reserved occupancy alias — see build_density_1d. A count of one column's
    // values is returned under the same name, and stands in for it.
    let aggregates = match measured {
        Some(AggregateExpr::Call(call)) if call.alias.as_deref() == Some(HEX_COUNT_COL) => {
            vec![AggregateExpr::Call(call)]
        }
        measured => std::iter::once(density_count_expr())
            .chain(measured)
            .collect(),
    };
    let predicate = format!(
        "{} AND {}",
        grid_axis_filter(&x_q, x_domain),
        grid_axis_filter(&y_q, y_domain)
    );

    // Deterministic row order (x centre, then y centre) — see build_density_1d.
    QueryPlan::Order {
        input: Box::new(QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Filter {
                input: Box::new(QueryPlan::Source {
                    table: table.to_string(),
                }),
                predicate: Predicate::Expr(predicate),
            }),
            group_by: vec![x_centre, y_centre],
            aggregates,
        }),
        keys: vec![(x_q, SortDir::Asc), (y_q, SortDir::Asc)],
    }
}

/// Contour's lowerer: `DensityLowerer { TwoD }` behind an attribute shield.
///
/// On a contour mark `thresholds` counts ISO-LEVELS (Mosaic semantics,
/// consumed by the renderer); `DensityLowerer` reads `thresholds` as its SQL
/// BIN count. The shield strips `thresholds` from the option bag before
/// delegating, so the collision can never reach the emitted SQL — `bins`
/// stays available to size the grid. This is a registration-layer concern
/// only; the parser is untouched (density marks).
pub struct ContourAttrShield {
    inner: DensityLowerer,
}

impl MarkLower for ContourAttrShield {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let mut shielded = mark.clone();
        shielded.options.shift_remove("thresholds");
        self.inner.lower(&shielded, ctx)
    }
}

/// Reserved geometry columns the hexbin lowerer emits (constant per row): the
/// hexagon half-width and half-height in DATA units. The renderer reconstructs
/// the six pointy-top vertices from these, so the hex is regular on screen by
/// construction and survives live rebuilds without a bin-step recovery. Must
/// match `brightfield-render`'s `HEX_DX_COL` / `HEX_DY_COL`.
const HEX_DX_COL: &str = "__bf_hex_dx";
const HEX_DY_COL: &str = "__bf_hex_dy";

/// Reserved RAW-extent columns (constant per row): the raw table `min`/`max` of
/// the x/y channels — the extent the lowerer binned in pixel space over. The
/// renderer widens the positional scales from THESE (raw-anchored domain), not
/// the occupied-centre span, so the widened domain encodes the exact raw
/// pixel→data pitch and a sibling hexgrid can reconstruct the lattice exactly.
/// Must match `brightfield-render`'s `HEX_X0_COL` … `HEX_Y1_COL`.
const HEX_X0_COL: &str = "__bf_hex_x0";
const HEX_X1_COL: &str = "__bf_hex_x1";
const HEX_Y0_COL: &str = "__bf_hex_y0";
const HEX_Y1_COL: &str = "__bf_hex_y1";

/// Reserved count column (shared with the density lowerers) — a `fill: {count:}`
/// hexbin aggregates into this. Must match `DENSITY_COUNT_COL` in the renderer.
const HEX_COUNT_COL: &str = "__bf_count";

/// Default `binWidth` in pixels — Mosaic's hexbin default.
const DEFAULT_BIN_WIDTH: f64 = 20.0;

/// Fallback plot AREA (pixels) when the lower context carries no plot extent
/// (a mark outside any plot). Mosaic default plot 640×400 minus the default
/// margins (60 horizontal, 50 vertical) — see `brightfield-sql::emit`.
pub(crate) const FALLBACK_PLOT_PX: (f64, f64) = (640.0 - 60.0, 400.0 - 50.0);

/// Lowerer for the hexbin mark — Mosaic's flagship at-scale mark.
///
/// Hexbin is SELF-AGGREGATING: the `fill: {count:}` / `fill: {avg: col}`
/// channel carries the aggregate. `binWidth` is a PIXEL quantity (default 20),
/// so binning happens in **pixel space** (hexes look regular on screen, as
/// d3-hexbin / Observable Plot draw them): each point's `(x, y)` is normalised
/// into the plot's pixel extent (a static emit-time size × SQL-side min/max
/// extents), transformed to axial hex coordinates and **cube-rounded** to the
/// nearest pointy-top hex at hex size `r = binWidth / √3` (so the horizontal
/// centre spacing equals `binWidth` — verified against Observable Plot's
/// `hexbin`: `dx = binWidth`, `dy = binWidth·√3/2`, `r = binWidth/√3`).
///
/// The lowerer GROUP BYs the hex cell and emits, per hex, the centre in DATA
/// units (aliased to the x/y channel columns, so it flows through the ordinary
/// positional scales), the aggregate (`__bf_count` for count, the source column
/// for avg), and the constant hex half-extents `__bf_hex_dx`/`__bf_hex_dy` in
/// data units. Deterministic `ORDER BY` on the emitted centres (the #42 jitter
/// class). All arithmetic — no `width_bucket` (absent from the bundled
/// libduckdb; the density-lowerer precedent).
///
/// `binWidth` is literal-only in v1 (`binWidth: $param` threading is deferred).
pub struct HexbinLowerer;

impl MarkLower for HexbinLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let (source, filter) = match &mark.data {
            Some(MarkData::From { source, extras, .. }) => {
                (source.clone(), data_filter_sql(extras))
            }
            _ => {
                return Err(EmitError::UnsupportedMark {
                    kind: "hexbin (requires data: { from: ... })".to_string(),
                })
            }
        };
        let x_col = opt_string(&mark.options, "x").ok_or_else(|| EmitError::UnsupportedMark {
            kind: "hexbin (missing x)".to_string(),
        })?;
        let y_col = opt_string(&mark.options, "y").ok_or_else(|| EmitError::UnsupportedMark {
            kind: "hexbin (missing y)".to_string(),
        })?;
        let bin_width = opt_f64(&mark.options, "binWidth").unwrap_or(DEFAULT_BIN_WIDTH);
        let (plot_w, plot_h) = ctx.plot_px.unwrap_or(FALLBACK_PLOT_PX);
        // Default aggregate is count (Mosaic's hexbin default fill).
        let agg = opt_aggregate(&mark.options, "fill")
            .unwrap_or_else(|| hex_aggregate_expr(&(AggregateFunc::Count, None)));

        Ok(build_hexbin_plan(HexbinInputs {
            table: &source,
            x_col,
            y_col,
            bin_width,
            plot_w,
            plot_h,
            agg: &agg,
            filter: filter.as_deref(),
        }))
    }
}

/// The aggregate the mark puts on `key`, as an output of its grouping: one of
/// the five a [`SpecValue::Aggregate`] holds, or an aggregating transform.
pub(crate) fn opt_aggregate(
    options: &IndexMap<String, ValueOrParamRef<SpecValue>>,
    key: &str,
) -> Option<AggregateExpr> {
    match options.get(key)? {
        ValueOrParamRef::Value(SpecValue::Aggregate { func, column }) => {
            Some(hex_aggregate_expr(&(*func, column.clone())))
        }
        ValueOrParamRef::Value(SpecValue::Transform(t)) if t.expr.aggregates() => {
            crate::computed::aggregate_expr(key, t).ok()
        }
        _ => None,
    }
}

/// Borrowed inputs for [`build_hexbin_plan`].
struct HexbinInputs<'a> {
    table: &'a str,
    x_col: &'a str,
    y_col: &'a str,
    bin_width: f64,
    plot_w: f64,
    plot_h: f64,
    agg: &'a AggregateExpr,
    filter: Option<&'a str>,
}

/// Build the hexbin QueryPlan. See [`HexbinLowerer`] for the geometry.
fn build_hexbin_plan(inputs: HexbinInputs<'_>) -> QueryPlan {
    let HexbinInputs {
        table,
        x_col,
        y_col,
        bin_width,
        plot_w,
        plot_h,
        agg,
        filter,
    } = inputs;
    // √3 and the hex size. size = binWidth/√3 makes the horizontal centre
    // spacing exactly binWidth (Observable Plot parity). (`f64::consts::SQRT_3`
    // is still unstable at the 1.95 floor, so the literal is pinned here.)
    let sqrt3 = 1.732_050_807_568_877_2_f64;
    let size = bin_width / sqrt3;

    // The data filter (`data: { filter }`) must scope BOTH the binned rows and
    // the extent subqueries — binning over the unfiltered extent would shift
    // every centre and let filtered-out rows widen the plot (F4). Push it into
    // the extent WHERE and AND it into the row predicate.
    let extent_where = filter.map(|f| format!(" WHERE ({f})")).unwrap_or_default();

    // Raw-table extents as correlated scalar subqueries (density precedent).
    let x_q = quoted_name(x_col);
    let y_q = quoted_name(y_col);
    let table_q = quoted_name(table);
    let xmin = format!("(SELECT min({x_q}) FROM {table_q}{extent_where})");
    let xmax = format!("(SELECT max({x_q}) FROM {table_q}{extent_where})");
    let ymin = format!("(SELECT min({y_q}) FROM {table_q}{extent_where})");
    let ymax = format!("(SELECT max({y_q}) FROM {table_q}{extent_where})");

    // Point → pixel space over the plot AREA. A DEGENERATE axis (constant value
    // / single row → span 0) maps every point to the plot MIDPOINT rather than
    // NULL (d3's degenerate-domain → range-midpoint): binning then still yields
    // real centres — one hex, or one line of hexes when the other axis varies —
    // instead of the whole mark vanishing on a NULL centre (F3; the density
    // lowerer's graceful precedent).
    let half_w = plot_w / 2.0;
    let half_h = plot_h / 2.0;
    let px = format!(
        "(CASE WHEN ({xmax} - {xmin}) = 0 THEN {half_w} \
         ELSE ({x_q} - {xmin}) / ({xmax} - {xmin}) * {plot_w} END)"
    );
    let py = format!(
        "(CASE WHEN ({ymax} - {ymin}) = 0 THEN {half_h} \
         ELSE ({y_q} - {ymin}) / ({ymax} - {ymin}) * {plot_h} END)"
    );

    // Pixel → axial (pointy-top), hex size `size`.
    let qf = format!(
        "(({frac} * {px} - {third} * {py}) / {size})",
        frac = sqrt3 / 3.0,
        third = 1.0 / 3.0
    );
    let rf = format!("(({twothirds} * {py}) / {size})", twothirds = 2.0 / 3.0);

    let row_filter = filter.map(|f| format!(" AND ({f})")).unwrap_or_default();
    let filtered = QueryPlan::Filter {
        input: Box::new(QueryPlan::Source {
            table: table.to_string(),
        }),
        predicate: Predicate::Expr(format!(
            "{x_q} IS NOT NULL AND {y_q} IS NOT NULL{row_filter}"
        )),
    };
    // Layer 1: fractional axial coordinates.
    let axial = QueryPlan::Projection {
        input: Box::new(filtered),
        columns: vec![
            "*".to_string(),
            format!("{qf} AS __bf_qf"),
            format!("{rf} AS __bf_rf"),
        ],
    };
    // Layer 2: the three cube-rounded integer coordinates (x=q, z=r, y=-q-r).
    let rounded = QueryPlan::Projection {
        input: Box::new(axial),
        columns: vec![
            "*".to_string(),
            "round(__bf_qf) AS __bf_rx".to_string(),
            "round(-__bf_qf - __bf_rf) AS __bf_ry".to_string(),
            "round(__bf_rf) AS __bf_rz".to_string(),
        ],
    };
    // Layer 3: cube-round resolution → final axial (q, r). The component with
    // the largest rounding error is recomputed from the other two.
    let xd = "abs(__bf_rx - __bf_qf)";
    let yd = "abs(__bf_ry - (-__bf_qf - __bf_rf))";
    let zd = "abs(__bf_rz - __bf_rf)";
    let q_expr =
        format!("CASE WHEN {xd} > {yd} AND {xd} > {zd} THEN (-__bf_ry - __bf_rz) ELSE __bf_rx END");
    let r_expr = format!(
        "CASE WHEN {xd} > {yd} AND {xd} > {zd} THEN __bf_rz \
         WHEN {yd} > {zd} THEN __bf_rz ELSE (-__bf_rx - __bf_ry) END"
    );
    let hexed = QueryPlan::Projection {
        input: Box::new(rounded),
        columns: vec![
            "*".to_string(),
            format!("{q_expr} AS __bf_q"),
            format!("{r_expr} AS __bf_r"),
        ],
    };

    // Hex centre in pixel space, then back to data units (inverse of px/py).
    let cx_px = format!(
        "({size} * ({sqrt3} * __bf_q + {half_sqrt3} * __bf_r))",
        half_sqrt3 = sqrt3 / 2.0
    );
    let cy_px = format!("({size} * ({onehalf} * __bf_r))", onehalf = 1.5);
    let cx_data = format!("({xmin} + {cx_px} / {plot_w} * ({xmax} - {xmin}))");
    let cy_data = format!("({ymin} + {cy_px} / {plot_h} * ({ymax} - {ymin}))");

    // Constant hex half-extents in data units: half-width = binWidth/2 px,
    // half-height = size px, each scaled by the axis's data-per-pixel ratio.
    let dx_data = format!(
        "CAST({half_bw} / {plot_w} * ({xmax} - {xmin}) AS DOUBLE)",
        half_bw = bin_width / 2.0
    );
    let dy_data = format!("CAST({size} / {plot_h} * ({ymax} - {ymin}) AS DOUBLE)");

    // The aggregate: count → reserved column; column-taking aggregates → the
    // source column aliased to itself (so the fill channel reads it).
    let agg_expr = agg.clone();

    let aggregation = QueryPlan::Aggregation {
        input: Box::new(hexed),
        group_by: vec![
            format!("CAST({cx_data} AS DOUBLE) AS {x_q}"),
            format!("CAST({cy_data} AS DOUBLE) AS {y_q}"),
        ],
        aggregates: vec![
            // The fill aggregate is a typed call; the geometry/extent columns
            // below are constant-per-group SCALAR expressions (correlated
            // subqueries over the raw table), not aggregate calls — they stay
            // raw strings, which downstream aggregate analysis treats as
            // opaque (the designed bail-to-direct-query fallback).
            agg_expr,
            AggregateExpr::Raw(format!("{dx_data} AS {HEX_DX_COL}")),
            AggregateExpr::Raw(format!("{dy_data} AS {HEX_DY_COL}")),
            // Raw extent (constant per group) so the renderer widens the scales
            // RAW-anchored — the exactness the hexgrid reconstruction rides on.
            AggregateExpr::Raw(format!("CAST({xmin} AS DOUBLE) AS {HEX_X0_COL}")),
            AggregateExpr::Raw(format!("CAST({xmax} AS DOUBLE) AS {HEX_X1_COL}")),
            AggregateExpr::Raw(format!("CAST({ymin} AS DOUBLE) AS {HEX_Y0_COL}")),
            AggregateExpr::Raw(format!("CAST({ymax} AS DOUBLE) AS {HEX_Y1_COL}")),
        ],
    };

    // Deterministic draw order (x centre, then y centre) — the #42 jitter class.
    QueryPlan::Order {
        input: Box::new(aggregation),
        keys: vec![(x_q, SortDir::Asc), (y_q, SortDir::Asc)],
    }
}

/// Reserved HIGH bin-edge columns a binned rect emits. Keyed by AXIS rather
/// than by column, so a future doubly-binned `rect` (both axes) is not
/// foreclosed. The LOW edge takes the source column's own name instead — that
/// is what makes `group_key_provides` match, so a navigation extent resolves
/// `UnderGroupBy` rather than `Decline`, and what gives the axis its derived
/// title. Must match `brightfield-render`'s `BIN_HI_X_COL` / `BIN_HI_Y_COL`.
const BIN_HI_X_COL: &str = "__bf_bin_x2";
const BIN_HI_Y_COL: &str = "__bf_bin_y2";

/// Reserved running-total columns a GROUPED binned rect emits, one PAIR per
/// axis — the bottom and the top of each segment's place in its bin's stack.
/// Keyed by the axis the stack GROWS on, which is the one opposite the bins, so
/// a `rectY` binned on x stacks on y.
///
/// They exist because the stack is a running total over the bin's own rows, and
/// a renderer that has one row at a time cannot see the rows beneath it. A
/// window function over the aggregation does, in one pass, on the same layer's
/// own filtered rows — so a ghost layer and a filtered layer each stack their
/// own counts without either learning about the other. Must match
/// `brightfield-render`'s `STACK_LO_Y_COL` / `STACK_HI_Y_COL` pair.
const STACK_LO_X_COL: &str = "__bf_stack_x1";
const STACK_HI_X_COL: &str = "__bf_stack_x2";
const STACK_LO_Y_COL: &str = "__bf_stack_y1";
const STACK_HI_Y_COL: &str = "__bf_stack_y2";

/// Reserved columns carrying the resolved bin scheme — the snapped low extent
/// and the bin width — projected ONCE beneath the aggregation and read by both
/// edge expressions above it.
///
/// They exist so the scheme is written once. Both are constant over the whole
/// table, and inlining them where they are used would repeat a nine-deep
/// subquery eight times per mark: ~9 KB of SQL and eight `min`/`max` scans for
/// two numbers. They never reach the renderer — the aggregation projects only
/// its group keys and its count.
const BIN_LO_EXTENT_COL: &str = "__bf_bin_lo";
const BIN_STEP_COL: &str = "__bf_bin_step";

/// Mosaic's default bin-count **hint** — `binSpec`'s `steps = 25`, read from
/// `mosaic-sql/src/transforms/util/bin-step.ts`.
///
/// Emphatically NOT the density lowerer's 100: that number is a KDE grid
/// resolution, and reusing it here would put four times Mosaic's bar count on
/// every histogram brightfield draws, with non-round tick values, from the same
/// spec. The vendored corpus is a portability claim, so a difference from the
/// reference belongs in `deviations.yaml` as a considered choice — not arriving
/// by copy-paste from a lowerer that had a different job.
const DEFAULT_BIN_STEPS: i64 = 25;

/// `Math.LN10` to the bit. The reference implementation derives every logarithm
/// as `Math.log(x) / Math.LN10`; emitting DuckDB's own `log10` instead would be
/// the same value up to a rounding that decides which side of a `floor` a
/// borderline span lands on, and so which step a histogram gets.
const JS_LN10: &str = "2.302585092994046";

/// Lowerer for the rect family, handling BOTH the pre-aggregated path and the
/// **binned histogram** — `x: {bin: col}` with `y: {count:}` and its transpose.
///
/// When the parser lifted a positional [`SpecValue::Bin`], this GROUP BYs the
/// two bin edges and counts; otherwise it delegates to [`SimpleLowerer`] and the
/// shipped explicit-interval rect path stays byte-for-byte identical.
///
/// **Why the lowerer and not the renderer.** Binning here is forced, not
/// preferred: `apply_selection_filter` threads a crossfilter predicate *beneath*
/// an `Aggregation`, and `axis_pushdown` resolves a navigation extent to
/// `UnderGroupBy` when a group key aliases back to the channel column. Both
/// arrive free with an `Aggregation` and are unreachable if binning happens at
/// draw time — which is the whole point of a histogram you can brush.
pub struct RectLowerer;

impl MarkLower for RectLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let Some((axis, operand, steps)) = positional_bin(&mark.options) else {
            // Pre-aggregated rect — unchanged (rect-histogram.png byte-identical).
            return SimpleLowerer.lower(mark, ctx);
        };
        let (source, filter) = match &mark.data {
            Some(MarkData::From { source, extras, .. }) => {
                (source.clone(), data_filter_sql(extras))
            }
            _ => {
                return Err(EmitError::UnsupportedMark {
                    kind: "rect (a binned rect requires data: { from: ... })".to_string(),
                })
            }
        };

        let kind = ctx.scales.axis(match axis {
            BinAxis::X => PlotAxis::X,
            BinAxis::Y => PlotAxis::Y,
        });
        let row_filter = filter.map(|f| format!(" AND ({f})")).unwrap_or_default();
        // A log axis has no logarithm at or below zero, and Mosaic drops those
        // rows rather than placing them somewhere the reader would read as a
        // value. The same predicate goes on the bin scheme's own extent query
        // below, so the dropped rows cannot set the low edge either.
        let value = operand.sql();
        let domain_filter = nonpositive_filter(&value, kind);
        let filtered = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source {
                table: source.clone(),
            }),
            predicate: Predicate::Expr(format!("{value} IS NOT NULL{domain_filter}{row_filter}")),
        };

        // The bin scheme is resolved over the WHOLE table and carried alongside
        // the rows. Two consequences, both wanted: the edges are written once
        // rather than eight times, and the extent does not move when a brush
        // narrows the rows — a cross-filtered histogram whose bars re-bin on
        // every drag is not a histogram. Mosaic reaches the same place from the
        // other direction, asking for the field's min/max as *stats* and handing
        // `binHistogram` a fixed numeric extent.
        //
        // A selection predicate lands between this projection and the
        // aggregation (`apply_selection_filter` filters an aggregation's direct
        // input), and the projection passes `*` through, so the brushed column
        // is still in scope where the predicate is applied.
        //
        // An expression is computed once here, under its own name, and binned
        // by that name from then on, as a column would be. The name is what
        // the low edge is aliased back to, so a navigation extent that pushes
        // under the GROUP BY lands where that name is in scope.
        let scheme =
            NumberScheme::hinted(steps.filter(|s| *s > 0).unwrap_or(DEFAULT_BIN_STEPS) as f64);
        let mut columns = vec!["*".to_string()];
        let binned_value = match &operand {
            BinOperand::Column(_) => value.clone(),
            BinOperand::Expression(_) => {
                let name = quoted_name(operand.name());
                columns.push(format!("{value} AS {name}"));
                name
            }
        };
        columns.push(format!(
            "{} AS {BIN_LO_EXTENT_COL}",
            bin_spec_field(&source, &value, &scheme, BinSpecField::Min, kind)
        ));
        columns.push(format!(
            "{} AS {BIN_STEP_COL}",
            bin_spec_field(&source, &value, &scheme, BinSpecField::Alpha, kind)
        ));
        let binned = QueryPlan::Projection {
            input: Box::new(filtered),
            columns,
        };

        let hi_col = match axis {
            BinAxis::X => BIN_HI_X_COL,
            BinAxis::Y => BIN_HI_Y_COL,
        };
        // A `fill:` or `z:` naming a column splits each bin into one row per
        // category. The bin edges alone would collapse those rows back into one
        // bar, so each category joins them as a group key, and the stack
        // offsets that place each segment above the ones beneath it are
        // computed here rather than at draw time — see [`stack_exprs`].
        let fill_col = grouping_fill(&mark.options);
        let style = MarkStyle::of(mark, ctx.params);
        let z_name = match &style.series {
            brightfield_spec::layout::Series::Column(col) => Some(col.as_str()),
            _ => None,
        };
        let edge = |offset| bin_edge(&binned_value, BIN_LO_EXTENT_COL, BIN_STEP_COL, offset, kind);
        let low_edge = edge(0.0);
        let mut group_by = vec![
            format!("{low_edge} AS {binned_value}"),
            format!("{} AS {hi_col}", edge(1.0)),
        ];
        let mut aggregates = vec![density_count_expr()];
        // Deterministic row order — the same reason the density lowerers order:
        // GROUP BY output order is unspecified in DuckDB and the renderer draws
        // in row order.
        let mut keys = vec![(binned_value.clone(), SortDir::Asc)];
        let fill_q = fill_col.map(quoted_name);
        let z_q = z_name.map(quoted_name);
        let mut group_cols: Vec<String> = Vec::new();
        let mut group_lookup: Vec<(String, String)> =
            vec![(operand.name().to_string(), low_edge.clone())];
        if let (Some(fill), Some(fq)) = (fill_col, fill_q.as_deref()) {
            if !group_cols.iter().any(|c| c == fq) && fq != binned_value {
                group_cols.push(fq.to_string());
                group_lookup.push((fill.to_string(), fq.to_string()));
            }
        }
        if let (Some(z), Some(zq)) = (z_name, z_q.as_deref()) {
            if !group_cols.iter().any(|c| c == zq) && zq != binned_value {
                group_cols.push(zq.to_string());
                group_lookup.push((z.to_string(), zq.to_string()));
            }
        }
        // Each panel of a split plot has its own bars, so its columns are group
        // keys too, and a stack starts again in each panel.
        let mut held: Vec<&str> = vec![binned_value.as_str()];
        for col in &group_cols {
            held.push(col.as_str());
        }
        for facet in ctx.facet_keys(&held) {
            group_by.push(facet.clone());
            keys.push((facet, SortDir::Asc));
        }
        for facet in ctx.facets.columns() {
            let fq = quoted_name(facet);
            if !group_lookup.iter().any(|(name, _)| name == facet) {
                group_lookup.push((facet.to_string(), fq));
            }
        }
        let mark_normalizes = matches!(style.offset, Some(MarkStackOffset::Normalize))
            || (style.offset.is_none() && ctx.stack_offset == StackOffset::Normalize);
        if !group_cols.is_empty() {
            for col in &group_cols {
                group_by.push(col.clone());
            }
            let mut partition = low_edge;
            for facet in ctx.facet_keys(&[&binned_value]) {
                partition.push_str(", ");
                partition.push_str(&facet);
            }
            let z_col = match &style.series {
                brightfield_spec::layout::Series::Column(col) => group_lookup
                    .iter()
                    .find(|(name, _)| name == col)
                    .map(|(_, expr)| expr.as_str()),
                brightfield_spec::layout::Series::ByColour => fill_q.as_deref(),
                brightfield_spec::layout::Series::One => None,
            };
            let (offset, order_sql) = sql_stack_config(
                mark,
                ctx,
                &group_cols,
                "CAST(COUNT(*) AS DOUBLE)",
                z_col,
                |col| {
                    group_lookup
                        .iter()
                        .find(|(name, _)| name == col)
                        .map(|(_, expr)| expr.clone())
                },
            );
            aggregates.extend(stack_exprs(&Stack {
                partition: &partition,
                order: &order_sql,
                measure: "CAST(COUNT(*) AS DOUBLE)",
                signed: false,
                axis,
                offset,
            }));
            for col in &group_cols {
                keys.push((col.clone(), SortDir::Asc));
            }
        } else if mark_normalizes {
            // An ungrouped binned count rect (such as a grey ghost layer behind
            // a grouped stacked foreground) shares the plot's value axis with
            // its grouped sibling. Under `stackOffset: normalize` every
            // occupied bin is 100% of itself (`[0.0, 1.0]`); emitting raw
            // counts alone would keep the shared axis on raw counts and crush
            // the normalised sibling down to `< 1` pixel.
            let (lo_col, hi_col) = axis.stack_columns();
            aggregates.push(AggregateExpr::Raw(format!(
                "CAST(0.0 AS DOUBLE) AS {lo_col}"
            )));
            aggregates.push(AggregateExpr::Raw(format!(
                "CAST(1.0 AS DOUBLE) AS {hi_col}"
            )));
        } else if fill_col.is_some() || z_name.is_some() {
            // The only splitting column (`fill:` or `z:`) is the binned column
            // itself, so each bin holds one segment from 0 to its count; emit
            // the stack columns `ChannelMap::bind_stacked_value_axis` binds.
            let (lo_col, hi_col) = axis.stack_columns();
            aggregates.push(AggregateExpr::Raw(format!(
                "CAST(0.0 AS DOUBLE) AS {lo_col}"
            )));
            aggregates.push(AggregateExpr::Raw(format!(
                "CAST(COUNT(*) AS DOUBLE) AS {hi_col}"
            )));
        }
        Ok(QueryPlan::Order {
            input: Box::new(QueryPlan::Aggregation {
                input: Box::new(binned),
                group_by,
                aggregates,
            }),
            keys,
        })
    }
}

/// Which positional axis a rect's `bin` sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinAxis {
    X,
    Y,
}

impl BinAxis {
    /// The columns a stack over bins on this axis is returned in. It grows on
    /// the axis opposite the bins.
    pub(crate) fn stack_columns(self) -> (&'static str, &'static str) {
        match self {
            Self::X => (STACK_LO_Y_COL, STACK_HI_Y_COL),
            Self::Y => (STACK_LO_X_COL, STACK_HI_X_COL),
        }
    }
}

/// The positional bin a rect carries, as `(axis, operand, steps hint)`.
fn positional_bin(
    options: &IndexMap<String, ValueOrParamRef<SpecValue>>,
) -> Option<(BinAxis, BinOperand, Option<i64>)> {
    for (key, axis) in [("x", BinAxis::X), ("y", BinAxis::Y)] {
        if let Some(ValueOrParamRef::Value(SpecValue::Bin { operand, steps })) = options.get(key) {
            return Some((axis, operand.clone(), *steps));
        }
    }
    None
}

/// `name` as a quoted SQL identifier, with any `"` inside it doubled.
pub(crate) fn quoted_name(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The column a binned rect's `fill:` splits each bin by, when it names one.
///
/// The string itself is the one discriminator — `fill: species` is a field and
/// `fill: steelblue` is constant ink — and
/// [`brightfield_spec::vocab::is_colour_literal`] is the same predicate the
/// parser asks before it lifts a grouped histogram and
/// `brightfield_render::ChannelMap::from_mark` asks before it binds the channel
/// to a column. One predicate on all three sides, so they cannot disagree about
/// which one a spec wrote.
pub(crate) fn grouping_fill(
    options: &IndexMap<String, ValueOrParamRef<SpecValue>>,
) -> Option<&str> {
    match options.get("fill") {
        Some(ValueOrParamRef::Value(SpecValue::String(s)))
            if !brightfield_spec::vocab::is_colour_literal(s) =>
        {
            Some(s)
        }
        _ => None,
    }
}

/// The two stack-offset expressions a grouped binned rect emits: where this
/// segment's slab starts on the value axis and where it ends, in the measure's
/// own units.
///
/// **A running total over the bin, in the bin's own category order.** The
/// window partitions on the bin's low edge — the same expression the GROUP BY
/// keys on, repeated rather than referenced so the partition cannot drift from
/// the grouping — and orders on the category, which is also the second sort key
/// the plan carries. Each `(bin, category)` pair is one row after the GROUP BY,
/// so the order has no ties to break and the stack is the same on every run.
///
/// `SUM(COUNT(*)) OVER (…)` is a window over an aggregate, evaluated after the
/// GROUP BY, so one SELECT produces the per-segment count and its place in the
/// stack together. Observable Plot reaches the same numbers with its `stackY`
/// transform in the client; doing it in SQL is what lets a cross-filtered layer
/// stack over the rows it kept rather than over the rows the page started with.
///
/// **Under [`StackOffset::Normalize`] both edges are divided by the same bin's
/// own total** — a second window over the same partition with no `ORDER BY`,
/// which is the whole bin rather than the running part of it. That divisor is
/// the one number this feature turns on: the LAYER's total would make every bin
/// a share of the page and the tall bins tall again, so
/// `an_occupied_bin_reaches_the_full_height_under_normalise` reads the stack
/// tops off the raster rather than the ratio off a helper.
///
/// On a plot of small multiples the caller puts the split's columns in
/// [`Stack::partition`], so a stack is over one panel's rows and not the plot's.
///
/// A bin with no rows produces no row here, so a count's divisor is positive
/// wherever it is evaluated and there is no zero to guard.
///
/// **A measure that may be below zero** (`signed`) stacks as Observable Plot's
/// `stackY` does: the segments below zero run downwards from the baseline, apart
/// from the rest. Under normalise the whole stack, from its lowest end to its
/// highest, is stretched over 0 to 1, and one of no length stays at zero.
pub(crate) fn stack_exprs(stack: &Stack<'_>) -> Vec<AggregateExpr> {
    let Stack {
        partition,
        order,
        measure,
        signed,
        axis,
        offset,
    } = stack;
    let side = if *signed {
        format!(", ({measure}) < 0")
    } else {
        String::new()
    };
    let running = format!(
        "SUM({measure}) OVER (PARTITION BY {partition}{side} ORDER BY {order} ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW)"
    );
    let whole = |of: &str| format!("SUM({of}) OVER (PARTITION BY {partition})");
    let measured = |expr: String| match offset {
        StackOffset::None => format!("({expr})"),
        StackOffset::Normalize if *signed => format!(
            "(({expr} - {}) / COALESCE(NULLIF({}, 0), 1))",
            whole(&format!("LEAST({measure}, 0)")),
            whole(&format!("ABS({measure})")),
        ),
        StackOffset::Normalize => format!("(({expr}) / ({}))", whole(measure)),
    };
    let (lo_col, hi_col) = axis.stack_columns();
    vec![
        AggregateExpr::Raw(format!(
            "{} AS {lo_col}",
            measured(format!("{running} - ({measure})"))
        )),
        AggregateExpr::Raw(format!("{} AS {hi_col}", measured(running.clone()))),
    ]
}

/// Resolve the SQL-computable stack offset and `ORDER BY` clause for a binned
/// rect. Modes requiring cross-bin or nested-window passes (`center`, `wiggle`,
/// `sum`, `appearance`, `inside-out`) fall back to unshifted `StackOffset::None`
/// edges in default order so `brightfield-render` recomputes them cleanly from
/// the emitted measure column without double-applying `reverse`.
pub(crate) fn sql_stack_config(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
    default_order: &[String],
    measure: &str,
    z_col: Option<&str>,
    grouped_col: impl Fn(&str) -> Option<String>,
) -> (StackOffset, String) {
    let style = MarkStyle::of(mark, ctx.params);
    let (base_order, order_descending) = match &style.order {
        Some(order) => {
            let (base, desc) = order.unwrap_direction();
            (Some(base), desc)
        }
        None => (None, false),
    };
    if matches!(
        style.offset,
        Some(MarkStackOffset::Center | MarkStackOffset::Wiggle)
    ) || base_order.is_some_and(StackOrder::is_whole_panel)
    {
        return (StackOffset::None, default_order.join(", "));
    }
    let offset = match style.offset {
        Some(MarkStackOffset::Normalize) => StackOffset::Normalize,
        Some(MarkStackOffset::None) => StackOffset::None,
        _ => ctx.stack_offset,
    };
    let dir = if style.reverse ^ order_descending {
        " DESC"
    } else {
        ""
    };
    let primary = match base_order {
        Some(StackOrder::Z) => z_col.map(str::to_string),
        Some(StackOrder::Value) => Some(measure.to_string()),
        Some(StackOrder::Column(col)) => grouped_col(col),
        Some(StackOrder::None) | None => None,
        _ => unreachable!("handled above"),
    };
    let mut terms: Vec<String> = Vec::new();
    if let Some(key) = primary {
        terms.push(format!("{key}{dir}"));
        for d in default_order {
            if d != &key {
                terms.push(format!("{d}{dir}"));
            }
        }
    } else {
        for d in default_order {
            terms.push(format!("{d}{dir}"));
        }
    }
    (offset, terms.join(", "))
}

/// What [`stack_exprs`] stacks.
pub(crate) struct Stack<'a> {
    /// The keys of one stack: its bin's low edge, then the split's columns.
    pub partition: &'a str,
    /// What the segments of a stack are ordered by.
    pub order: &'a str,
    /// The aggregate each segment is as long as.
    pub measure: &'a str,
    /// Whether the measure may be below zero, as a count is not.
    pub signed: bool,
    /// The axis the bins are on.
    pub axis: BinAxis,
    /// What the stack is measured against.
    pub offset: StackOffset,
}

/// One edge of the bin containing `value` (SQL: a quoted column), in data
/// units, as Mosaic's `binHistogram` writes it:
/// `b.min + alpha * FLOOR((value - b.min) / alpha)`, with the high edge taking
/// the same expression at bin offset 1.
///
/// **There is deliberately no top-bin fold here**, and its absence is the
/// difference between this and `equiwidth_bin_centre` above. The density
/// lowerer bins over the RAW extent, so the maximum value always lands one
/// bucket past the last legitimate one and has to be clamped. Mosaic's extent
/// is snapped OUTWARD to a nice step first, so the fold is not needed — and
/// where the raw maximum does fall exactly on a step boundary, Mosaic puts it
/// in a bin of its own. Clamping would be a silent divergence from the
/// reference on a shape the vendored corpus contains.
///
/// `lo` and `step` name the columns that hold the bin scheme, and `offset` is
/// how many bins to move along: 0 for the low edge and 1 for the high one,
/// which is Mosaic's own option.
pub(crate) fn bin_edge(
    value: &str,
    lo: &str,
    step: &str,
    offset: f64,
    curve: ScaleCurve,
) -> String {
    let value = bin_space_expr(value, curve);
    let index = format!("floor(({value} - {lo}) / CAST({step} AS DOUBLE))");
    let index = if offset == 0.0 {
        index
    } else {
        format!("({offset} + {index})")
    };
    let edge_in_bin_space = format!("{lo} + {step} * {index}");
    format!(
        "CAST({} AS DOUBLE)",
        from_bin_space_expr(&edge_in_bin_space, curve)
    )
}

/// The binned value (SQL: a quoted column or a parenthesised expression) as
/// the bin scheme sees it — **the space the bins are cut in**.
///
/// Mosaic's bin transform applies the scale's transform to the column before
/// it picks a bin scheme, so a log axis's bins are equal ratios rather than
/// equal widths, and the nice-step machinery below is untouched: it still cuts
/// a 1/2/5 × 10^n step, just over `log10(v)` rather than over `v`.
///
/// **`log10` and not `ln`, and this is a deviation of BASE and not of shape**
/// (`deviations.yaml` DEV-0006). `Scale::Log` normalises by the domain's own
/// span, so `ln` and `log10` place identically. What the base does move is
/// where the nice step LANDS: in log10 space a step of 1 is exactly one
/// decade, so the bin edges fall on 1, 10, 100 — the same values the axis
/// labels. In `ln` space they would fall on e, e², and the picture would
/// carry two different grids.
///
/// Symlog takes d3's own transform, `sign(v) · ln(1 + |v|/C)` with `C` = 1,
/// natural log included, because `brightfield_render::scale`'s symlog arm uses
/// exactly that and the two have to agree for a bar to stand on its edge.
///
/// A plot that writes the scale's base, constant or exponent has its bins cut in
/// that space, as Mosaic's are: with base 2 a step of 1 is one doubling. On a
/// percent axis [`ScaleCurve::constant`] is already over the column's numbers,
/// where Mosaic cuts with the number written (`deviations.yaml` DEV-0006).
pub(crate) fn bin_space_expr(value: &str, curve: ScaleCurve) -> String {
    match curve.kind {
        ScaleType::Linear => value.to_string(),
        ScaleType::Log if curve.base == 10.0 => format!("(ln({value}) / {JS_LN10})"),
        ScaleType::Log => format!("(ln({value}) / {})", curve.base.ln()),
        ScaleType::Symlog if curve.constant == 1.0 => {
            format!("(sign({value}) * ln(1 + abs({value})))")
        }
        ScaleType::Symlog => format!(
            "(sign({value}) * ln(1 + abs(({value}) / CAST({} AS DOUBLE))))",
            curve.constant
        ),
        ScaleType::Pow | ScaleType::Sqrt => {
            format!("(sign({value}) * pow(abs({value}), {}))", curve.exponent)
        }
    }
}

/// The inverse of [`bin_space_expr`]: a bin edge, computed in bin space, back
/// in the column's own units — which is what the renderer draws and what the
/// axis labels.
pub(crate) fn from_bin_space_expr(expr: &str, curve: ScaleCurve) -> String {
    match curve.kind {
        ScaleType::Linear => expr.to_string(),
        ScaleType::Log => format!("pow({}, {expr})", curve.base),
        ScaleType::Symlog if curve.constant == 1.0 => {
            format!("(sign({expr}) * (exp(abs({expr})) - 1))")
        }
        ScaleType::Symlog => format!(
            "(sign({expr}) * (exp(abs({expr})) - 1) * {})",
            curve.constant
        ),
        ScaleType::Pow | ScaleType::Sqrt => format!(
            "(sign({expr}) * pow(abs({expr}), {}))",
            1.0 / curve.exponent
        ),
    }
}

/// The extra row predicate a scale's domain forces, or the empty string.
///
/// Only `log` forces one: its transform is undefined at and below zero, and
/// Mosaic drops those rows. Symlog is defined everywhere, which is the reason
/// a spec is offered both.
fn nonpositive_filter(value: &str, curve: ScaleCurve) -> String {
    if curve.kind.drops_nonpositive() {
        format!(" AND {value} > 0")
    } else {
        String::new()
    }
}

/// The two numbers a bin scheme reduces to: the snapped low extent and the bin
/// width. Mosaic computes both in JavaScript from a stats query; brightfield has
/// no stats phase, so each is a scalar subquery over the raw table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinSpecField {
    Min,
    Alpha,
}

/// One field of the bin scheme as a scalar subquery.
///
/// The degenerate `max == min` column takes Mosaic's degenerate branch —
/// `binHistogram` returns a bare `floor(field)` when the extent has no width,
/// which is what `bmin = 0`, `alpha = 1` reproduces exactly.
pub(crate) fn bin_spec_field(
    table: &str,
    value: &str,
    scheme: &NumberScheme,
    field: BinSpecField,
    curve: ScaleCurve,
) -> String {
    let projection = match field {
        BinSpecField::Min => "CASE WHEN span IS NULL THEN 0 ELSE bmin END",
        BinSpecField::Alpha => {
            "CASE WHEN span IS NULL THEN 1 ELSE (bmax - bmin) / round((bmax - bmin) / step) END"
        }
    };
    format!(
        "(SELECT {projection} FROM ({}) AS _bs)",
        bin_spec_query(table, value, scheme, curve)
    )
}

/// Mosaic's `binSpec`, transliterated into a chain of one-row subqueries.
///
/// Each layer names the value the next one needs, which is what keeps the SQL
/// linear in the number of steps rather than exponential — `step` is derived
/// from `span`, and both are referenced several times.
///
/// Two departures from a literal transliteration, both forced and neither
/// arithmetic: `Math.LN10` is written as a literal ([`JS_LN10`]) so the
/// logarithms match the reference's rounding, and `binStep`'s `while (ceil(span
/// / step) > steps) step *= 10` becomes a three-way `CASE`. That loop runs **at
/// most twice**: `step` starts at `10^(round(log10 span) − ceil(log10 steps))`,
/// so `span / step ≤ 10^(0.5 + level)` while `steps > 10^(level − 1)`, giving a
/// ratio below `10^1.5 < 32`; two decades of division take it under 1.
///
/// `binStep`'s two `v >= minstep` guards are written when there is a `minstep`
/// to hold to. A `step:` takes the place of `binStep`, and `nice: false` cuts
/// the raw extent into `steps` equal parts, whatever `step:` says.
fn bin_spec_query(table: &str, value: &str, scheme: &NumberScheme, curve: ScaleCurve) -> String {
    // The `eps` nudge Mosaic applies before flooring the low extent, expressed
    // over `step`: `precision = step >= 1 ? 0 : trunc(-ln(step)/LN10) + 1`,
    // `eps = 10^(-precision - 1)`.
    let eps = format!(
        "pow(10, -(CASE WHEN ln(step) >= 0 THEN 0 ELSE trunc(-ln(step) / {JS_LN10}) + 1 END) - 1)"
    );
    let extent = format!(
        "SELECT lo, hi, nullif(hi - lo, 0) AS span FROM (\
         SELECT min({value}) AS lo, max({value}) AS hi FROM {table}{alias}{domain_filter}\
         ) AS _b0",
        value = bin_space_expr(value, curve),
        alias = crate::render::source_alias(value),
        table = quoted_name(table),
        domain_filter = match nonpositive_filter(value, curve).strip_prefix(" AND ") {
            Some(predicate) => format!(" WHERE {predicate}"),
            None => String::new(),
        },
    );
    if !scheme.nice {
        return format!(
            "SELECT span, span / {} AS step, lo AS bmin, hi AS bmax FROM ({extent}) AS _b1",
            scheme.steps
        );
    }
    let stepped = match scheme.step {
        Some(step) => format!("SELECT lo, hi, span, {step} AS step FROM ({extent}) AS _b1"),
        None => bin_step_layers(&extent, scheme.steps, scheme.minstep),
    };
    format!(
        "SELECT span, step, CASE WHEN lo < v THEN v - step ELSE v END AS bmin, \
         ceil(hi / step) * step AS bmax FROM (\
         SELECT lo, hi, span, step, floor(lo / step + {eps}) * step AS v FROM (\
         {stepped}\
         ) AS _b5) AS _b6"
    )
}

/// `binStep` over the one row of `extent`, which holds `lo`, `hi` and `span`:
/// the same row with the `step` that cuts its span into about `steps` parts.
pub(crate) fn bin_step_layers(extent: &str, steps: f64, minstep: f64) -> String {
    // `Math.ceil(Math.log(steps) / Math.LN10)`. `steps` is a spec literal, so
    // this is a plan-time constant rather than more SQL.
    let level = (steps.ln() / std::f64::consts::LN_10).ceil();
    let wide_enough = |part: &str| {
        if minstep > 0.0 {
            format!("{part} >= {minstep} AND ")
        } else {
            String::new()
        }
    };
    let first = format!("pow(10, floor(ln(span) / {JS_LN10} + 0.5) - {level})");
    let first = if minstep > 0.0 {
        format!("greatest({minstep}, {first})")
    } else {
        first
    };
    format!(
        "SELECT lo, hi, span, CASE WHEN {half}span / (s2 / 2) <= {steps} THEN s2 / 2 ELSE s2 END AS step FROM (\
         SELECT lo, hi, span, CASE WHEN {fifth}span / (s1 / 5) <= {steps} THEN s1 / 5 ELSE s1 END AS s2 FROM (\
         SELECT lo, hi, span, CASE WHEN ceil(span / s0) <= {steps} THEN s0 \
         WHEN ceil(span / (s0 * 10)) <= {steps} THEN s0 * 10 ELSE s0 * 100 END AS s1 FROM (\
         SELECT lo, hi, span, {first} AS s0 FROM (\
         {extent}\
         ) AS _b1) AS _b2) AS _b3) AS _b4",
        half = wide_enough("s2 / 2"),
        fifth = wide_enough("s1 / 5"),
    )
}

/// Lowerer for the bar marks, handling BOTH the pre-aggregated path and the
/// positional aggregate over a band channel.
///
/// The aggregating form is the ranked category bar: `x: {sum: gold}` with
/// `y: nationality` on a `barX` becomes one `GROUP BY` on the band column and
/// one `SUM` on the value column. Which channel is which comes from
/// [`MarkKind::band_aggregate_axes`] — the same list the parser's lift
/// consults, so this lowerer computes exactly the shape the parser stopped
/// warning about, and there is no spec that parses as aggregating and lowers
/// as `SELECT *`.
///
/// A bar whose value channel is a plain column delegates to [`SimpleLowerer`],
/// and the renderer stacks the rows that share a category. With a lifted
/// `sort:` its categories are ranked by the total of their rows, each kept
/// whole ([`QueryPlan::RankBands`]).
///
/// The aggregate is aliased to its source column (`count` to the reserved
/// `__bf_count`) by the private `hex_aggregate_expr` — the convention hexbin
/// and cell already use, and the one `brightfield_render::channel` reads a
/// positional `SpecValue::Aggregate` through, so the renderer needs nothing
/// new.
///
/// Rows come out ordered by the band column. GROUP BY output order is
/// unspecified in DuckDB and the renderer draws in row order, so an unordered
/// aggregation is a chart whose bars can move between runs.
///
/// On an aggregating bar, and on one over plain rows that writes its own ends,
/// a lifted `sort:` ([`SpecValue::Sort`]) replaces that ordering with one on
/// the VALUE — the ranked part of a ranked category bar — and its `limit:`
/// becomes a [`QueryPlan::Limit`] above it, so the truncation happens after
/// the ranking rather than to the rows feeding it. The band ordering stays as
/// the tiebreak, because two categories with the same total would otherwise be
/// back to the unspecified order this ordering exists to remove. Both halves
/// reach the picture through ROW ORDER: `brightfield-render`'s
/// `infer_column_scale` collects a band scale's categories in first-seen row
/// order, so the query's row order is the order the bars are drawn in and the
/// rows a limit kept are the only categories the launch scale has.
pub struct BarLowerer;

impl MarkLower for BarLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let Some((value_key, band_key)) = mark.kind.band_aggregate_axes() else {
            return SimpleLowerer.lower(mark, ctx);
        };
        let sort = opt_sort(&mark.options);
        let Some(agg) = opt_aggregate(&mark.options, value_key) else {
            // A bar over plain rows: they pass through, ordered when the spec
            // asked for an order.
            let plan = SimpleLowerer.lower(mark, ctx)?;
            let Some((sort, value_col)) = sort.zip(opt_string(&mark.options, value_key)) else {
                return Ok(plan);
            };
            // A bar that stacks its rows is ranked by the stacks it draws.
            if let Some(StackedRows { band, value, .. }) = stacked_bar(mark) {
                let (descending, limit) = sort;
                let band = quoted_name(&band);
                // Rows with no category draw no bar, so they take no place
                // among the ones a limit keeps.
                let named = QueryPlan::Filter {
                    input: Box::new(plan),
                    predicate: Predicate::Expr(format!("{band} IS NOT NULL")),
                };
                let facets = ctx.facet_keys(&[]);
                if !facets.is_empty() {
                    return Ok(rank_split_stacks(
                        named,
                        &band,
                        &quoted_name(&value),
                        sort,
                        &facets,
                    ));
                }
                return Ok(QueryPlan::RankBands {
                    input: Box::new(named),
                    band,
                    value: quoted_name(&value),
                    dir: if descending {
                        SortDir::Desc
                    } else {
                        SortDir::Asc
                    },
                    limit: limit.map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
                });
            }
            let tiebreak = opt_string(&mark.options, band_key).map(quoted_name);
            return Ok(apply_split_sort(
                plan,
                &quoted_name(value_col),
                tiebreak.as_deref(),
                sort,
                &ctx.facet_keys(&[]),
            ));
        };
        match grouped_plan(mark, ctx, &agg, band_key, sort)? {
            Some(plan) => Ok(plan),
            None => SimpleLowerer.lower(mark, ctx),
        }
    }
}

/// Lowerer for the marks that draw a row each and can draw a summary instead:
/// `dot`, `line`, `lineX`, `lineY`, `areaX`, `areaY` and `text`.
///
/// `y: {avg: wind}` with `x: weather` is grouped as [`BarLowerer`] groups it.
/// With no aggregate on an axis [`MarkKind::summary_axes`] names, the rows pass
/// through [`SimpleLowerer`] unchanged.
///
/// A `text` mark's label may be an aggregate too, worked out over the same
/// groups under a name of its own (`LABEL_COL`), so a label that is the
/// largest of a column can stand at that column's average.
pub struct SummaryLowerer;

/// The column a summarised `text` mark's label comes back under. The renderer
/// reads it by the same name (`brightfield_render::channel`'s
/// `AGGREGATE_LABEL_COL`), as it does `__bf_count`.
const LABEL_COL: &str = "__bf_label";

/// The aggregate a summarised `text` mark writes as its label, returned as
/// [`LABEL_COL`].
pub(crate) fn label_aggregate(mark: &Mark) -> Option<AggregateExpr> {
    let ValueOrParamRef::Value(SpecValue::Aggregate { func, column }) = mark.options.get("text")?
    else {
        return None;
    };
    if !matches!(
        mark.kind,
        MarkKind::Text | MarkKind::TextX | MarkKind::TextY
    ) {
        return None;
    }
    Some(match hex_aggregate_expr(&(*func, column.clone())) {
        // The smallest or largest of a column is one of its own values, so
        // it keeps the column's type: a label may be a date or a word,
        // which no cast makes a number.
        AggregateExpr::Call(call) => AggregateExpr::Call(AggregateCall {
            cast: match func {
                AggregateFunc::Min | AggregateFunc::Max => None,
                _ => call.cast,
            },
            alias: Some(LABEL_COL.to_string()),
            ..call
        }),
        raw @ AggregateExpr::Raw(_) => raw,
    })
}

impl MarkLower for SummaryLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        for &(value_key, group_key) in mark.kind.summary_axes() {
            let Some(agg) = opt_aggregate(&mark.options, value_key) else {
                continue;
            };
            if let Some(plan) = grouped_plan(mark, ctx, &agg, group_key, None)? {
                return Ok(plan);
            }
        }
        SimpleLowerer.lower(mark, ctx)
    }
}

/// The rows of `mark` grouped by the column on `group_key` with `agg` worked
/// out for each group, in the order `sort` asks for or else the group's own.
/// `None` where `group_key` holds no plain column to group by. Each panel of a
/// split plot has its own groups, so the split's columns are group keys too.
fn grouped_plan(
    mark: &Mark,
    ctx: &LowerCtx<'_>,
    agg: &AggregateExpr,
    group_key: &str,
    sort: Option<(bool, Option<u64>)>,
) -> Result<Option<QueryPlan>, EmitError> {
    let Some(band) = opt_string(&mark.options, group_key) else {
        return Ok(None);
    };
    let (source, filter) = match &mark.data {
        Some(MarkData::From { source, extras, .. }) => (source.clone(), data_filter_sql(extras)),
        _ => {
            return Err(EmitError::UnsupportedMark {
                kind: format!(
                    "{} (a summary requires data: {{ from: ... }})",
                    mark.kind.wire_name()
                ),
            })
        }
    };

    // The data filter scopes the aggregated rows, and the null check keeps a
    // NULL category from becoming a nameless group. There are no pixel extents
    // to scope, so both go in the row WHERE, the same shape `CellLowerer`
    // emits.
    let band_key = quoted_name(band);
    let row_filter = filter.map(|f| format!(" AND ({f})")).unwrap_or_default();
    let filtered = QueryPlan::Filter {
        input: Box::new(QueryPlan::Source { table: source }),
        predicate: Predicate::Expr(format!("{band_key} IS NOT NULL{row_filter}")),
    };
    let aggregate = agg.clone();
    let value_alias = aggregate_output_column(&aggregate);
    let facets = ctx.facet_keys(&[&band_key]);
    if value_alias == band_key || facets.contains(&value_alias) {
        return Err(EmitError::UnsupportedMark {
            kind: format!(
                "{} (cannot summarise a column it groups by)",
                mark.kind.wire_name()
            ),
        });
    }
    let label = label_aggregate(mark);
    let aggregated = QueryPlan::Aggregation {
        input: Box::new(filtered),
        group_by: [vec![band_key.clone()], facets.clone()].concat(),
        aggregates: std::iter::once(aggregate).chain(label).collect(),
    };
    Ok(Some(match sort {
        Some(sort) => apply_split_sort(
            aggregated,
            &value_alias,
            Some(&band_key),
            sort,
            &ctx.facet_keys(&[]),
        ),
        None => QueryPlan::Order {
            input: Box::new(aggregated),
            keys: std::iter::once(band_key)
                .chain(facets)
                .map(|key| (key, SortDir::Asc))
                .collect(),
        },
    }))
}

/// [`apply_mark_sort`] for a bar that may be split into small multiples by
/// `facets`. An unsplit bar is [`apply_mark_sort`]'s own plan.
///
/// The panels share one band axis, so the order and the `limit:` are of the
/// bands and not of the rows, of which a band has one per panel. A band ranks
/// by its largest value in any panel (its smallest, ascending), which is how
/// Observable Plot reduces a band with several bars, and `limit: 10` keeps ten
/// bands with every panel's bar for each.
pub(crate) fn apply_split_sort(
    plan: QueryPlan,
    by: &str,
    band: Option<&str>,
    (descending, limit): (bool, Option<u64>),
    facets: &[String],
) -> QueryPlan {
    let Some(band) = band.filter(|_| !facets.is_empty()) else {
        return apply_mark_sort(plan, by, band, (descending, limit));
    };
    let (reduce, dir) = if descending {
        ("max", "DESC")
    } else {
        ("min", "ASC")
    };
    let topped = QueryPlan::Projection {
        input: Box::new(plan),
        columns: vec![
            "*".to_string(),
            format!("{reduce}({by}) OVER (PARTITION BY {band}) AS {BAND_TOP_COL}"),
        ],
    };
    let ranked = QueryPlan::Projection {
        input: Box::new(topped),
        columns: vec![
            "*".to_string(),
            format!("dense_rank() OVER (ORDER BY {BAND_TOP_COL} {dir}, {band}) AS {BAND_RANK_COL}"),
        ],
    };
    let kept = match limit {
        Some(n) => QueryPlan::Filter {
            input: Box::new(ranked),
            predicate: Predicate::Expr(format!("{BAND_RANK_COL} <= {n}")),
        },
        None => ranked,
    };
    QueryPlan::Order {
        input: Box::new(kept),
        keys: std::iter::once(BAND_RANK_COL.to_string())
            .chain(facets.iter().cloned())
            .map(|key| (key, SortDir::Asc))
            .collect(),
    }
}

/// [`apply_split_sort`] for a bar that stacks its rows: a band's value in a
/// panel is the total of its rows there. The rows of a stack keep the order
/// `plan` returns them in, and come back without the columns that rank them, so
/// that a sample picks rows by what they hold and not by where they rank.
fn rank_split_stacks(
    plan: QueryPlan,
    band: &str,
    value: &str,
    sort: (bool, Option<u64>),
    facets: &[String],
) -> QueryPlan {
    let number = format!("TRY_CAST({value} AS DOUBLE)");
    let totalled = QueryPlan::Projection {
        input: Box::new(plan),
        columns: vec![
            "*".to_string(),
            format!(
                "SUM({number}) FILTER (WHERE isfinite({number})) \
                 OVER (PARTITION BY {band}, {}) AS {BAND_STACK_COL}",
                facets.join(", ")
            ),
            format!("row_number() OVER () AS {BAND_ROW_COL}"),
        ],
    };
    let mut ranked = apply_split_sort(totalled, BAND_STACK_COL, Some(band), sort, facets);
    if let QueryPlan::Order { keys, .. } = &mut ranked {
        keys.push((BAND_ROW_COL.to_string(), SortDir::Asc));
    }
    QueryPlan::Projection {
        input: Box::new(ranked),
        columns: vec![without_ranking_columns()],
    }
}

/// The projection that drops the columns [`rank_split_stacks`] adds.
fn without_ranking_columns() -> String {
    format!("* EXCLUDE ({BAND_STACK_COL}, {BAND_ROW_COL}, {BAND_TOP_COL}, {BAND_RANK_COL})")
}

/// The total of a band's rows in one panel, and a row's place in the order the
/// rows came in ([`rank_split_stacks`]).
const BAND_STACK_COL: &str = "__bf_band_stack";
/// See [`BAND_STACK_COL`].
const BAND_ROW_COL: &str = "__bf_band_row";

/// A band's largest or smallest value over a split plot's panels, and its
/// place in the order that gives ([`apply_split_sort`]).
const BAND_TOP_COL: &str = "__bf_band_top";
/// See [`BAND_TOP_COL`].
const BAND_RANK_COL: &str = "__bf_band_rank";

/// Whether `columns` are those of one of the projections [`apply_split_sort`]
/// and [`rank_split_stacks`] rank a split bar's bands with.
pub(crate) fn ranks_bands(columns: &[String]) -> bool {
    columns.iter().any(|column| {
        *column == without_ranking_columns()
            || [BAND_STACK_COL, BAND_TOP_COL, BAND_RANK_COL]
                .iter()
                .any(|name| column.ends_with(&format!(" AS {name}")))
    })
}

/// The `(descending, limit)` a parser-lifted [`SpecValue::Sort`] carries, or
/// `None` when the mark wrote no `sort:` the parser could lift.
pub(crate) fn opt_sort(
    options: &IndexMap<String, ValueOrParamRef<SpecValue>>,
) -> Option<(bool, Option<u64>)> {
    match options.get("sort")? {
        ValueOrParamRef::Value(SpecValue::Sort {
            descending, limit, ..
        }) => Some((*descending, *limit)),
        _ => None,
    }
}

/// The output column an aggregate expression writes, read off the expression
/// itself rather than re-derived from the aggregate.
///
/// The alias rule (`count` to the reserved `__bf_count`, everything else to
/// its source column) is [`hex_aggregate_expr`]'s, and an `ORDER BY` that
/// restated it would be a second copy free to drift from the first.
pub(crate) fn aggregate_output_column(aggregate: &AggregateExpr) -> String {
    match aggregate {
        AggregateExpr::Call(call) => call.alias.clone().unwrap_or_default(),
        AggregateExpr::Raw(raw) => crate::cube::find_top_level_as(raw)
            .map_or_else(|| raw.clone(), |at| raw[at + 4..].trim().to_string()),
    }
}

/// Wrap `plan` in the `ORDER BY` — and the `LIMIT`, when one was written —
/// that a lifted `sort:` asks for.
///
/// `by` is the OUTPUT column the order reads: the aggregate's alias on the
/// aggregating path, the value channel's own column on the pre-aggregated one.
/// [`QueryPlan::Order`] renders its input as a subquery, so an alias is in
/// scope there where it would not be in the aggregation's own `ORDER BY`.
///
/// `tiebreak` is appended as a second ascending key. It is what keeps the
/// picture stable when two bands share a value, and it is the reason a
/// `limit:` is reproducible rather than a coin toss over the rows at the cut.
fn apply_mark_sort(
    plan: QueryPlan,
    by: &str,
    tiebreak: Option<&str>,
    (descending, limit): (bool, Option<u64>),
) -> QueryPlan {
    let dir = if descending {
        SortDir::Desc
    } else {
        SortDir::Asc
    };
    let mut keys = vec![(by.to_string(), dir)];
    if let Some(t) = tiebreak {
        if t != by {
            keys.push((t.to_string(), SortDir::Asc));
        }
    }
    let ordered = QueryPlan::Order {
        input: Box::new(plan),
        keys,
    };
    match limit {
        // A `limit:` wider than the row count is not an error in SQL and is
        // not one here either; `usize::MAX` is the whole result set.
        Some(n) => QueryPlan::Limit {
            input: Box::new(ordered),
            limit: usize::try_from(n).unwrap_or(usize::MAX),
            offset: None,
        },
        None => ordered,
    }
}

/// Lowerer for `cell`, `cellX` and `cellY`. When `fill` is an aggregate
/// (`{count:}` / `{avg: col}`) on Band categorical axes, it GROUP BYs the
/// bound category columns and aggregates (aliased so `CellRenderer`'s
/// numeric-fill path renders it unchanged). Otherwise it delegates to
/// [`SimpleLowerer`].
pub struct CellLowerer;

impl MarkLower for CellLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let Some(agg) = opt_aggregate(&mark.options, "fill") else {
            // Pre-aggregated cell — unchanged (cell.png byte-identical).
            return SimpleLowerer.lower(mark, ctx);
        };
        let kind_name = mark.kind.wire_name();
        let (source, filter) = match &mark.data {
            Some(MarkData::From { source, extras, .. }) => {
                (source.clone(), data_filter_sql(extras))
            }
            _ => {
                return Err(EmitError::UnsupportedMark {
                    kind: format!("{kind_name} (self-aggregating requires data: {{ from: ... }})"),
                })
            }
        };
        let x_col = opt_string(&mark.options, "x");
        let y_col = opt_string(&mark.options, "y");
        let (x_col, y_col) = match mark.kind {
            MarkKind::CellX => (
                Some(x_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "cellX (missing x)".to_string(),
                })?),
                y_col,
            ),
            MarkKind::CellY => (
                x_col,
                Some(y_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "cellY (missing y)".to_string(),
                })?),
            ),
            _ => (
                Some(x_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "cell (missing x)".to_string(),
                })?),
                Some(y_col.ok_or_else(|| EmitError::UnsupportedMark {
                    kind: "cell (missing y)".to_string(),
                })?),
            ),
        };

        // The data filter scopes the aggregated rows (F4). Cell GROUP BYs the
        // bound category columns — no pixel extents to scope, so the row WHERE
        // is the only place it applies.
        let mut group_by: Vec<String> = Vec::with_capacity(2);
        let mut not_null: Vec<String> = Vec::with_capacity(2);
        for col in [x_col, y_col].into_iter().flatten() {
            let q = quoted_name(col);
            not_null.push(format!("{q} IS NOT NULL"));
            if !group_by.contains(&q) {
                group_by.push(q);
            }
        }
        let row_filter = filter.map(|f| format!(" AND ({f})")).unwrap_or_default();
        let filtered = QueryPlan::Filter {
            input: Box::new(QueryPlan::Source { table: source }),
            predicate: Predicate::Expr(format!("{}{row_filter}", not_null.join(" AND "))),
        };
        // GROUP BY the bound category columns; aggregate aliased (count →
        // __bf_count, column aggregate → its source column) — the same
        // convention as hexbin, so the renderer's numeric-fill path reads it.
        let existing: Vec<&str> = group_by.iter().map(String::as_str).collect();
        let facet_keys = ctx.facet_keys(&existing);
        group_by.extend(facet_keys);
        Ok(QueryPlan::Order {
            input: Box::new(QueryPlan::Aggregation {
                input: Box::new(filtered),
                group_by: group_by.clone(),
                aggregates: vec![agg],
            }),
            keys: group_by.into_iter().map(|k| (k, SortDir::Asc)).collect(),
        })
    }
}

/// Lowerer for the hexgrid mark — a decorative, DATALESS hex mesh drawn from
/// the plot extent (not from data). It emits a trivial single-row query
/// (`SELECT 1`) so the mark still produces a batch and is not skipped
/// downstream; the renderer draws the mesh from the plot-area pixel rect and
/// `binWidth`, ignoring the batch content. This is the minimal named
/// dataless-mark pathway.
pub struct HexgridLowerer;

impl MarkLower for HexgridLowerer {
    fn lower(&self, _mark: &Mark, _ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        Ok(QueryPlan::Singleton {
            columns: vec!["1 AS __bf_hexgrid".to_string()],
        })
    }
}

/// Lowerer for the frame mark, which has no rows: one row, holding the `fx` and
/// `fy` values of the panels the mark is drawn in where it writes them.
pub struct FrameLowerer;

impl MarkLower for FrameLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        let mut columns = vec!["1 AS __bf_hexgrid".to_string()];
        for (key, column) in [("fx", &ctx.facets.fx), ("fy", &ctx.facets.fy)] {
            if let (Some(column), Some(ValueOrParamRef::Value(value))) =
                (column, mark.options.get(key))
            {
                let value = crate::emit::param_literal(value);
                columns.push(format!("{value} AS {}", quoted_name(column)));
            }
        }
        Ok(QueryPlan::Singleton { columns })
    }
}

/// Lowerer for explicit axis and grid marks (`axisX`/`axisY`/`axisFx`/`axisFy`,
/// `gridX`/`gridY`/`gridFx`/`gridFy`). Emits a trivial singleton query when
/// no `data:` is supplied, or delegates to `SimpleLowerer` when explicit data
/// or scalar tick values are given.
pub struct AxisGridLowerer;

impl MarkLower for AxisGridLowerer {
    fn lower(&self, mark: &Mark, ctx: &LowerCtx<'_>) -> Result<QueryPlan, EmitError> {
        match &mark.data {
            None => Ok(QueryPlan::Singleton {
                columns: vec!["1 AS __bf_axis".to_string()],
            }),
            Some(MarkData::Inline(items)) if items.is_empty() => Ok(QueryPlan::Singleton {
                columns: vec!["1 AS __bf_axis".to_string()],
            }),
            Some(data @ MarkData::Inline(items)) if data.lists_values() => {
                if items.len() > MAX_INLINE_RULE_ITEMS {
                    return Err(EmitError::InlineRowLimit { count: items.len() });
                }
                let rows = items
                    .iter()
                    .map(|v| vec![crate::emit::param_literal(v)])
                    .collect();
                let base = QueryPlan::InlineRows {
                    columns: vec![RULE_VALUE_COL.to_string()],
                    rows,
                };
                Ok(project_param_channels(mark, base, ctx.params))
            }
            Some(_) => SimpleLowerer.lower(mark, ctx),
        }
    }
}

/// The aggregate expression for a hexbin/cell fill aggregate, as a typed
/// call. `count`, of rows or of a column's values, folds to the reserved
/// `__bf_count`; a column aggregate
/// aliases to its source column so the fill channel reads it. A
/// column-taking aggregate with NO column degrades to count so the query is
/// still valid (the parser should have caught this).
fn hex_aggregate_expr(agg: &(AggregateFunc, Option<String>)) -> AggregateExpr {
    let count = |of: Option<&String>| {
        AggregateExpr::Call(AggregateCall {
            func: AggregateFunction::Count,
            args: vec![of.map_or_else(|| "*".to_string(), |col| quoted_name(col))],
            filter: None,
            cast: Some("DOUBLE".to_string()),
            alias: Some(HEX_COUNT_COL.to_string()),
        })
    };
    match agg {
        (AggregateFunc::Count, of) => count(of.as_ref()),
        (_, None) => count(None),
        (func, Some(col)) => {
            let func = match func {
                AggregateFunc::Sum => AggregateFunction::Sum,
                AggregateFunc::Avg => AggregateFunction::Avg,
                AggregateFunc::Min => AggregateFunction::Min,
                AggregateFunc::Max => AggregateFunction::Max,
                AggregateFunc::Count => unreachable!("count matched above"),
            };
            AggregateExpr::Call(AggregateCall {
                func,
                args: vec![quoted_name(col)],
                filter: None,
                cast: Some("DOUBLE".to_string()),
                alias: Some(quoted_name(col)),
            })
        }
    }
}

/// Build the registry of mark lowerers.
///
/// Registers SummaryLowerer for dots, lines, areas and text, which hands a mark with
/// no summary to SimpleLowerer; the statistical-mark
/// lowerers (RegressionLowerer, DensityLowerer) for regression and density
/// kinds.
/// Marks not listed here fall back to DefaultLowerer (unsupported).
pub fn default_lowerers() -> Vec<(MarkKind, Box<dyn MarkLower>)> {
    vec![
        (MarkKind::Dot, Box::new(SummaryLowerer)),
        (MarkKind::DotX, Box::new(SummaryLowerer)),
        (MarkKind::DotY, Box::new(SummaryLowerer)),
        (MarkKind::Circle, Box::new(SummaryLowerer)),
        (MarkKind::Line, Box::new(SummaryLowerer)),
        (MarkKind::LineY, Box::new(SummaryLowerer)),
        (MarkKind::LineX, Box::new(SummaryLowerer)),
        (MarkKind::Area, Box::new(SummaryLowerer)),
        (MarkKind::AreaY, Box::new(SummaryLowerer)),
        (MarkKind::AreaX, Box::new(SummaryLowerer)),
        (MarkKind::RuleX, Box::new(SimpleLowerer)),
        (MarkKind::RuleY, Box::new(SimpleLowerer)),
        (MarkKind::TickX, Box::new(SimpleLowerer)),
        (MarkKind::TickY, Box::new(SimpleLowerer)),
        (MarkKind::Link, Box::new(SimpleLowerer)),
        (MarkKind::Arrow, Box::new(SimpleLowerer)),
        (MarkKind::Text, Box::new(SummaryLowerer)),
        (MarkKind::TextX, Box::new(SummaryLowerer)),
        (MarkKind::TextY, Box::new(SummaryLowerer)),
        // Bar family — a pre-aggregated bar delegates to SimpleLowerer; a
        // positional aggregate on the value axis with a column on the band
        // axis becomes a GROUP BY on the band. Registered for exactly the
        // kinds `MarkKind::band_aggregate_axes` names, so the parser cannot
        // lift a pair this lowerer would then ignore.
        (MarkKind::BarX, Box::new(BarLowerer)),
        (MarkKind::BarY, Box::new(BarLowerer)),
        (MarkKind::WaffleX, Box::new(BarLowerer)),
        (MarkKind::WaffleY, Box::new(BarLowerer)),
        // Each draws one shape for a row, or one from the rows as they stand.
        (MarkKind::Hexagon, Box::new(SimpleLowerer)),
        (MarkKind::Vector, Box::new(SimpleLowerer)),
        (MarkKind::VectorX, Box::new(SimpleLowerer)),
        (MarkKind::VectorY, Box::new(SimpleLowerer)),
        (MarkKind::Spike, Box::new(SimpleLowerer)),
        (MarkKind::Voronoi, Box::new(SimpleLowerer)),
        (MarkKind::VoronoiMesh, Box::new(SimpleLowerer)),
        (MarkKind::DelaunayMesh, Box::new(SimpleLowerer)),
        (MarkKind::DelaunayLink, Box::new(SimpleLowerer)),
        (MarkKind::Hull, Box::new(SimpleLowerer)),
        (MarkKind::Image, Box::new(SimpleLowerer)),
        (MarkKind::DenseLine, Box::new(PixelGridLowerer)),
        (MarkKind::RasterTile, Box::new(PixelGridLowerer)),
        // Rect family — pre-aggregated x1/x2 rects delegate to SimpleLowerer;
        // a positional `{bin: col}` + `{count:}` pair becomes a GROUP BY over
        // the two bin edges. Registered for exactly the kinds
        // `MarkKind::bins_positionally` names, so the parser cannot lift a pair
        // this lowerer would then ignore.
        (MarkKind::Rect, Box::new(RectLowerer)),
        (MarkKind::RectX, Box::new(RectLowerer)),
        (MarkKind::RectY, Box::new(RectLowerer)),
        // Cell handles BOTH the pre-aggregated path (pass-through via
        // SimpleLowerer — one row per (x category, y category) pair with a
        // numeric fill column) AND the self-aggregating form (fill: {count:}/
        // {avg: col} → GROUP BY the two categories). See CellLowerer.
        (MarkKind::Cell, Box::new(CellLowerer)),
        (MarkKind::CellX, Box::new(CellLowerer)),
        (MarkKind::CellY, Box::new(CellLowerer)),
        (MarkKind::RegressionY, Box::new(RegressionLowerer)),
        (MarkKind::RegressionX, Box::new(RegressionLowerer)),
        (MarkKind::ErrorbarX, Box::new(ErrorbarLowerer)),
        (MarkKind::ErrorbarY, Box::new(ErrorbarLowerer)),
        (
            MarkKind::DensityX,
            Box::new(DensityLowerer {
                kind: DensityLowerKind::BinY,
            }),
        ),
        (
            MarkKind::DensityY,
            Box::new(DensityLowerer {
                kind: DensityLowerKind::BinX,
            }),
        ),
        (
            MarkKind::Density,
            Box::new(SizedGridLowerer(DensityLowerer {
                kind: DensityLowerKind::TwoD,
            })),
        ),
        // Raster reuses the 2D density binning — the same (x centre, y centre,
        // count) grid — and renders filled cells coloured by count.
        (
            MarkKind::Raster,
            Box::new(SizedGridLowerer(DensityLowerer {
                kind: DensityLowerKind::TwoD,
            })),
        ),
        // Heatmap reuses the same 2D density binning; the renderer smooths the
        // reconstructed grid (kde_2d) and ramps EVERY cell — raster's smoothed
        // sibling. Zero new SQL (density marks).
        (
            MarkKind::Heatmap,
            Box::new(SizedGridLowerer(DensityLowerer {
                kind: DensityLowerKind::TwoD,
            })),
        ),
        // Contour rides the same binning behind the thresholds attr-shield —
        // see ContourAttrShield.
        (
            MarkKind::Contour,
            Box::new(SizedGridLowerer(ContourAttrShield {
                inner: DensityLowerer {
                    kind: DensityLowerKind::TwoD,
                },
            })),
        ),
        // Hexbin — Mosaic's flagship at-scale mark, pixel-space hex binning
        // fully in SQL (hexbin follow-up).
        (MarkKind::Hexbin, Box::new(HexbinLowerer)),
        // Hexgrid and frame — decorative dataless marks; emit a singleton row.
        (MarkKind::Hexgrid, Box::new(HexgridLowerer)),
        (MarkKind::Frame, Box::new(FrameLowerer)),
        // Explicit axis and grid marks — dataless by default, lowering `data:`
        // when provided.
        (MarkKind::AxisX, Box::new(AxisGridLowerer)),
        (MarkKind::AxisY, Box::new(AxisGridLowerer)),
        (MarkKind::AxisFx, Box::new(AxisGridLowerer)),
        (MarkKind::AxisFy, Box::new(AxisGridLowerer)),
        (MarkKind::GridX, Box::new(AxisGridLowerer)),
        (MarkKind::GridY, Box::new(AxisGridLowerer)),
        (MarkKind::GridFx, Box::new(AxisGridLowerer)),
        (MarkKind::GridFy, Box::new(AxisGridLowerer)),
        // The globe's outline and graticule are drawn from the projection.
        (MarkKind::Sphere, Box::new(HexgridLowerer)),
        (MarkKind::Graticule, Box::new(HexgridLowerer)),
        // Geo — SimpleLowerer clone + ST_AsGeoJSON on a spatial geometry column
        // (inline VARCHAR GeoJSON passes through). See GeoLowerer.
        (MarkKind::Geo, Box::new(GeoLowerer)),
    ]
}

/// Look up a lowerer for a given `MarkKind`, falling back to `DefaultLowerer`.
pub fn find_lowerer(kind: MarkKind, registry: &[(MarkKind, Box<dyn MarkLower>)]) -> &dyn MarkLower {
    registry
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, l)| l.as_ref())
        .unwrap_or(&DefaultLowerer)
}

/// A `self_source` that matches no real contributor path, so
/// [`compile_selection`]'s crossfilter branch excludes NOTHING.
///
/// Contributor paths are component paths (`root`, `root/hconcat[0]`, …), so a
/// NUL-prefixed sentinel can never collide with one.
///
/// Two callers pass it, for the same reason spelled two ways. A `highlight`
/// interactor must dim the brushed plot's OWN rows, so its membership
/// projection never self-excludes. And a reader asking what a selection
/// currently *holds* is not asking what one plot's WHERE resolved to: under
/// crossfilter every consumer drops a different clause, so there is no single
/// consumer whose resolution could stand for the selection's value. Compiling
/// against this sentinel gives the value itself — the resolution applied
/// (`AND` / `OR` / most-recent), nothing excluded.
pub const NO_SELF_EXCLUDE: &str = "\u{0}__bf_no_self_exclude";

/// Compile a selection into a predicate.
///
/// Crossfilter resolution drops the predicates that spare `self_source`, the
/// path of the mark being filtered ([`brightfield_spec::contributor::spares`]).
/// So does any other resolution written with `cross: true`.
/// Empty selections render as `Predicate::True` (WHERE TRUE), or as
/// `Predicate::False` for a selection written with `empty: true`.
/// Union combines with OR; Intersect combines with AND.
pub fn compile_selection(
    selection: &SelectionNode,
    self_source: &str,
    predicates: &[(String, Predicate)], // (source_name, predicate)
) -> Predicate {
    let resolution = SelectionResolution::from(selection.select);

    if predicates.is_empty() && selection.holds_nothing_when_empty() {
        return Predicate::False;
    }

    // `single` holds the last clause alone, so a plot that made it is left
    // with none rather than with the one before.
    let held = match resolution {
        SelectionResolution::Single => &predicates[predicates.len().saturating_sub(1)..],
        _ => predicates,
    };
    let leaves_out_own = selection.leaves_out_own_clause();
    let active: Vec<Predicate> = held
        .iter()
        .filter(|(source, _)| !(leaves_out_own && spares(source, self_source)))
        .map(|(_, p)| p.clone())
        .collect();

    if active.is_empty() {
        return Predicate::True;
    }

    match resolution {
        SelectionResolution::Union => Predicate::Or(active),
        SelectionResolution::Intersect | SelectionResolution::Crossfilter => Predicate::And(active),
        SelectionResolution::Single => {
            // Single: take the last predicate
            active.into_iter().last().unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_spec::ast::MarkData;
    use brightfield_spec::vocab::{ImplStatus, SelectionResolution as AstRes};

    fn make_mark(kind: MarkKind) -> Mark {
        Mark {
            kind,
            status: ImplStatus::Unimplemented,
            data: Some(MarkData::From {
                source: "flights".to_string(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options: IndexMap::new(),
        }
    }

    fn make_ctx() -> LowerCtx<'static> {
        // Use leaked static for test convenience
        let data_sources: &'static IndexMap<String, brightfield_spec::ast::DataSource> =
            Box::leak(Box::new(IndexMap::new()));
        let params: &'static IndexMap<String, ParamNode> = Box::leak(Box::new(IndexMap::new()));
        LowerCtx {
            data_sources,
            params,
            plot_px: None,
            scales: PlotCurves::default(),
            domains: DomainReadings::default(),
            stack_offset: StackOffset::default(),
            axis_ends: Default::default(),
            facets: MarkFacets::default(),
            geometry_keys: Box::leak(Box::new(IndexMap::new())),
            dates: Box::leak(Box::default()),
            zoned: Box::leak(Box::default()),
        }
    }

    #[test]
    fn default_lowerer_returns_unsupported() {
        let mark = make_mark(MarkKind::Line);
        let ctx = make_ctx();
        let result = DefaultLowerer.lower(&mark, &ctx);
        assert!(result.is_err());
        match result.unwrap_err() {
            EmitError::UnsupportedMark { kind } => assert_eq!(kind, "line"),
            other => panic!("expected UnsupportedMark, got {other:?}"),
        }
    }

    #[test]
    fn find_lowerer_falls_back_to_default() {
        let registry = default_lowerers();
        // `rule` is not registered, so it falls back to DefaultLowerer.
        let lowerer = find_lowerer(MarkKind::Rule, &registry);
        let mark = make_mark(MarkKind::Rule);
        let ctx = make_ctx();
        let result = lowerer.lower(&mark, &ctx);
        assert!(matches!(result, Err(EmitError::UnsupportedMark { .. })));
    }

    // --- tests: GeoLowerer ---

    /// A LowerCtx whose `data_sources` holds one named source (leaked for test
    /// convenience, like `make_ctx`).
    fn make_ctx_with_source(
        name: &str,
        ds: brightfield_spec::ast::DataSource,
    ) -> LowerCtx<'static> {
        let mut map: IndexMap<String, brightfield_spec::ast::DataSource> = IndexMap::new();
        map.insert(name.to_string(), ds);
        let data_sources = Box::leak(Box::new(map));
        let params = Box::leak(Box::new(IndexMap::new()));
        LowerCtx {
            data_sources,
            params,
            plot_px: None,
            scales: PlotCurves::default(),
            domains: DomainReadings::default(),
            stack_offset: StackOffset::default(),
            axis_ends: Default::default(),
            facets: MarkFacets::default(),
            geometry_keys: Box::leak(Box::new(IndexMap::new())),
            dates: Box::leak(Box::default()),
            zoned: Box::leak(Box::default()),
        }
    }

    fn geo_mark_from(source: &str, options: Vec<(&str, SpecValue)>) -> Mark {
        let mut opts: IndexMap<String, ValueOrParamRef<SpecValue>> = IndexMap::new();
        for (k, v) in options {
            opts.insert(k.to_string(), ValueOrParamRef::Value(v));
        }
        Mark {
            kind: MarkKind::Geo,
            status: ImplStatus::Implemented,
            data: Some(MarkData::From {
                source: source.to_string(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options: opts,
        }
    }

    #[test]
    fn spatial_source_wraps_geometry_in_st_asgeojson() {
        use brightfield_spec::ast::{DataSource, DataSourceKind};
        // A `type: spatial` source (both kind + extras carry the type, as the
        // parser records it) → the geom column is wrapped in ST_AsGeoJSON.
        let mut extras = IndexMap::new();
        extras.insert("type".to_string(), SpecValue::String("spatial".to_string()));
        let ds = DataSource {
            kind: DataSourceKind::File("us-states.json".to_string()),
            extras,
        };
        let ctx = make_ctx_with_source("states", ds);
        let mark = geo_mark_from("states", vec![]);
        let plan = GeoLowerer.lower(&mark, &ctx).expect("lowers");
        match plan {
            QueryPlan::Projection { columns, .. } => {
                assert_eq!(columns.len(), 1);
                assert_eq!(columns[0], "* REPLACE (ST_AsGeoJSON(\"geom\") AS \"geom\")");
            }
            other => panic!("expected Projection wrapping ST_AsGeoJSON, got {other:?}"),
        }
    }

    #[test]
    fn spatial_source_honours_geometry_channel() {
        use brightfield_spec::ast::{DataSource, DataSourceKind};
        let ds = DataSource {
            kind: DataSourceKind::Typed("spatial".to_string()),
            extras: {
                let mut e = IndexMap::new();
                e.insert("type".to_string(), SpecValue::String("spatial".to_string()));
                e
            },
        };
        let ctx = make_ctx_with_source("world", ds);
        // A non-default `geometry:` channel reads the custom SOURCE column but
        // canonicalises the OUTPUT to `geom`, so the renderer's fixed column name
        // always matches (EXCLUDE the source, re-add it as geom).
        let mark = geo_mark_from(
            "world",
            vec![("geometry", SpecValue::String("shape".into()))],
        );
        let plan = GeoLowerer.lower(&mark, &ctx).expect("lowers");
        match plan {
            QueryPlan::Projection { columns, .. } => {
                assert_eq!(
                    columns[0],
                    "ST_AsGeoJSON(\"shape\") AS \"geom\", * EXCLUDE (\"shape\")"
                );
            }
            other => panic!("expected Projection, got {other:?}"),
        }

        // Quotes inside a custom `geometry:` column name are doubled.
        let quoted_mark = geo_mark_from(
            "world",
            vec![("geometry", SpecValue::String("sh\"ape".into()))],
        );
        let quoted_plan = GeoLowerer.lower(&quoted_mark, &ctx).expect("lowers");
        match quoted_plan {
            QueryPlan::Projection { columns, .. } => {
                assert_eq!(
                    columns[0],
                    "ST_AsGeoJSON(\"sh\"\"ape\") AS \"geom\", * EXCLUDE (\"sh\"\"ape\")"
                );
            }
            other => panic!("expected Projection, got {other:?}"),
        }
    }

    #[test]
    fn inline_custom_geometry_column_renamed_to_canonical() {
        use brightfield_spec::ast::{DataSource, DataSourceKind};
        // An inline source under a custom `geometry: shape` column — no
        // ST_AsGeoJSON (already text), but renamed to canonical `geom` so the
        // renderer finds it.
        let ds = DataSource {
            kind: DataSourceKind::InlineRows(vec![]),
            extras: IndexMap::new(),
        };
        let ctx = make_ctx_with_source("areas", ds);
        let mark = geo_mark_from(
            "areas",
            vec![("geometry", SpecValue::String("shape".into()))],
        );
        let plan = GeoLowerer.lower(&mark, &ctx).expect("lowers");
        match plan {
            QueryPlan::Projection { columns, .. } => {
                assert_eq!(columns[0], "\"shape\" AS \"geom\", * EXCLUDE (\"shape\")");
            }
            other => panic!("expected Projection (custom inline rename), got {other:?}"),
        }
    }

    #[test]
    fn inline_varchar_source_passes_through_unwrapped() {
        use brightfield_spec::ast::{DataSource, DataSourceKind};
        // An inline source (no `type: spatial`) — the geom column is already
        // VARCHAR GeoJSON text, so it must PASS THROUGH (no ST_AsGeoJSON, which
        // would error on a VARCHAR and need the spatial extension). This is what
        // makes the hermetic inline baseline work with no spatial extension.
        let ds = DataSource {
            kind: DataSourceKind::InlineRows(vec![]),
            extras: IndexMap::new(),
        };
        let ctx = make_ctx_with_source("areas", ds);
        let mark = geo_mark_from("areas", vec![]);
        let plan = GeoLowerer.lower(&mark, &ctx).expect("lowers");
        // Pass-through with no filter / param channels is a bare Source — no
        // ST_AsGeoJSON anywhere.
        assert_eq!(
            plan,
            QueryPlan::Source {
                table: "areas".to_string()
            }
        );
    }

    // --- tests: a geo layer that aggregates ---

    /// A LowerCtx with one source and the given geometry keys (leaked, like
    /// `make_ctx`).
    fn make_geo_ctx(
        name: &str,
        ds: brightfield_spec::ast::DataSource,
        keys: Vec<(&str, GeometryKey)>,
    ) -> LowerCtx<'static> {
        let mut ctx = make_ctx_with_source(name, ds);
        let map: IndexMap<String, GeometryKey> =
            keys.into_iter().map(|(t, k)| (t.to_string(), k)).collect();
        ctx.geometry_keys = Box::leak(Box::new(map));
        ctx
    }

    fn inline_source() -> brightfield_spec::ast::DataSource {
        brightfield_spec::ast::DataSource {
            kind: brightfield_spec::ast::DataSourceKind::InlineRows(vec![]),
            extras: IndexMap::new(),
        }
    }

    fn spatial_source() -> brightfield_spec::ast::DataSource {
        let mut extras = IndexMap::new();
        extras.insert("type".to_string(), SpecValue::String("spatial".to_string()));
        brightfield_spec::ast::DataSource {
            kind: brightfield_spec::ast::DataSourceKind::File("world.json".to_string()),
            extras,
        }
    }

    fn countries_key() -> GeometryKey {
        GeometryKey {
            key: "iso_a3".to_string(),
            shapes: "countries".to_string(),
            shapes_key: "iso_a3".to_string(),
        }
    }

    fn count() -> SpecValue {
        SpecValue::Aggregate {
            func: AggregateFunc::Count,
            column: None,
        }
    }

    fn sum_of(col: &str) -> SpecValue {
        SpecValue::Aggregate {
            func: AggregateFunc::Sum,
            column: Some(col.to_string()),
        }
    }

    fn with_filter(mut mark: Mark, filter: &str) -> Mark {
        if let Some(MarkData::From { extras, .. }) = &mut mark.data {
            extras.insert("filter".to_string(), SpecValue::String(filter.to_string()));
        }
        mark
    }

    fn geo_sql(mark: &Mark, ctx: &LowerCtx<'_>) -> String {
        let plan = GeoLowerer.lower(mark, ctx).expect("lowers");
        crate::render::render_query(&plan, &mut Vec::new())
    }

    #[test]
    fn geo_without_aggregate_is_unchanged() {
        // The SQL a geo layer with no aggregate lowered to before a layer could
        // aggregate, written out, and the same SQL whether or not its table
        // declares a key to the shapes: a key changes only what an aggregate
        // groups by.
        let cases: Vec<(brightfield_spec::ast::DataSource, Mark, &str)> = vec![
            (
                inline_source(),
                geo_mark_from("t", vec![]),
                "SELECT * FROM \"t\"",
            ),
            (
                inline_source(),
                geo_mark_from("t", vec![("fill", SpecValue::String("pop".into()))]),
                "SELECT * FROM \"t\"",
            ),
            (
                inline_source(),
                with_filter(geo_mark_from("t", vec![]), "x > 1"),
                "SELECT * FROM (SELECT * FROM \"t\") AS _f WHERE x > 1",
            ),
            (
                inline_source(),
                geo_mark_from("t", vec![("geometry", SpecValue::String("shape".into()))]),
                "SELECT \"shape\" AS \"geom\", * EXCLUDE (\"shape\") FROM (SELECT * FROM \"t\") AS _p",
            ),
            (
                spatial_source(),
                geo_mark_from("t", vec![]),
                "SELECT * REPLACE (ST_AsGeoJSON(\"geom\") AS \"geom\") FROM (SELECT * FROM \"t\") AS _p",
            ),
        ];
        for (ds, mark, expected) in cases {
            let plain = make_ctx_with_source("t", ds.clone());
            assert_eq!(geo_sql(&mark, &plain), expected);
            let keyed = make_geo_ctx("t", ds, vec![("t", countries_key())]);
            assert_eq!(geo_sql(&mark, &keyed), expected);
        }
    }

    #[test]
    fn geo_count_without_a_key_groups_by_geometry() {
        // The portable shape: group the rows by their geometry, leaving out the
        // rows that have none so they never form a group of their own.
        let ctx = make_geo_ctx("t", inline_source(), vec![]);
        let mark = geo_mark_from("t", vec![("fill", count())]);
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT \"geom\", CAST(COUNT(*) AS DOUBLE) AS __bf_count \
             FROM (SELECT * FROM (SELECT * FROM \"t\") AS _f WHERE \"geom\" IS NOT NULL) AS _a \
             GROUP BY 1) AS _o ORDER BY \"geom\" ASC"
        );

        // A data filter joins the null test; a measure keeps its column's name.
        let mark = with_filter(geo_mark_from("t", vec![("fill", sum_of("sales"))]), "x > 1");
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT \"geom\", CAST(sum(\"sales\") AS DOUBLE) AS \"sales\" \
             FROM (SELECT * FROM (SELECT * FROM \"t\") AS _f WHERE \"geom\" IS NOT NULL AND (x > 1)) AS _a \
             GROUP BY 1) AS _o ORDER BY \"geom\" ASC"
        );

        // An aggregate on `r` groups the same way.
        let mark = geo_mark_from("t", vec![("r", count())]);
        assert!(geo_sql(&mark, &ctx).contains("GROUP BY 1"));

        // A table with a key to some OTHER table still takes the portable shape.
        let ctx = make_geo_ctx("t", inline_source(), vec![("other", countries_key())]);
        let mark = geo_mark_from("t", vec![("fill", count())]);
        assert!(geo_sql(&mark, &ctx).starts_with("SELECT * FROM (SELECT \"geom\", "));
    }

    #[test]
    fn geo_count_without_a_key_names_its_geometry_column() {
        // A custom `geometry:` column is grouped under the canonical `geom`, and
        // a spatial column is grouped as its GeoJSON text.
        let ctx = make_geo_ctx("t", inline_source(), vec![]);
        let mark = geo_mark_from(
            "t",
            vec![
                ("geometry", SpecValue::String("shape".into())),
                ("fill", count()),
            ],
        );
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT \"shape\" AS \"geom\", CAST(COUNT(*) AS DOUBLE) AS __bf_count \
             FROM (SELECT * FROM (SELECT * FROM \"t\") AS _f WHERE \"shape\" IS NOT NULL) AS _a \
             GROUP BY 1) AS _o ORDER BY \"geom\" ASC"
        );
        let ctx = make_geo_ctx("t", spatial_source(), vec![]);
        let mark = geo_mark_from("t", vec![("fill", count())]);
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT ST_AsGeoJSON(\"geom\") AS \"geom\", CAST(COUNT(*) AS DOUBLE) AS __bf_count \
             FROM (SELECT * FROM (SELECT * FROM \"t\") AS _f WHERE \"geom\" IS NOT NULL) AS _a \
             GROUP BY 1) AS _o ORDER BY \"geom\" ASC"
        );
    }

    #[test]
    fn geo_count_with_a_key_aggregates_first_then_attaches_shapes() {
        // Group the rows by the key, then attach each shape: the shapes come
        // first, so a shape with no rows is still drawn, with a null fill. The
        // shapes' key and name are carried through for the click and the tip.
        let ctx = make_geo_ctx(
            "orders_countries",
            inline_source(),
            vec![("orders_countries", countries_key())],
        );
        let mark = geo_mark_from("orders_countries", vec![("fill", count())]);
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT s.\"geom\", s.\"iso_a3\", s.\"name\", a.__bf_count \
             FROM \"countries\" AS s LEFT JOIN \
             (SELECT \"iso_a3\", CAST(COUNT(*) AS DOUBLE) AS __bf_count FROM (SELECT * FROM \"orders_countries\") AS _a GROUP BY 1) AS a \
             ON s.\"iso_a3\" = a.\"iso_a3\") AS _o ORDER BY \"iso_a3\" ASC"
        );

        // A data filter goes on the rows, inside the grouping.
        let mark = with_filter(
            geo_mark_from("orders_countries", vec![("fill", sum_of("revenue"))]),
            "x > 1",
        );
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT s.\"geom\", s.\"iso_a3\", s.\"name\", a.\"revenue\" \
             FROM \"countries\" AS s LEFT JOIN \
             (SELECT \"iso_a3\", CAST(sum(\"revenue\") AS DOUBLE) AS \"revenue\" \
             FROM (SELECT * FROM (SELECT * FROM \"orders_countries\") AS _f WHERE x > 1) AS _a GROUP BY 1) AS a \
             ON s.\"iso_a3\" = a.\"iso_a3\") AS _o ORDER BY \"iso_a3\" ASC"
        );
    }

    #[test]
    fn a_filter_on_the_key_alone_leaves_the_shapes_out_too() {
        // The choropleth's own filter: Antarctica is left out of the shapes as
        // well as the rows, so the layer draws only the shapes the backdrop does.
        let ctx = make_geo_ctx(
            "orders_countries",
            inline_source(),
            vec![("orders_countries", countries_key())],
        );
        let mark = with_filter(
            geo_mark_from("orders_countries", vec![("fill", count())]),
            "iso_a3 <> 'ATA'",
        );
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT s.\"geom\", s.\"iso_a3\", s.\"name\", a.__bf_count \
             FROM (SELECT * FROM \"countries\" WHERE \"iso_a3\" <> 'ATA') AS s LEFT JOIN \
             (SELECT \"iso_a3\", CAST(COUNT(*) AS DOUBLE) AS __bf_count \
             FROM (SELECT * FROM (SELECT * FROM \"orders_countries\") AS _f WHERE iso_a3 <> 'ATA') AS _a GROUP BY 1) AS a \
             ON s.\"iso_a3\" = a.\"iso_a3\") AS _o ORDER BY \"iso_a3\" ASC"
        );

        // A key of another name is renamed to the shapes' key.
        let renamed = GeometryKey {
            key: "iso_a3_matched".to_string(),
            ..countries_key()
        };
        let ctx = make_geo_ctx("t", inline_source(), vec![("t", renamed)]);
        let mark = with_filter(
            geo_mark_from("t", vec![("fill", count())]),
            "iso_a3_matched NOT IN ('ATA', 'GRL')",
        );
        assert!(
            geo_sql(&mark, &ctx).contains(
                "FROM (SELECT * FROM \"countries\" WHERE \"iso_a3\" NOT IN ('ATA', 'GRL')) AS s"
            ),
            "{}",
            geo_sql(&mark, &ctx)
        );

        // A filter naming any other column, a quoted name or a param stays on
        // the rows: every shape is drawn.
        let ctx = make_geo_ctx(
            "orders_countries",
            inline_source(),
            vec![("orders_countries", countries_key())],
        );
        for filter in [
            "x > 1",
            "iso_a3 <> 'ATA' AND x > 1",
            "\"iso_a3\" <> 'ATA'",
            "iso_a3 = $pick",
        ] {
            let mark = with_filter(
                geo_mark_from("orders_countries", vec![("fill", count())]),
                filter,
            );
            assert!(
                geo_sql(&mark, &ctx).contains("FROM \"countries\" AS s"),
                "{filter}: {}",
                geo_sql(&mark, &ctx)
            );
        }
    }

    #[test]
    fn geo_with_a_key_quotes_every_name() {
        // Quotes inside a table or column name are doubled, never left to end
        // the identifier early.
        let key = GeometryKey {
            key: "pays d'origine".to_string(),
            shapes: "wo\"rld".to_string(),
            shapes_key: "co\"de".to_string(),
        };
        let ctx = make_geo_ctx("o\"rders", inline_source(), vec![("o\"rders", key)]);
        let mark = geo_mark_from("o\"rders", vec![("fill", sum_of("mon\"tant"))]);
        assert_eq!(
            geo_sql(&mark, &ctx),
            "SELECT * FROM (SELECT s.\"geom\", s.\"co\"\"de\", s.\"name\", a.\"mon\"\"tant\" \
             FROM \"wo\"\"rld\" AS s LEFT JOIN \
             (SELECT \"pays d'origine\", CAST(sum(\"mon\"\"tant\") AS DOUBLE) AS \"mon\"\"tant\" \
             FROM (SELECT * FROM \"o\"\"rders\") AS _a GROUP BY 1) AS a \
             ON s.\"co\"\"de\" = a.\"pays d'origine\") AS _o ORDER BY \"co\"\"de\" ASC"
        );
    }

    #[test]
    fn rejects_inline_mark_data() {
        let ctx = make_ctx();
        let mark = Mark {
            kind: MarkKind::Geo,
            status: ImplStatus::Implemented,
            data: Some(MarkData::Inline(vec![])),
            options: IndexMap::new(),
        };
        assert!(matches!(
            GeoLowerer.lower(&mark, &ctx),
            Err(EmitError::UnsupportedMark { .. })
        ));
    }

    // --- SimpleLowerer tests ---

    #[test]
    fn simple_lowerer_produces_source_for_from() {
        let mark = make_mark(MarkKind::Dot);
        let ctx = make_ctx();
        let result = SimpleLowerer.lower(&mark, &ctx);
        assert_eq!(
            result.unwrap(),
            QueryPlan::Source {
                table: "flights".to_string()
            }
        );
    }

    #[test]
    fn simple_lowerer_rejects_no_data() {
        let mark = Mark {
            kind: MarkKind::Dot,
            status: ImplStatus::Unimplemented,
            data: None,
            options: IndexMap::new(),
        };
        let ctx = make_ctx();
        let result = SimpleLowerer.lower(&mark, &ctx);
        assert!(matches!(result, Err(EmitError::UnsupportedMark { .. })));
    }

    #[test]
    fn simple_lowerer_rejects_inline_data() {
        let mark = Mark {
            kind: MarkKind::Line,
            status: ImplStatus::Unimplemented,
            data: Some(MarkData::Inline(vec![])),
            options: IndexMap::new(),
        };
        let ctx = make_ctx();
        let result = SimpleLowerer.lower(&mark, &ctx);
        match result.unwrap_err() {
            EmitError::UnsupportedMark { kind } => assert_eq!(kind, "line"),
            other => panic!("expected UnsupportedMark, got {other:?}"),
        }
    }

    #[test]
    fn default_lowerers_contains_all_registered_kinds() {
        let registry = default_lowerers();
        let kinds: Vec<MarkKind> = registry.iter().map(|(k, _)| *k).collect();
        assert!(kinds.contains(&MarkKind::Dot));
        assert!(kinds.contains(&MarkKind::Line));
        assert!(kinds.contains(&MarkKind::LineY));
        assert!(kinds.contains(&MarkKind::LineX));
        assert!(kinds.contains(&MarkKind::AreaY));
        assert!(kinds.contains(&MarkKind::AreaX));
        assert!(kinds.contains(&MarkKind::RuleX));
        assert!(kinds.contains(&MarkKind::RuleY));
        assert!(kinds.contains(&MarkKind::Text));
        assert!(kinds.contains(&MarkKind::BarX));
        assert!(kinds.contains(&MarkKind::BarY));
        assert!(kinds.contains(&MarkKind::Rect));
        assert!(kinds.contains(&MarkKind::RectX));
        assert!(kinds.contains(&MarkKind::RectY));
        assert!(kinds.contains(&MarkKind::RegressionY));
        assert!(kinds.contains(&MarkKind::RegressionX));
        assert!(kinds.contains(&MarkKind::DensityX));
        assert!(kinds.contains(&MarkKind::DensityY));
        assert!(kinds.contains(&MarkKind::Density));
        assert!(kinds.contains(&MarkKind::Raster));
        assert!(kinds.contains(&MarkKind::Heatmap));
        assert!(kinds.contains(&MarkKind::Cell));
        assert!(kinds.contains(&MarkKind::Contour));
        assert!(kinds.contains(&MarkKind::Hexbin));
        assert!(kinds.contains(&MarkKind::Hexgrid));
        assert!(kinds.contains(&MarkKind::Geo));
        for kind in [
            MarkKind::WaffleX,
            MarkKind::WaffleY,
            MarkKind::Vector,
            MarkKind::VectorX,
            MarkKind::VectorY,
            MarkKind::Spike,
            MarkKind::Image,
            MarkKind::Voronoi,
            MarkKind::VoronoiMesh,
            MarkKind::DelaunayMesh,
            MarkKind::DelaunayLink,
            MarkKind::Hull,
            MarkKind::Hexagon,
            MarkKind::DenseLine,
            MarkKind::RasterTile,
            MarkKind::Sphere,
            MarkKind::Graticule,
            MarkKind::TickX,
            MarkKind::TickY,
            MarkKind::Link,
            MarkKind::Arrow,
            MarkKind::Frame,
            MarkKind::CellX,
            MarkKind::CellY,
            MarkKind::Area,
            MarkKind::DotX,
            MarkKind::DotY,
            MarkKind::Circle,
            MarkKind::TextX,
            MarkKind::TextY,
            MarkKind::ErrorbarX,
            MarkKind::ErrorbarY,
            MarkKind::AxisX,
            MarkKind::AxisY,
            MarkKind::AxisFx,
            MarkKind::AxisFy,
            MarkKind::GridX,
            MarkKind::GridY,
            MarkKind::GridFx,
            MarkKind::GridFy,
        ] {
            assert!(kinds.contains(&kind), "{kind:?}");
        }
        assert_eq!(kinds.len(), 66);
    }

    #[test]
    fn cell_x_self_aggregating_lowers_with_single_x_axis() {
        let mut options = IndexMap::new();
        options.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::String("cat".to_string())),
        );
        options.insert(
            "fill".to_string(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }),
        );
        let mark = Mark {
            kind: MarkKind::CellX,
            status: MarkKind::CellX.status(),
            data: Some(MarkData::From {
                source: "t".to_string(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options,
        };
        let plan = CellLowerer
            .lower(&mark, &make_ctx())
            .expect("cellX with x alone lowers");
        let sql = crate::render::render_query(&plan, &mut Vec::new());
        assert!(sql.contains("SELECT \"cat\", CAST(COUNT(*)"), "{sql}");
        assert!(sql.contains("GROUP BY 1"), "{sql}");
        assert!(sql.contains("ORDER BY \"cat\" ASC"), "{sql}");
    }

    #[test]
    fn find_lowerer_returns_simple_for_registered() {
        let registry = default_lowerers();
        let lowerer = find_lowerer(MarkKind::Dot, &registry);
        let mark = make_mark(MarkKind::Dot);
        let ctx = make_ctx();
        // SimpleLowerer should succeed for a mark with data.from
        let result = lowerer.lower(&mark, &ctx);
        assert!(result.is_ok());
        assert_eq!(
            result.unwrap(),
            QueryPlan::Source {
                table: "flights".to_string()
            }
        );
    }

    #[test]
    fn crossfilter_excludes_self() {
        let selection = SelectionNode {
            select: AstRes::Crossfilter,
            status: ImplStatus::Unimplemented,
            options: IndexMap::new(),
        };
        let predicates = vec![
            ("view_a".to_string(), Predicate::Expr("x > 1".to_string())),
            ("view_b".to_string(), Predicate::Expr("y < 10".to_string())),
        ];
        let result = compile_selection(&selection, "view_a", &predicates);
        // view_a's predicate should be excluded
        assert_eq!(
            result,
            Predicate::And(vec![Predicate::Expr("y < 10".to_string())])
        );
    }

    #[test]
    fn crossfilter_includes_in_other_view() {
        let selection = SelectionNode {
            select: AstRes::Crossfilter,
            status: ImplStatus::Unimplemented,
            options: IndexMap::new(),
        };
        let predicates = vec![
            ("view_a".to_string(), Predicate::Expr("x > 1".to_string())),
            ("view_b".to_string(), Predicate::Expr("y < 10".to_string())),
        ];
        let result = compile_selection(&selection, "view_b", &predicates);
        // view_b's predicate excluded, view_a's included
        assert_eq!(
            result,
            Predicate::And(vec![Predicate::Expr("x > 1".to_string())])
        );
    }

    #[test]
    fn empty_selection_is_true() {
        let selection = SelectionNode {
            select: AstRes::Intersect,
            status: ImplStatus::Unimplemented,
            options: IndexMap::new(),
        };
        let predicates: Vec<(String, Predicate)> = vec![];
        let result = compile_selection(&selection, "view_a", &predicates);
        assert_eq!(result, Predicate::True);
    }

    /// A structured clause passes through selection compilation INTACT — the
    /// column, typed bounds, and scale/pixel metadata all survive resolution
    /// (crossfilter exclusion included), so a downstream consumer can read the
    /// structure back out of the compiled predicate. This is the no-erasure
    /// guarantee at the query layer.
    #[test]
    fn compile_selection_preserves_structured_clause() {
        use crate::ir::{ClauseMeta, ScalarValue, ScaleDescriptor};

        let structured = Predicate::Interval {
            column: "x".to_string(),
            lo: ScalarValue::Float(3.0),
            hi: ScalarValue::Float(7.0),
            meta: Some(ClauseMeta {
                scale: Some(ScaleDescriptor {
                    kind: "linear".to_string(),
                    domain: Some((0.0, 10.0)),
                    range: Some((40.0, 340.0)),
                }),
                pixel_size: Some(1.0),
            }),
        };
        let selection = SelectionNode {
            select: AstRes::Crossfilter,
            status: ImplStatus::Unimplemented,
            options: IndexMap::new(),
        };
        let predicates = vec![
            ("view_a".to_string(), structured.clone()),
            ("view_b".to_string(), Predicate::Expr("y < 10".to_string())),
        ];
        // Resolved for view_b: view_a's structured clause is included, intact.
        let result = compile_selection(&selection, "view_b", &predicates);
        assert_eq!(result, Predicate::And(vec![structured.clone()]));
        // Resolved for view_a (self-exclusion): the structured clause drops.
        let excluded = compile_selection(&selection, "view_a", &predicates);
        assert_eq!(
            excluded,
            Predicate::And(vec![Predicate::Expr("y < 10".to_string())])
        );
    }

    // -----------------------------------------------------------------------
    // Statistical-mark lowerers
    // -----------------------------------------------------------------------

    fn make_mark_with_options(kind: MarkKind, opts: Vec<(&str, SpecValue)>) -> Mark {
        let mut options: IndexMap<String, ValueOrParamRef<SpecValue>> = IndexMap::new();
        for (k, v) in opts {
            options.insert(k.to_string(), ValueOrParamRef::Value(v));
        }
        Mark {
            kind,
            status: ImplStatus::Unimplemented,
            data: Some(MarkData::From {
                source: "athletes".to_string(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options,
        }
    }

    #[test]
    fn regression_lowerer_emits_aggregate_scalar() {
        let mark = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
            ],
        );
        let ctx = make_ctx();
        let plan = RegressionLowerer.lower(&mark, &ctx).expect("lowers");
        match plan {
            QueryPlan::AggregateScalar { aggregates, .. } => {
                // Every aggregate is a TYPED call — function identity and
                // argument expressions as data (nothing left as a raw string).
                let calls: Vec<&AggregateCall> = aggregates
                    .iter()
                    .map(|a| match a {
                        AggregateExpr::Call(c) => c,
                        AggregateExpr::Raw(s) => {
                            panic!("regression aggregate left raw: {s}")
                        }
                    })
                    .collect();
                let has = |func: AggregateFunction, alias: &str| {
                    calls
                        .iter()
                        .any(|c| c.func == func && c.alias.as_deref() == Some(alias))
                };
                assert!(has(AggregateFunction::RegrSlope, "slope"));
                assert!(has(AggregateFunction::RegrIntercept, "intercept"));
                assert!(has(AggregateFunction::RegrCount, "n"));
                assert!(has(AggregateFunction::RegrAvgx, "x_bar"));
                assert!(has(AggregateFunction::RegrSxx, "sxx"));
                assert!(has(AggregateFunction::RegrSxy, "sxy"));
                assert!(has(AggregateFunction::RegrSyy, "syy"));
                // regr_* argument order is (y, x).
                let slope = calls
                    .iter()
                    .find(|c| c.func == AggregateFunction::RegrSlope)
                    .unwrap();
                assert_eq!(
                    slope.args,
                    vec!["\"height\"".to_string(), "\"weight\"".to_string()]
                );
                // Data extents the renderer builds its x/y scales from —
                // typed min/max calls with the DOUBLE cast carried as data.
                assert!(has(AggregateFunction::Min, "x_min"));
                assert!(has(AggregateFunction::Max, "x_max"));
                assert!(has(AggregateFunction::Min, "y_min"));
                assert!(has(AggregateFunction::Max, "y_max"));
                let x_min = calls
                    .iter()
                    .find(|c| c.alias.as_deref() == Some("x_min"))
                    .unwrap();
                assert_eq!(x_min.cast.as_deref(), Some("DOUBLE"));
                assert_eq!(x_min.args, vec!["\"weight\"".to_string()]);
            }
            other => panic!("expected AggregateScalar, got {other:?}"),
        }
    }

    /// The regression lowerer's typed aggregates render byte-identically to
    /// the strings the lowerer used to format — the SQL is pinned verbatim.
    #[test]
    fn regression_lowerer_sql_is_byte_stable() {
        let mark = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
            ],
        );
        let ctx = make_ctx();
        let plan = RegressionLowerer.lower(&mark, &ctx).expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert_eq!(
            sql,
            "SELECT regr_slope(\"height\", \"weight\") AS slope, \
             regr_intercept(\"height\", \"weight\") AS intercept, \
             regr_count(\"height\", \"weight\") AS n, \
             regr_avgx(\"height\", \"weight\") AS x_bar, \
             regr_sxx(\"height\", \"weight\") AS sxx, \
             regr_sxy(\"height\", \"weight\") AS sxy, \
             regr_syy(\"height\", \"weight\") AS syy, \
             CAST(min(\"weight\") AS DOUBLE) AS x_min, \
             CAST(max(\"weight\") AS DOUBLE) AS x_max, \
             CAST(min(\"height\") AS DOUBLE) AS y_min, \
             CAST(max(\"height\") AS DOUBLE) AS y_max \
             FROM (SELECT * FROM (SELECT * FROM \"athletes\") AS _f \
             WHERE \"weight\" IS NOT NULL AND \"height\" IS NOT NULL) AS _as"
        );
    }

    #[test]
    fn regression_lowerer_with_stroke_groups_by() {
        let mark = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("stroke", SpecValue::String("sport".to_string())),
            ],
        );
        let ctx = make_ctx();
        let plan = RegressionLowerer.lower(&mark, &ctx).expect("lowers");
        match plan {
            QueryPlan::Order { input, keys } => {
                assert_eq!(keys, vec![("\"sport\"".to_string(), SortDir::Asc)]);
                match *input {
                    QueryPlan::Aggregation { group_by, .. } => {
                        assert_eq!(group_by, vec!["\"sport\"".to_string()]);
                    }
                    other => panic!("expected grouped Aggregation, got {other:?}"),
                }
            }
            other => panic!("expected ordered Aggregation, got {other:?}"),
        }
    }

    #[test]
    fn a_split_regression_fits_each_panel() {
        let mark = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("stroke", SpecValue::String("sport".to_string())),
                ("z", SpecValue::Null),
            ],
        );
        let mut ctx = make_ctx();
        ctx.facets.fx = Some("sex".to_string());
        ctx.facets.fy = Some("sport".to_string());
        let QueryPlan::Order { input, .. } = RegressionLowerer.lower(&mark, &ctx).unwrap() else {
            panic!("the fits are in order");
        };
        let QueryPlan::Aggregation { group_by, .. } = *input else {
            panic!("a fit is an aggregate");
        };
        assert_eq!(group_by, ["\"sex\"", "\"sport\""]);
    }

    #[test]
    fn regression_lowerer_groups_by_z_and_suppresses_with_z_null() {
        let grouped = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("z", SpecValue::String("grp".to_string())),
                ("stroke", SpecValue::String("steelblue".to_string())),
            ],
        );
        let plan = RegressionLowerer
            .lower(&grouped, &make_ctx())
            .expect("lowers");
        match plan {
            QueryPlan::Order { input, .. } => match *input {
                QueryPlan::Aggregation { group_by, .. } => {
                    assert_eq!(group_by, vec!["\"grp\"".to_string()]);
                }
                other => panic!("expected Aggregation, got {other:?}"),
            },
            other => panic!("expected Order, got {other:?}"),
        }

        let ungrouped = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("stroke", SpecValue::String("sex".to_string())),
                ("z", SpecValue::Null),
            ],
        );
        assert!(matches!(
            RegressionLowerer
                .lower(&ungrouped, &make_ctx())
                .expect("lowers"),
            QueryPlan::AggregateScalar { .. }
        ));
    }

    #[test]
    fn errorbar_lowerer_emits_avg_se_and_groups_and_sort() {
        let mark = make_mark_with_options(
            MarkKind::ErrorbarX,
            vec![
                ("x", SpecValue::String("height".to_string())),
                ("y", SpecValue::String("sport".to_string())),
                ("stroke", SpecValue::String("sex".to_string())),
                ("fill", SpecValue::String("steelblue".to_string())),
                ("z", SpecValue::String("sex".to_string())),
                (
                    "sort",
                    SpecValue::Sort {
                        channel: "y".to_string(),
                        by: "x".to_string(),
                        descending: true,
                        limit: None,
                    },
                ),
            ],
        );
        let plan = ErrorbarLowerer.lower(&mark, &make_ctx()).expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(
            sql.contains("CAST(avg(\"height\") AS DOUBLE) AS \"__avg__\""),
            "{sql}"
        );
        assert!(
            sql.contains(
                "STDDEV_SAMP(\"height\") / SQRT(COUNT(\"height\")) AS DOUBLE) AS \"__se__\""
            ),
            "{sql}"
        );
        assert!(
            sql.contains(
                "SELECT \"sport\", \"sex\", CAST(avg(\"height\") AS DOUBLE) AS \"__avg__\""
            ),
            "{sql}"
        );
        assert!(sql.contains("GROUP BY 1, 2"), "{sql}");
        assert!(
            sql.contains("ORDER BY \"__avg__\" DESC, \"sport\" ASC, \"sex\" ASC"),
            "{sql}"
        );

        let y_mark = make_mark_with_options(
            MarkKind::ErrorbarY,
            vec![
                ("x", SpecValue::String("grp".to_string())),
                ("y", SpecValue::String("val".to_string())),
            ],
        );
        let y_sql = crate::render::render_query(
            &ErrorbarLowerer.lower(&y_mark, &make_ctx()).expect("lowers"),
            &mut bindings,
        );
        assert!(
            y_sql.contains("SELECT \"grp\", CAST(avg(\"val\") AS DOUBLE) AS \"__avg__\""),
            "{y_sql}"
        );
        assert!(y_sql.contains("GROUP BY 1"), "{y_sql}");

        let limited = make_mark_with_options(
            MarkKind::ErrorbarX,
            vec![
                ("x", SpecValue::String("height".to_string())),
                ("y", SpecValue::String("sport".to_string())),
                ("stroke", SpecValue::String("sex".to_string())),
                (
                    "sort",
                    SpecValue::Sort {
                        channel: "y".to_string(),
                        by: "x".to_string(),
                        descending: true,
                        limit: Some(5),
                    },
                ),
            ],
        );
        let limited_sql = crate::render::render_query(
            &ErrorbarLowerer
                .lower(&limited, &make_ctx())
                .expect("lowers"),
            &mut bindings,
        );
        assert!(limited_sql.contains("dense_rank()"), "{limited_sql}");
        assert!(limited_sql.contains("<= 5"), "{limited_sql}");

        let scalar = make_mark_with_options(
            MarkKind::ErrorbarX,
            vec![("x", SpecValue::String("height".to_string()))],
        );
        assert!(matches!(
            ErrorbarLowerer.lower(&scalar, &make_ctx()).expect("lowers"),
            QueryPlan::AggregateScalar { .. }
        ));

        // `z: null` suppresses stroke/fill grouping while keeping band axis.
        let z_null_x = make_mark_with_options(
            MarkKind::ErrorbarX,
            vec![
                ("x", SpecValue::String("height".to_string())),
                ("y", SpecValue::String("sport".to_string())),
                ("stroke", SpecValue::String("sex".to_string())),
                ("fill", SpecValue::String("team".to_string())),
                ("z", SpecValue::Null),
            ],
        );
        let z_null_x_sql = crate::render::render_query(
            &ErrorbarLowerer
                .lower(&z_null_x, &make_ctx())
                .expect("lowers"),
            &mut bindings,
        );
        assert!(z_null_x_sql.contains("GROUP BY 1"), "{z_null_x_sql}");
        assert!(
            !z_null_x_sql.contains("\"sex\"") && !z_null_x_sql.contains("\"team\""),
            "{z_null_x_sql}"
        );

        let z_null_y = make_mark_with_options(
            MarkKind::ErrorbarY,
            vec![
                ("x", SpecValue::String("grp".to_string())),
                ("y", SpecValue::String("val".to_string())),
                ("stroke", SpecValue::String("sex".to_string())),
                ("z", SpecValue::Null),
            ],
        );
        let z_null_y_sql = crate::render::render_query(
            &ErrorbarLowerer
                .lower(&z_null_y, &make_ctx())
                .expect("lowers"),
            &mut bindings,
        );
        assert!(z_null_y_sql.contains("GROUP BY 1"), "{z_null_y_sql}");
        assert!(!z_null_y_sql.contains("\"sex\""), "{z_null_y_sql}");
    }

    /// `stroke: black` colours the one line, and names no column to fit by.
    #[test]
    fn regression_lowerer_fits_once_under_a_constant_stroke() {
        let mark = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("stroke", SpecValue::String("black".to_string())),
            ],
        );
        let ctx = make_ctx();
        let plan = RegressionLowerer.lower(&mark, &ctx).expect("lowers");
        assert!(
            matches!(plan, QueryPlan::AggregateScalar { .. }),
            "{plan:?}"
        );
    }

    #[test]
    fn regression_lowerer_rejects_polynomial() {
        let mark = make_mark_with_options(
            MarkKind::RegressionY,
            vec![
                ("x", SpecValue::String("a".to_string())),
                ("y", SpecValue::String("b".to_string())),
                ("type", SpecValue::String("polynomial".to_string())),
            ],
        );
        let ctx = make_ctx();
        let result = RegressionLowerer.lower(&mark, &ctx);
        match result {
            Err(EmitError::UnsupportedMark { kind }) => {
                assert!(kind.contains("polynomial"));
            }
            other => panic!("expected UnsupportedMark with polynomial, got {other:?}"),
        }
    }

    #[test]
    fn density_lowerer_1d_x_uses_equiwidth_bucket() {
        let mark = make_mark_with_options(
            MarkKind::DensityY,
            vec![("x", SpecValue::String("weight".to_string()))],
        );
        let ctx = make_ctx();
        let plan = DensityLowerer {
            kind: DensityLowerKind::BinX,
        }
        .lower(&mark, &ctx)
        .expect("lowers");
        // Outermost node orders by the bucket centre — GROUP BY row order is
        // unspecified, and draw order must be deterministic (raster AA edges).
        let QueryPlan::Order { input, keys } = plan else {
            panic!("expected Order-wrapped Aggregation");
        };
        assert_eq!(keys, vec![("\"weight\"".to_string(), SortDir::Asc)]);
        match *input {
            QueryPlan::Aggregation {
                group_by,
                aggregates,
                ..
            } => {
                assert_eq!(group_by.len(), 1);
                // Portable equiwidth binning (no width_bucket — see follow-up #4),
                // emitting the bucket CENTRE (not the index) aliased to the channel
                // column name. `0.5` pins the centre offset (an index form would
                // have `+ 1` and no `0.5`); `least` pins the top-bucket clamp.
                assert!(group_by[0].contains("floor"));
                assert!(group_by[0].contains("0.5"));
                assert!(group_by[0].contains("least"));
                assert!(group_by[0].contains("AS \"weight\""));
                assert_eq!(aggregates.len(), 1);
                // The occupancy count is a TYPED call (count-star, DOUBLE
                // cast, reserved alias — all as data).
                match &aggregates[0] {
                    AggregateExpr::Call(c) => {
                        assert_eq!(c.func, AggregateFunction::Count);
                        assert_eq!(c.args, vec!["*".to_string()]);
                        assert_eq!(c.cast.as_deref(), Some("DOUBLE"));
                        assert_eq!(c.alias.as_deref(), Some("__bf_count"));
                    }
                    other => panic!("expected typed count call, got {other:?}"),
                }
            }
            other => panic!("expected Aggregation, got {other:?}"),
        }
    }

    #[test]
    fn density_lowerer_2d_uses_two_buckets() {
        let mark = make_mark_with_options(
            MarkKind::Density,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("thresholds", SpecValue::Integer(16)),
            ],
        );
        let ctx = make_ctx();
        let plan = DensityLowerer {
            kind: DensityLowerKind::TwoD,
        }
        .lower(&mark, &ctx)
        .expect("lowers");
        // Deterministic draw order: x centre, then y centre.
        let QueryPlan::Order { input, keys } = plan else {
            panic!("expected Order-wrapped Aggregation");
        };
        assert_eq!(
            keys,
            vec![
                ("\"weight\"".to_string(), SortDir::Asc),
                ("\"height\"".to_string(), SortDir::Asc),
            ]
        );
        match *input {
            QueryPlan::Aggregation { group_by, .. } => {
                assert_eq!(group_by.len(), 2);
                // Each axis's bucket CENTRE (note `0.5`, not an index) is aliased
                // to its channel column.
                assert!(group_by[0].contains("AS \"weight\""));
                assert!(group_by[0].contains("0.5"));
                assert!(group_by[1].contains("AS \"height\""));
                assert!(group_by[1].contains("0.5"));
                // honours thresholds=16 in the bucket count
                assert!(group_by[0].contains("16") || group_by[1].contains("16"));
            }
            other => panic!("expected 2D Aggregation, got {other:?}"),
        }
    }

    // Density marks: the contour attr-shield keeps
    // `thresholds` (ISO-LEVEL count on a contour mark) out of the density
    // lowerer's BIN-count read — the emitted bucket count stays at the default
    // 100 — while `bins` still sizes the grid, and a plain density mark keeps
    // reading `thresholds` as bins.
    #[test]
    fn contour_attr_shield_keeps_thresholds_out_of_sql() {
        let ctx = make_ctx();
        let registry = default_lowerers();
        let group_by_of = |plan: QueryPlan| -> Vec<String> {
            let QueryPlan::Order { input, .. } = plan else {
                panic!("expected Order-wrapped Aggregation");
            };
            match *input {
                QueryPlan::Aggregation { group_by, .. } => group_by,
                other => panic!("expected Aggregation, got {other:?}"),
            }
        };

        // Contour with thresholds: 12 → bucket count stays the default 100.
        let contour = make_mark_with_options(
            MarkKind::Contour,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("thresholds", SpecValue::Integer(12)),
            ],
        );
        let shielded = group_by_of(
            find_lowerer(MarkKind::Contour, &registry)
                .lower(&contour, &ctx)
                .expect("lowers"),
        );
        assert!(
            shielded[0].contains("* 100") && shielded[1].contains("* 100"),
            "shielded contour bins at the default 100, got {shielded:?}"
        );
        assert!(
            !shielded[0].contains("12") && !shielded[1].contains("12"),
            "thresholds must not reach the contour SQL, got {shielded:?}"
        );

        // The shield leaves the original mark untouched (it clones).
        assert!(contour.options.contains_key("thresholds"));

        // `bins` still sizes the contour grid.
        let contour_bins = make_mark_with_options(
            MarkKind::Contour,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("bins", SpecValue::Integer(20)),
                ("thresholds", SpecValue::Integer(12)),
            ],
        );
        let with_bins = group_by_of(
            find_lowerer(MarkKind::Contour, &registry)
                .lower(&contour_bins, &ctx)
                .expect("lowers"),
        );
        assert!(
            with_bins[0].contains("* 20"),
            "bins still sizes the contour grid, got {with_bins:?}"
        );

        // A density mark's thresholds still reads as its bin count.
        let density = make_mark_with_options(
            MarkKind::Density,
            vec![
                ("x", SpecValue::String("weight".to_string())),
                ("y", SpecValue::String("height".to_string())),
                ("thresholds", SpecValue::Integer(12)),
            ],
        );
        let unshielded = group_by_of(
            find_lowerer(MarkKind::Density, &registry)
                .lower(&density, &ctx)
                .expect("lowers"),
        );
        assert!(
            unshielded[0].contains("* 12"),
            "density keeps thresholds-as-bins, got {unshielded:?}"
        );
    }

    #[test]
    fn default_lowerers_includes_statistical_kinds() {
        let registry = default_lowerers();
        let kinds: Vec<MarkKind> = registry.iter().map(|(k, _)| *k).collect();
        assert!(kinds.contains(&MarkKind::RegressionY));
        assert!(kinds.contains(&MarkKind::RegressionX));
        assert!(kinds.contains(&MarkKind::Density));
        assert!(kinds.contains(&MarkKind::DensityX));
        assert!(kinds.contains(&MarkKind::DensityY));
    }

    // -----------------------------------------------------------------------
    // HexbinLowerer SQL shape
    // -----------------------------------------------------------------------

    fn hexbin_mark() -> Mark {
        let mut options: IndexMap<String, ValueOrParamRef<SpecValue>> = IndexMap::new();
        options.insert(
            "x".into(),
            ValueOrParamRef::Value(SpecValue::String("time".into())),
        );
        options.insert(
            "y".into(),
            ValueOrParamRef::Value(SpecValue::String("delay".into())),
        );
        options.insert(
            "fill".into(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }),
        );
        options.insert(
            "binWidth".into(),
            ValueOrParamRef::Value(SpecValue::Integer(20)),
        );
        Mark {
            kind: MarkKind::Hexbin,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: Some(MarkData::From {
                source: "flights".into(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options,
        }
    }

    #[test]
    fn hexbin_lowers_to_ordered_aggregation() {
        let plan = HexbinLowerer
            .lower(&hexbin_mark(), &make_ctx())
            .expect("lowers");
        // Outermost is Order on the emitted centres (x then y) — determinism.
        let QueryPlan::Order { input, keys } = plan else {
            panic!("expected Order-wrapped Aggregation");
        };
        assert_eq!(
            keys,
            vec![
                ("\"time\"".to_string(), SortDir::Asc),
                ("\"delay\"".to_string(), SortDir::Asc),
            ]
        );
        let QueryPlan::Aggregation {
            group_by,
            aggregates,
            ..
        } = *input
        else {
            panic!("expected Aggregation under Order");
        };
        // Centres are emitted in DATA units aliased to the x/y channel columns.
        assert!(group_by[0].contains("AS \"time\""), "{group_by:?}");
        assert!(group_by[1].contains("AS \"delay\""), "{group_by:?}");
        // Count → reserved column, as a TYPED call; the constant hex
        // half-extents travel in-band as RAW scalar expressions (they are not
        // aggregate calls — the designed analysis bail).
        assert!(aggregates.iter().any(|a| matches!(
            a,
            AggregateExpr::Call(c)
                if c.func == AggregateFunction::Count
                    && c.alias.as_deref() == Some("__bf_count")
        )));
        assert!(aggregates
            .iter()
            .any(|a| matches!(a, AggregateExpr::Raw(s) if s.contains("__bf_hex_dx"))));
        assert!(aggregates
            .iter()
            .any(|a| matches!(a, AggregateExpr::Raw(s) if s.contains("__bf_hex_dy"))));
    }

    #[test]
    fn hexbin_sql_has_axial_and_cube_round() {
        let plan = HexbinLowerer
            .lower(&hexbin_mark(), &make_ctx())
            .expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        // Axial transform (pixel → hex) and the three cube-round coordinates.
        assert!(sql.contains("__bf_qf") && sql.contains("__bf_rf"), "{sql}");
        assert!(sql.contains("round("), "{sql}");
        assert!(sql.contains("__bf_rx") && sql.contains("__bf_ry") && sql.contains("__bf_rz"));
        // Cube-round resolution CASE.
        assert!(sql.contains("CASE WHEN"), "{sql}");
        // Pixel-space binning reads the plot extent (fallback 580×350 area).
        assert!(
            sql.contains("580") || sql.contains("350"),
            "plot px extent absent: {sql}"
        );
        // Extents via correlated subqueries over the raw table.
        assert!(
            sql.contains("SELECT min(\"time\") FROM \"flights\""),
            "{sql}"
        );
    }

    #[test]
    fn hexbin_avg_aliases_to_source_column() {
        let mut mark = hexbin_mark();
        mark.options.insert(
            "fill".into(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Avg,
                column: Some("score".into()),
            }),
        );
        let plan = HexbinLowerer.lower(&mark, &make_ctx()).expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(
            sql.contains("avg(\"score\")") && sql.contains("AS \"score\""),
            "{sql}"
        );
        assert!(
            !sql.contains("__bf_count"),
            "avg fill must not emit count: {sql}"
        );
    }

    #[test]
    fn hexbin_requires_x_y_and_data() {
        let ctx = make_ctx();
        // Missing y.
        let mut m = hexbin_mark();
        m.options.shift_remove("y");
        assert!(HexbinLowerer.lower(&m, &ctx).is_err());
        // Missing data source.
        let mut m = hexbin_mark();
        m.data = None;
        assert!(HexbinLowerer.lower(&m, &ctx).is_err());
    }

    /// A degenerate axis maps to the plot MIDPOINT, not NULL —
    /// `nullif` is gone, replaced by a CASE that yields `plot/2` (fallback
    /// 580×350 → 290 / 175) when the span is 0, so binning still emits real
    /// centres instead of the whole mark vanishing on a NULL centre.
    #[test]
    fn f3_hexbin_degenerate_axis_maps_to_plot_midpoint() {
        let plan = HexbinLowerer
            .lower(&hexbin_mark(), &make_ctx())
            .expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(
            !sql.contains("nullif"),
            "degenerate axis must not NULL the pixel: {sql}"
        );
        assert!(
            sql.contains("= 0 THEN 290") && sql.contains("= 0 THEN 175"),
            "degenerate-axis midpoint mapping absent: {sql}"
        );
    }

    /// A `data: { filter }` scopes BOTH the binned rows AND the
    /// extent subqueries — otherwise binning over the unfiltered extent shifts
    /// every centre and filtered-out rows still widen the plot.
    #[test]
    fn f4_hexbin_data_filter_reaches_rows_and_extents() {
        let mut mark = hexbin_mark();
        if let Some(MarkData::From { extras, .. }) = &mut mark.data {
            extras.insert("filter".into(), SpecValue::String("delay > 10".into()));
        }
        let plan = HexbinLowerer.lower(&mark, &make_ctx()).expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        // Every extent subquery (min/max on each axis) is scoped by the filter —
        // no bare `... FROM "flights")` extent survives.
        for agg in [
            "min(\"time\")",
            "max(\"time\")",
            "min(\"delay\")",
            "max(\"delay\")",
        ] {
            assert!(
                sql.contains(&format!("{agg} FROM \"flights\" WHERE (delay > 10)")),
                "extent {agg} not filtered: {sql}"
            );
            assert!(
                !sql.contains(&format!("{agg} FROM \"flights\")")),
                "extent {agg} has an unfiltered form: {sql}"
            );
        }
        // The binned rows are filtered too (ANDed onto the NULL guard).
        assert!(sql.contains("AND (delay > 10)"), "row filter absent: {sql}");
    }

    fn cell_mark(fill: Option<ValueOrParamRef<SpecValue>>) -> Mark {
        let mut options: IndexMap<String, ValueOrParamRef<SpecValue>> = IndexMap::new();
        options.insert(
            "x".into(),
            ValueOrParamRef::Value(SpecValue::String("day".into())),
        );
        options.insert(
            "y".into(),
            ValueOrParamRef::Value(SpecValue::String("hour".into())),
        );
        if let Some(f) = fill {
            options.insert("fill".into(), f);
        }
        Mark {
            kind: MarkKind::Cell,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: Some(MarkData::From {
                source: "events".into(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options,
        }
    }

    #[test]
    fn cell_self_aggregating_count_groups_by_categories() {
        let mark = cell_mark(Some(ValueOrParamRef::Value(SpecValue::Aggregate {
            func: AggregateFunc::Count,
            column: None,
        })));
        let plan = CellLowerer.lower(&mark, &make_ctx()).expect("lowers");
        let QueryPlan::Order { input, keys } = plan else {
            panic!("expected Order-wrapped Aggregation");
        };
        assert_eq!(keys.len(), 2, "deterministic order over both categories");
        let QueryPlan::Aggregation {
            group_by,
            aggregates,
            ..
        } = *input
        else {
            panic!("expected Aggregation");
        };
        assert_eq!(
            group_by,
            vec!["\"day\"".to_string(), "\"hour\"".to_string()]
        );
        match &aggregates[0] {
            AggregateExpr::Call(c) => {
                assert_eq!(c.func, AggregateFunction::Count);
                assert_eq!(c.args, vec!["*".to_string()]);
                assert_eq!(c.alias.as_deref(), Some("__bf_count"));
            }
            other => panic!("expected typed count call, got {other:?}"),
        }
    }

    #[test]
    fn cell_self_aggregating_avg_aliases_column() {
        let mark = cell_mark(Some(ValueOrParamRef::Value(SpecValue::Aggregate {
            func: AggregateFunc::Avg,
            column: Some("value".into()),
        })));
        let plan = CellLowerer.lower(&mark, &make_ctx()).expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(
            sql.contains("avg(\"value\")") && sql.contains("AS \"value\""),
            "{sql}"
        );
        assert!(sql.contains("GROUP BY 1, 2"), "{sql}");
    }

    /// A self-aggregating cell honours `data: { filter }` — the
    /// predicate is ANDed onto the row NULL-guard so aggregated counts exclude
    /// filtered rows. (Cell has no pixel extents, so the row WHERE is the only
    /// site.)
    #[test]
    fn f4_cell_self_aggregating_honours_data_filter() {
        let mut mark = cell_mark(Some(ValueOrParamRef::Value(SpecValue::Aggregate {
            func: AggregateFunc::Count,
            column: None,
        })));
        if let Some(MarkData::From { extras, .. }) = &mut mark.data {
            extras.insert("filter".into(), SpecValue::String("value > 5".into()));
        }
        let plan = CellLowerer.lower(&mark, &make_ctx()).expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(
            sql.contains("AND (value > 5)"),
            "cell row filter absent: {sql}"
        );
    }

    #[test]
    fn cell_pre_aggregated_path_unchanged() {
        // A cell with NO aggregate fill delegates to SimpleLowerer — the shipped
        // pre-aggregated path, byte-identical (cell.png gate).
        let mark = cell_mark(Some(ValueOrParamRef::Value(SpecValue::String("v".into()))));
        let plan = CellLowerer.lower(&mark, &make_ctx()).expect("lowers");
        // SimpleLowerer produces a bare Source (no GROUP BY).
        assert_eq!(
            plan,
            QueryPlan::Source {
                table: "events".to_string()
            }
        );
    }

    // --- RectLowerer: the positional bin + count histogram ---

    /// A `rectY` binning `delay` and counting, with an optional `steps` hint.
    fn binned_rect(kind: MarkKind, bin_channel: &str, steps: Option<i64>) -> Mark {
        let count_channel = if bin_channel == "x" { "y" } else { "x" };
        let mut options = IndexMap::new();
        options.insert(
            bin_channel.into(),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Column("delay".into()),
                steps,
            }),
        );
        options.insert(
            count_channel.into(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Count,
                column: None,
            }),
        );
        Mark {
            kind,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: Some(MarkData::From {
                source: "flights".into(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options,
        }
    }

    /// The emitted shape: two group keys — the low edge under the SOURCE
    /// column's own name, the high edge under the axis-keyed reserved name —
    /// and the shared `__bf_count` aggregate, all under a deterministic order.
    #[test]
    fn binned_rect_groups_by_both_edges_and_counts() {
        let plan = RectLowerer
            .lower(&binned_rect(MarkKind::RectY, "x", None), &make_ctx())
            .expect("lowers");
        let QueryPlan::Order { input, keys } = plan else {
            panic!("expected Order-wrapped Aggregation");
        };
        assert_eq!(keys, vec![("\"delay\"".to_string(), SortDir::Asc)]);
        let QueryPlan::Aggregation {
            group_by,
            aggregates,
            ..
        } = *input
        else {
            panic!("expected Aggregation under Order");
        };
        assert_eq!(group_by.len(), 2, "one key per bin edge: {group_by:?}");
        assert!(
            group_by[0].ends_with("AS \"delay\""),
            "the LOW edge takes the source column's own name — that alias is \
             what `group_key_provides` matches: {group_by:?}"
        );
        assert!(
            group_by[1].ends_with("AS __bf_bin_x2"),
            "the HIGH edge is keyed by AXIS, not by column: {group_by:?}"
        );
        assert!(matches!(
            aggregates.as_slice(),
            [AggregateExpr::Call(c)]
                if c.func == AggregateFunction::Count
                    && c.alias.as_deref() == Some("__bf_count")
        ));
    }

    /// The transpose keys its high edge to the y axis, so a doubly-binned rect
    /// would not collide with itself.
    #[test]
    fn a_binned_rect_x_keys_its_high_edge_to_the_y_axis() {
        let plan = RectLowerer
            .lower(&binned_rect(MarkKind::RectX, "y", None), &make_ctx())
            .expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(sql.contains("AS __bf_bin_y2"), "{sql}");
        assert!(!sql.contains("__bf_bin_x2"), "{sql}");
    }

    /// The rendered SQL: positional `GROUP BY`, the bin scheme resolved once
    /// beneath the aggregation, and the extent read from the RAW table so a
    /// brush cannot move the bin edges.
    #[test]
    fn binned_rect_sql_resolves_the_scheme_once_over_the_raw_table() {
        let plan = RectLowerer
            .lower(&binned_rect(MarkKind::RectY, "x", None), &make_ctx())
            .expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(sql.contains("GROUP BY 1, 2"), "{sql}");
        assert!(
            sql.contains("SELECT min(\"delay\") AS lo, max(\"delay\") AS hi FROM \"flights\""),
            "the extent is the raw table's, not the filtered rows': {sql}"
        );
        assert_eq!(
            sql.matches("__bf_bin_lo").count(),
            5,
            "the scheme is projected ONCE and referenced by name — one alias \
             plus two references per edge: {sql}"
        );
        // Mosaic's default hint, not the density lowerer's 100.
        assert!(sql.contains("<= 25"), "{sql}");
        assert!(!sql.contains("<= 100"), "{sql}");
    }

    /// A `steps:` hint reaches the emitted arithmetic. Honouring the `bin` and
    /// dropping the hint would draw a different chart from the one written.
    #[test]
    fn the_steps_hint_reaches_the_emitted_sql() {
        let plan = RectLowerer
            .lower(&binned_rect(MarkKind::RectY, "x", Some(60)), &make_ctx())
            .expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(sql.contains("<= 60"), "{sql}");
        assert!(!sql.contains("<= 25"), "{sql}");
    }

    /// The reason binning lives in the lowerer at all: a navigation extent on
    /// the binned axis resolves UNDER the `GROUP BY` rather than declining, so
    /// a brush filters the rows that get counted instead of the bins that came
    /// out. Asserted on `axis_pushdown` directly — the property, not a proxy.
    #[test]
    fn a_binned_axis_pushes_navigation_under_the_group_by() {
        let plan = RectLowerer
            .lower(&binned_rect(MarkKind::RectY, "x", None), &make_ctx())
            .expect("lowers");
        assert_eq!(
            crate::navigation_filter_pass::axis_pushdown(&plan, "delay"),
            crate::navigation_filter_pass::Pushdown::UnderGroupBy,
            "the low edge aliases back to `delay`, so the extent is pushable"
        );
    }

    /// The same holds for a bin over an expression: its low edge is aliased to
    /// the expression's text, the name the axis carries, so an extent on that
    /// axis also lands beneath the `GROUP BY`.
    #[test]
    fn a_binned_expression_pushes_navigation_under_the_group_by() {
        let mut mark = binned_rect(MarkKind::RectY, "x", None);
        mark.options.insert(
            "x".into(),
            ValueOrParamRef::Value(SpecValue::Bin {
                operand: BinOperand::Expression("\"delay\" / 60".into()),
                steps: None,
            }),
        );
        let plan = RectLowerer.lower(&mark, &make_ctx()).expect("lowers");
        assert_eq!(
            crate::navigation_filter_pass::axis_pushdown(&plan, "\"delay\" / 60"),
            crate::navigation_filter_pass::Pushdown::UnderGroupBy,
            "the low edge aliases to the expression's text, so the extent is pushable"
        );
    }

    /// A rect with no positional bin delegates to [`SimpleLowerer`] and the
    /// shipped explicit-interval path is untouched — `rect-histogram.yaml` and
    /// `rect-cells.yaml` emit exactly what they emitted before.
    #[test]
    fn an_unbinned_rect_still_lowers_to_a_bare_source() {
        let mut mark = binned_rect(MarkKind::RectY, "x", None);
        mark.options.insert(
            "x".into(),
            ValueOrParamRef::Value(SpecValue::String("lo".into())),
        );
        let plan = RectLowerer.lower(&mark, &make_ctx()).expect("lowers");
        assert_eq!(
            plan,
            QueryPlan::Source {
                table: "flights".to_string()
            }
        );
    }

    /// `data: { filter }` scopes the counted rows. The extent deliberately does
    /// NOT move with it — see the lowerer.
    #[test]
    fn a_binned_rect_honours_its_data_filter_on_the_rows() {
        let mut mark = binned_rect(MarkKind::RectY, "x", None);
        let mut extras = IndexMap::new();
        extras.insert("filter".to_string(), SpecValue::String("delay > 5".into()));
        mark.data = Some(MarkData::From {
            source: "flights".into(),
            filter_by: None,
            extras,
        });
        let plan = RectLowerer.lower(&mark, &make_ctx()).expect("lowers");
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        assert!(
            sql.contains("\"delay\" IS NOT NULL AND (delay > 5)"),
            "row filter absent: {sql}"
        );
    }

    /// An ungrouped binned rect (such as a grey ghost layer behind a grouped
    /// stacked histogram) emits unit stack edges `[0.0, 1.0]` under
    /// `stackOffset: normalize` so it shares the normalised value axis with
    /// its grouped sibling instead of holding the axis at raw counts.
    #[test]
    fn an_ungrouped_binned_rect_emits_unit_stack_edges_under_normalize() {
        let mut mark_y = binned_rect(MarkKind::RectY, "x", None);
        mark_y.options.insert(
            "fill".into(),
            ValueOrParamRef::Value(SpecValue::String("#b7b3ae".into())),
        );
        let mut ctx = make_ctx();
        ctx.stack_offset = StackOffset::Normalize;

        let plan_y = RectLowerer.lower(&mark_y, &ctx).expect("lowers rectY");
        let mut bindings = Vec::new();
        let sql_y = crate::render::render_query(&plan_y, &mut bindings);
        assert!(
            sql_y.contains("CAST(0.0 AS DOUBLE) AS __bf_stack_y1"),
            "missing normalised low edge: {sql_y}"
        );
        assert!(
            sql_y.contains("CAST(1.0 AS DOUBLE) AS __bf_stack_y2"),
            "missing normalised high edge: {sql_y}"
        );

        let mut mark_x = binned_rect(MarkKind::RectX, "y", None);
        mark_x.options.insert(
            "fill".into(),
            ValueOrParamRef::Value(SpecValue::String("#b7b3ae".into())),
        );
        let plan_x = RectLowerer.lower(&mark_x, &ctx).expect("lowers rectX");
        let mut bindings = Vec::new();
        let sql_x = crate::render::render_query(&plan_x, &mut bindings);
        assert!(
            sql_x.contains("CAST(0.0 AS DOUBLE) AS __bf_stack_x1"),
            "missing normalised low x edge: {sql_x}"
        );
        assert!(
            sql_x.contains("CAST(1.0 AS DOUBLE) AS __bf_stack_x2"),
            "missing normalised high x edge: {sql_x}"
        );

        // Without stackOffset: normalize, the ungrouped rect stays on raw counts.
        let plain = RectLowerer
            .lower(&mark_y, &make_ctx())
            .expect("lowers unnormalised rectY");
        let mut bindings = Vec::new();
        let sql_plain = crate::render::render_query(&plain, &mut bindings);
        assert!(
            !sql_plain.contains("__bf_stack_y1") && !sql_plain.contains("__bf_stack_y2"),
            "unnormalised ungrouped rect should not emit stack edges: {sql_plain}"
        );
    }

    #[test]
    fn hexgrid_lowers_to_singleton_row() {
        let mark = Mark {
            kind: MarkKind::Hexgrid,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: None, // DATALESS
            options: IndexMap::new(),
        };
        let plan = HexgridLowerer
            .lower(&mark, &make_ctx())
            .expect("dataless lowers");
        assert!(matches!(plan, QueryPlan::Singleton { .. }));
        let mut bindings = Vec::new();
        let sql = crate::render::render_query(&plan, &mut bindings);
        // One-row query, no FROM — the mark still produces a batch.
        assert_eq!(sql, "SELECT 1 AS __bf_hexgrid");
    }

    #[test]
    fn union_combines_with_or() {
        let selection = SelectionNode {
            select: AstRes::Union,
            status: ImplStatus::Unimplemented,
            options: IndexMap::new(),
        };
        let predicates = vec![
            ("view_a".to_string(), Predicate::Expr("x > 1".to_string())),
            ("view_b".to_string(), Predicate::Expr("y < 10".to_string())),
        ];
        let result = compile_selection(&selection, "view_a", &predicates);
        assert_eq!(
            result,
            Predicate::Or(vec![
                Predicate::Expr("x > 1".to_string()),
                Predicate::Expr("y < 10".to_string()),
            ])
        );
    }

    #[test]
    fn mark_filter_column_passes_through_and_sql_expression_projects() {
        let col_spec = brightfield_spec::parse_spec(
            "plot:\n  - mark: text\n    data: { from: metros }\n    x: POP_2015\n    y: R90_10_2015\n    text: nyt_display\n    filter: highlight\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let col_query = crate::emit::emit_query(&col_spec, 0, None, None).expect("emits");
        assert_eq!(col_query.sql, "SELECT * FROM \"metros\"");

        let sql_spec = brightfield_spec::parse_spec(
            "plot:\n  - mark: text\n    data: { from: driving }\n    x: miles\n    y: gas\n    text: year\n    filter: { sql: year % 5 = 0 }\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let sql_query = crate::emit::emit_query(&sql_spec, 0, None, None).expect("emits");
        assert_eq!(
            sql_query.sql,
            "SELECT *, (year % 5 = 0) AS __bf_filter FROM (SELECT * FROM \"driving\") AS _p"
        );

        let param_spec = brightfield_spec::parse_spec(
            "params:\n  min_year: 1980\nplot:\n  - mark: dot\n    data: { from: driving }\n    x: miles\n    y: gas\n    filter: { sql: 'year >= $min_year' }\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let mut params = crate::binding::ParamValues::new();
        params.insert("min_year".to_string(), SpecValue::Integer(1980));
        let param_query =
            crate::emit::emit_query(&param_spec, 0, Some(&params), None).expect("emits");
        assert_eq!(
            param_query.sql,
            "SELECT *, (year >= 1980) AS __bf_filter FROM (SELECT * FROM \"driving\") AS _p"
        );
    }

    #[test]
    fn simple_lowerer_lowers_inline_object_rows_and_rejects_empty_or_scalar() {
        let spec = brightfield_spec::parse_spec(
            "plot:\n  - mark: text\n    data: [{ label: Taxi Pickups }]\n    text: label\n    frameAnchor: top-left\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let query = crate::emit::emit_query(&spec, 0, None, None).expect("emits inline text");
        assert_eq!(
            query.sql,
            "SELECT * FROM (VALUES ('Taxi Pickups')) AS _i(\"label\")"
        );

        // Multiple rows with missing keys fill NULL and escape embedded quotes.
        let multi = brightfield_spec::parse_spec(
            "plot:\n  - mark: text\n    data:\n      - { label: \"O'Hare\" }\n      - { label: JFK, note: busy }\n    text: label\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let multi_query = crate::emit::emit_query(&multi, 0, None, None).expect("emits multi");
        assert_eq!(
            multi_query.sql,
            "SELECT * FROM (VALUES ('O''Hare', NULL), ('JFK', 'busy')) AS _i(\"label\", \"note\")"
        );

        // Scalar inline rows lower for `ruleY` (`data: [0]`), while non-rule
        // marks still reject scalar inline data.
        let scalar_rule = brightfield_spec::parse_spec(
            "plot:\n  - mark: ruleY\n    data: [0]\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        assert!(crate::emit::emit_query(&scalar_rule, 0, None, None).is_ok());
        let scalar_dot = brightfield_spec::parse_spec(
            "plot:\n  - mark: dot\n    data: [0]\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        assert!(matches!(
            crate::emit::emit_query(&scalar_dot, 0, None, None),
            Err(EmitError::UnsupportedMark { .. })
        ));
    }

    #[test]
    fn raster_keeps_to_plot_xdomain_and_ydomain_and_ignores_time_or_fixed() {
        let bounded = brightfield_spec::parse_spec(
            "plot:\n  - mark: raster\n    data: { from: trips }\n    x: px\n    y: py\nxDomain: [975000, 1005000]\nyDomain: [190000, 240000]\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let sql = crate::emit::emit_query(&bounded, 0, None, None)
            .expect("emits bounded raster")
            .sql;
        assert!(
            !sql.contains("SELECT min(") && !sql.contains("SELECT max("),
            "bounded raster must use xDomain/yDomain instead of table min/max: {sql}"
        );
        assert!(
            sql.contains(
                "\"px\" >= CAST(975000.0 AS DOUBLE) AND \"px\" <= CAST(1005000.0 AS DOUBLE)"
            ),
            "missing xDomain row filter: {sql}"
        );
        assert!(
            sql.contains(
                "\"py\" >= CAST(190000.0 AS DOUBLE) AND \"py\" <= CAST(240000.0 AS DOUBLE)"
            ),
            "missing yDomain row filter: {sql}"
        );

        // `xDomain: Fixed` leaves the raster on table min/max.
        let fixed = brightfield_spec::parse_spec(
            "plot:\n  - mark: raster\n    data: { from: trips }\n    x: px\n    y: py\nxDomain: Fixed\nyDomain: [190000, 240000]\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let fixed_sql = crate::emit::emit_query(&fixed, 0, None, None)
            .expect("emits mixed raster")
            .sql;
        assert!(
            fixed_sql.contains("(SELECT min(\"px\") FROM \"trips\")"),
            "Fixed xDomain must keep table min/max on x: {fixed_sql}"
        );
        assert!(
            fixed_sql.contains("\"py\" >= CAST(190000.0 AS DOUBLE)"),
            "numeric yDomain still bounds y: {fixed_sql}"
        );

        // Numeric xDomain does not apply to a date/time axis.
        let mut facts = SourceFacts::default();
        facts
            .dates
            .insert(("latency".to_string(), "\"time\"".to_string()));
        let timed = brightfield_spec::parse_spec(
            "plot:\n  - mark: raster\n    data: { from: latency }\n    x: time\n    y: latency\nxDomain: [1706227200000, 1706832000000]\nyDomain: [0.5, 10000]\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let (plan, _) = crate::emit::lower_mark_plan_keyed(&timed, 0, &facts).expect("lowers");
        let timed_sql = crate::render::render_query(&plan, &mut Vec::new());
        assert!(
            timed_sql.contains("epoch_us((SELECT min(\"time\") FROM \"latency\"))"),
            "time axis must ignore numeric xDomain: {timed_sql}"
        );
        assert!(
            timed_sql.contains(
                "\"latency\" >= CAST(0.5 AS DOUBLE) AND \"latency\" <= CAST(10000.0 AS DOUBLE)"
            ),
            "numeric y axis still keeps to yDomain: {timed_sql}"
        );

        // Log scale refuses non-positive lower bounds (matching `log_ends_refused`)
        // while keeping valid positive log bounds.
        let log_refused = brightfield_spec::parse_spec(
            "plot:\n  - mark: raster\n    data: { from: trips }\n    x: px\n    y: py\nxScale: log\nxDomain: [0, 100]\nyScale: log\nyDomain: [0.5, 100]\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let log_sql = crate::emit::emit_query(&log_refused, 0, None, None)
            .expect("emits log raster")
            .sql;
        assert!(
            log_sql.contains("(SELECT min(\"px\") FROM \"trips\")"),
            "log xDomain starting at 0 must fall back to table min/max: {log_sql}"
        );
        assert!(
            log_sql.contains("\"py\" >= CAST(0.5 AS DOUBLE) AND \"py\" <= CAST(100.0 AS DOUBLE)"),
            "positive log yDomain must still apply: {log_sql}"
        );
    }

    #[test]
    fn same_column_summary_refuses_duplicate_output_alias() {
        // Through the parser, `x: wind, y: { sum: wind }` is computed under a
        // name of its own, and never emits two `"wind"` output columns.
        let parsed = brightfield_spec::parse_spec(
            "plot:\n  - mark: dot\n    data: { from: weather }\n    x: wind\n    y: { sum: wind }\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        let sql = crate::emit::emit_query(&parsed.spec, 0, None, None)
            .expect("the sum is computed")
            .sql;
        assert!(
            sql.contains("AS \"__bf_ch_y\"") && sql.matches("AS \"wind\"").count() <= 1,
            "the sum must not share the group's name: {sql}"
        );

        // `y: { count: wind }` aliases to `__bf_count` and stays distinct from
        // the `"wind"` group key.
        let counted = brightfield_spec::parse_spec(
            "plot:\n  - mark: dot\n    data: { from: weather }\n    x: wind\n    y: { count: wind }\n",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses");
        assert!(
            !counted.warnings.iter().any(|w| matches!(
                w,
                brightfield_spec::ParseWarning::UnconsumedChannelTransform { .. }
            )),
            "count over the group column should still lift: {:?}",
            counted.warnings
        );
        let count_sql = crate::emit::emit_query(&counted.spec, 0, None, None)
            .expect("emits count over group column")
            .sql;
        assert!(
            count_sql.contains("CAST(COUNT(\"wind\") AS DOUBLE) AS __bf_count"),
            "count must alias to __bf_count beside the group key: {count_sql}"
        );

        // Programmatic ASTs that bypass the parser are also refused by
        // `grouped_plan` rather than emitting two `"wind"` columns.
        let mut dot_opts = IndexMap::new();
        dot_opts.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::String("wind".to_string())),
        );
        dot_opts.insert(
            "y".to_string(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Sum,
                column: Some("wind".to_string()),
            }),
        );
        let dot = Mark {
            kind: MarkKind::Dot,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: Some(MarkData::From {
                source: "weather".to_string(),
                filter_by: None,
                extras: IndexMap::new(),
            }),
            options: dot_opts.clone(),
        };
        let empty_sources = IndexMap::new();
        let empty_params = IndexMap::new();
        let empty_keys = IndexMap::new();
        let empty_dates = std::collections::BTreeSet::new();
        let ctx = LowerCtx {
            data_sources: &empty_sources,
            params: &empty_params,
            plot_px: None,
            scales: PlotCurves::default(),
            domains: DomainReadings::default(),
            axis_ends: Default::default(),
            stack_offset: StackOffset::None,
            facets: MarkFacets::default(),
            geometry_keys: &empty_keys,
            dates: &empty_dates,
            zoned: &empty_dates,
        };
        assert!(matches!(
            SummaryLowerer.lower(&dot, &ctx),
            Err(EmitError::UnsupportedMark { .. })
        ));
        let bar = Mark {
            kind: MarkKind::BarY,
            ..dot.clone()
        };
        assert!(matches!(
            BarLowerer.lower(&bar, &ctx),
            Err(EmitError::UnsupportedMark { .. })
        ));

        // Same guard when the aggregate column collides with a facet key.
        let mut faceted_opts = IndexMap::new();
        faceted_opts.insert(
            "x".to_string(),
            ValueOrParamRef::Value(SpecValue::String("weather".to_string())),
        );
        faceted_opts.insert(
            "y".to_string(),
            ValueOrParamRef::Value(SpecValue::Aggregate {
                func: AggregateFunc::Sum,
                column: Some("wind".to_string()),
            }),
        );
        let faceted_dot = Mark {
            options: faceted_opts,
            ..dot
        };
        let faceted_ctx = LowerCtx {
            facets: MarkFacets {
                fx: Some("wind".to_string()),
                fy: None,
            },
            ..ctx
        };
        assert!(matches!(
            SummaryLowerer.lower(&faceted_dot, &faceted_ctx),
            Err(EmitError::UnsupportedMark { .. })
        ));
    }

    #[test]
    fn constant_rule_lowers_to_singleton_and_column_rule_reads_source() {
        let ctx = make_ctx();
        let literal_rule = make_mark_with_options(
            MarkKind::RuleY,
            vec![
                ("y", SpecValue::Float(3.0)),
                ("stroke", SpecValue::String("#888".to_string())),
            ],
        );
        let plan = SimpleLowerer
            .lower(&literal_rule, &ctx)
            .expect("literal rule lowers");
        assert!(matches!(plan, QueryPlan::Singleton { .. }), "{plan:?}");
        assert!(!crate::emit::plan_returns_rows(&plan));

        let column_rule = make_mark_with_options(
            MarkKind::RuleY,
            vec![("y", SpecValue::String("target".to_string()))],
        );
        let col_plan = SimpleLowerer
            .lower(&column_rule, &ctx)
            .expect("column rule lowers");
        assert!(matches!(col_plan, QueryPlan::Source { .. }), "{col_plan:?}");
        assert!(crate::emit::plan_returns_rows(&col_plan));

        let stroke_col_rule = make_mark_with_options(
            MarkKind::RuleY,
            vec![
                ("y", SpecValue::Float(3.0)),
                ("stroke", SpecValue::String("category".to_string())),
            ],
        );
        let stroke_plan = SimpleLowerer
            .lower(&stroke_col_rule, &ctx)
            .expect("stroke-column rule lowers");
        assert!(
            matches!(stroke_plan, QueryPlan::Source { .. }),
            "{stroke_plan:?}"
        );
    }

    #[test]
    fn inline_scalar_and_dataless_rules_lower_cleanly() {
        let mut ctx = make_ctx();
        let inline_rule = Mark {
            kind: MarkKind::RuleY,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: Some(MarkData::Inline(vec![SpecValue::Integer(0)])),
            options: IndexMap::new(),
        };
        let plan = SimpleLowerer
            .lower(&inline_rule, &ctx)
            .expect("inline scalar rule lowers");
        match plan {
            QueryPlan::InlineRows { columns, rows } => {
                assert_eq!(columns, vec![RULE_VALUE_COL]);
                assert_eq!(rows, vec![vec!["0"]]);
            }
            other => panic!("expected InlineRows, got {other:?}"),
        }

        let mut params = IndexMap::new();
        let mut date_obj = IndexMap::new();
        date_obj.insert("date".into(), SpecValue::String("2013-05-13".into()));
        params.insert(
            "point".into(),
            ParamNode::Value(SpecValue::Object(date_obj)),
        );
        ctx.params = &params;
        let mut opts = IndexMap::new();
        opts.insert(
            "x".into(),
            ValueOrParamRef::Param(brightfield_spec::ast::ParamRef::new("point")),
        );
        let dataless_rule = Mark {
            kind: MarkKind::RuleX,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: None,
            options: opts,
        };
        let plan = SimpleLowerer
            .lower(&dataless_rule, &ctx)
            .expect("dataless date rule lowers");
        assert_eq!(
            plan,
            QueryPlan::Singleton {
                columns: vec!["$point AS \"point\"".into()],
            }
        );

        // Dataless `textX` with `$point` on both `x` and `text` (as in normalize.yaml).
        let mut text_opts = IndexMap::new();
        text_opts.insert(
            "x".into(),
            ValueOrParamRef::Param(brightfield_spec::ast::ParamRef::new("point")),
        );
        text_opts.insert(
            "text".into(),
            ValueOrParamRef::Param(brightfield_spec::ast::ParamRef::new("point")),
        );
        let dataless_text = Mark {
            kind: MarkKind::TextX,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: None,
            options: text_opts,
        };
        let plan = SimpleLowerer
            .lower(&dataless_text, &ctx)
            .expect("dataless textX lowers");
        assert_eq!(
            plan,
            QueryPlan::Singleton {
                columns: vec![
                    "$point AS \"point\"".into(),
                    "CAST($point AS VARCHAR) AS \"__bf_text\"".into(),
                ],
            }
        );

        // Inline scalar `dotX` and `textX`.
        let inline_dot = Mark {
            kind: MarkKind::DotX,
            status: brightfield_spec::vocab::ImplStatus::Implemented,
            data: Some(MarkData::Inline(vec![
                SpecValue::Integer(2),
                SpecValue::Integer(6),
            ])),
            options: IndexMap::new(),
        };
        assert_eq!(
            SimpleLowerer.lower(&inline_dot, &ctx).expect("dotX lowers"),
            QueryPlan::InlineRows {
                columns: vec![RULE_VALUE_COL.into()],
                rows: vec![vec!["2".into()], vec!["6".into()]],
            }
        );

        // All new dot and text kinds are registered in default_lowerers.
        let kinds: Vec<_> = default_lowerers().into_iter().map(|(k, _)| k).collect();
        for kind in [
            MarkKind::DotX,
            MarkKind::DotY,
            MarkKind::Circle,
            MarkKind::TextX,
            MarkKind::TextY,
        ] {
            assert!(kinds.contains(&kind), "{kind:?} not registered");
        }
    }

    #[test]
    fn area_is_registered_and_stacked_binned_rect_honours_order_z_reverse() {
        let kinds: Vec<_> = default_lowerers().into_iter().map(|(k, _)| k).collect();
        assert!(kinds.contains(&MarkKind::Area));

        let spec = brightfield_spec::parse::parse_spec(
            "data:\n  proteins: [{ plddt_total: 70, version: a }]\n\
             plot:\n  - mark: rectY\n    data: { from: proteins }\n    \
             x: { bin: plddt_total, steps: 60 }\n    y: { count: null }\n    \
             z: version\n    fill: version\n    order: z\n    reverse: true\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let emitted = crate::emit::emit_query(&spec, 0, None, None).expect("emits sql");
        assert!(
            emitted.sql.contains(
                "ORDER BY \"version\" DESC ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"
            ),
            "expected descending z stack order with ROWS frame in SQL: {}",
            emitted.sql
        );
    }

    #[test]
    fn rect_lowerer_groups_by_z_and_guards_rows_frame_and_ungrouped_order() {
        // 1. `z` alone with constant `fill` groups and stacks by `z`.
        let spec_z_only = brightfield_spec::parse::parse_spec(
            "data:\n  t: [{ x: 1, version: v1 }]\n\
             plot:\n  - mark: rectY\n    data: { from: t }\n    \
             x: { bin: x, steps: 10 }\n    y: { count: null }\n    \
             z: version\n    fill: steelblue\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let sql_z_only = crate::emit::emit_query(&spec_z_only, 0, None, None)
            .expect("emits")
            .sql;
        assert!(
            sql_z_only
                .contains("ORDER BY \"version\" ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"),
            "expected grouping/stacking by z when fill is constant: {sql_z_only}"
        );
        assert!(
            sql_z_only.contains("GROUP BY") && sql_z_only.contains("\"version\""),
            "expected version in GROUP BY: {sql_z_only}"
        );

        // 2. Distinct `fill` and `z` with `order: z` orders by `z`, breaking ties with `fill`.
        let spec_both = brightfield_spec::parse::parse_spec(
            "data:\n  t: [{ x: 1, species: a, version: v1 }]\n\
             plot:\n  - mark: rectY\n    data: { from: t }\n    \
             x: { bin: x, steps: 10 }\n    y: { count: null }\n    \
             fill: species\n    z: version\n    order: z\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let sql_both = crate::emit::emit_query(&spec_both, 0, None, None)
            .expect("emits")
            .sql;
        assert!(
            sql_both.contains("ORDER BY \"version\", \"species\" ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"),
            "expected order: z to order by version then species: {sql_both}"
        );

        // 3. `order: value` appends tiebreaker and ROWS frame so tied counts never overlap.
        let spec_value = brightfield_spec::parse::parse_spec(
            "data:\n  t: [{ x: 1, species: a }]\n\
             plot:\n  - mark: rectY\n    data: { from: t }\n    \
             x: { bin: x, steps: 10 }\n    y: { count: null }\n    \
             fill: species\n    order: value\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let sql_value = crate::emit::emit_query(&spec_value, 0, None, None)
            .expect("emits")
            .sql;
        assert!(
            sql_value.contains(
                "ORDER BY CAST(COUNT(*) AS DOUBLE), \"species\" ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"
            ),
            "expected value order with tiebreaker and ROWS frame: {sql_value}"
        );

        // 4. `order: ungrouped` must not emit an ungrouped column reference.
        let spec_ungrouped = brightfield_spec::parse::parse_spec(
            "data:\n  t: [{ x: 1, species: a, extra: 7 }]\n\
             plot:\n  - mark: rectY\n    data: { from: t }\n    \
             x: { bin: x, steps: 10 }\n    y: { count: null }\n    \
             fill: species\n    order: extra\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let sql_ungrouped = crate::emit::emit_query(&spec_ungrouped, 0, None, None)
            .expect("emits")
            .sql;
        assert!(
            !sql_ungrouped.contains("\"extra\""),
            "ungrouped order column must not appear in SQL: {sql_ungrouped}"
        );
        assert!(
            sql_ungrouped
                .contains("ORDER BY \"species\" ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW"),
            "expected fallback to species: {sql_ungrouped}"
        );
    }

    #[test]
    fn dot_grouped_summary_keeps_symbol_and_rotate_columns_and_allows_constant_symbol() {
        for agg in ["avg", "median"] {
            let spec = brightfield_spec::parse::parse_spec(
                &format!(
                    "data:\n  t: [{{ x: a, v: 10, species: s1, angle: 30 }}]\n\
                     plot:\n  - {{ mark: dot, data: {{ from: t }}, x: x, y: {{ {agg}: v }}, symbol: species, rotate: angle }}\n"
                ),
                brightfield_spec::parse::Format::Yaml,
            )
            .expect("parses")
            .spec;
            let sql = crate::emit::emit_query(&spec, 0, None, None)
                .expect("emits")
                .sql;
            assert!(
                sql.contains("GROUP BY")
                    && sql.contains("\"species\"")
                    && sql.contains("\"angle\""),
                "{agg}: expected GROUP BY to keep symbol and rotate columns: {sql}"
            );
        }

        // Constant shape word on `symbol` and numeric `rotate` stay on the plain summary.
        let const_spec = brightfield_spec::parse::parse_spec(
            "data:\n  t: [{ x: a, v: 10 }]\n\
             plot:\n  - { mark: dot, data: { from: t }, x: x, y: { avg: v }, symbol: triangle, rotate: 15 }\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let const_sql = crate::emit::emit_query(&const_spec, 0, None, None)
            .expect("emits")
            .sql;
        assert!(
            !const_sql.contains("\"triangle\"") && !const_sql.contains("\"15\""),
            "constant symbol/rotate must not be grouped as columns: {const_sql}"
        );

        // `splitting_channels` must not treat `symbol` as splitting binned rects.
        let rect_spec = brightfield_spec::parse::parse_spec(
            "data:\n  t: [{ x: 1, species: s1 }]\n\
             plot:\n  - { mark: rectY, data: { from: t }, x: { bin: x, steps: 5 }, y: { count: null }, symbol: species }\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let Some(brightfield_spec::ast::Component::Plot(plot)) = &rect_spec.root else {
            panic!("plot");
        };
        let brightfield_spec::ast::Component::Mark(rect_mark) = &plot.items[0] else {
            panic!("mark");
        };
        assert!(!brightfield_spec::transform::splitting_channels(rect_mark).contains(&"symbol"));
        assert!(matches!(
            rect_mark.options.get("x"),
            Some(brightfield_spec::ast::ValueOrParamRef::Value(
                brightfield_spec::ast::SpecValue::Bin { .. }
            ))
        ));
    }

    #[test]
    fn dataless_rule_with_string_column_position_fails_closed() {
        let col_spec = brightfield_spec::parse::parse_spec(
            "plot:\n  - { mark: ruleX, x: date }\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let err = crate::emit::emit_query(&col_spec, 0, None, None)
            .expect_err("dataless ruleX with column name must fail closed");
        assert!(
            matches!(err, crate::error::EmitError::UnsupportedMark { .. }),
            "expected UnsupportedMark, got {err:?}"
        );

        let num_spec = brightfield_spec::parse::parse_spec(
            "plot:\n  - { mark: ruleY, y: 0 }\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        assert!(
            crate::emit::emit_query(&num_spec, 0, None, None).is_ok(),
            "dataless numeric ruleY must still emit"
        );

        let param_spec = brightfield_spec::parse::parse_spec(
            "params:\n  point: { value: 3 }\nplot:\n  - { mark: ruleX, x: $point }\n",
            brightfield_spec::parse::Format::Yaml,
        )
        .expect("parses")
        .spec;
        assert!(
            crate::emit::emit_query(&param_spec, 0, None, None).is_ok(),
            "dataless $param ruleX must still emit"
        );
    }
}
