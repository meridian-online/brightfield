//! Public entry points: data-source DDL emission and per-mark
//! query emission.

use std::borrow::Cow;
use std::path::Path;

use brightfield_spec::analysis::SELECTED_COLUMN;
use brightfield_spec::ast::{DataSourceKind, ParamNode, SelectionNode, Spec, SpecValue};
use brightfield_spec::parse::ParseWarning;
use brightfield_spec::source_options::unused_source_options;
use indexmap::IndexMap;

use brightfield_spec::ast::{Component, Mark, PlotNode, ValueOrParamRef};
use brightfield_spec::vocab::{ImplStatus, InteractorKind, SelectionResolution};

use crate::binding::{Binding, EmittedQuery, ParamValues};
use crate::error::EmitError;
use crate::ir::{
    AggregateCall, AggregateExpr, AggregateFunction, Predicate, QueryPlan, SampleRate,
    SelectionPredicate,
};
use crate::lower::{
    compile_selection, default_lowerers, find_lowerer, quoted_name, ranks_bands, LowerCtx,
    SourceFacts,
};
use crate::passes::apply_passes;
use crate::render::render_query;
use crate::source;

/// Reserved column carrying the per-GROUP selected part in the mark's own
/// additive measure (selected row count for `count`, conditional sum for `sum`),
/// the aggregating counterpart of [`SELECTED_COLUMN`], which is a per-ROW
/// boolean and cannot exist once the rows are groups.
///
/// Shared across the SQL/render boundary by name, the way `__bf_count` already
/// is: `brightfield-render`'s `SELECTED_COUNT_COLUMN` holds the same literal and
/// must keep holding it.
pub const SELECTED_COUNT_COLUMN: &str = "__bf_selected_count";

/// Tag identifying which dispatch arm produced a [`SourceDdl`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKindTag {
    Parquet,
    Csv,
    Json,
    Spatial,
    DuckDb,
    /// `ATTACH 'ducklake:…' (READ_ONLY)` — a DuckLake catalog attach.
    DuckLake,
    InlineRows,
    Query,
}

/// One emitted DDL statement per data source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDdl {
    /// The view name (or attach alias for DuckDB).
    pub view_name: String,
    /// The full SQL statement (CREATE OR REPLACE VIEW … or ATTACH …).
    pub sql: String,
    /// Which dispatch arm produced this.
    pub source_kind: SourceKindTag,
    /// `Some(location)` when the resolved data location is reached over the
    /// network (an `http://` / `https://` URL, including inside a
    /// `ducklake:` URI). The engine uses this to gate DuckDB `httpfs`
    /// loading to specs that actually need it, and to name the network as
    /// the cause when such a source fails. `None` for local files, inline
    /// rows, and author-written `query:` SQL (which DuckDB's own autoload
    /// handles if it reaches out; the engine still names the network when
    /// such SQL fails with a network-shaped error).
    pub remote_location: Option<String>,
}

/// Result of a successful emission — DDL statements plus non-fatal warnings.
#[derive(Debug, Clone, Default)]
pub struct EmitOutput {
    /// The emitted DDL statements.
    pub statements: Vec<SourceDdl>,
    /// The loading options no reader uses
    /// ([`brightfield_spec::source_options::unused_source_options`]), which the
    /// spec's analysis reports too.
    pub warnings: Vec<ParseWarning>,
}

/// Emit data-source DDL for every entry in `spec.data`.
///
/// This is a pure function — no I/O, no DuckDB connection. File paths are
/// resolved against `base_dir` (typically the spec file's parent directory).
/// If `base_dir` is `None`, relative paths are left as-is.
///
/// # Errors
///
/// Returns [`EmitError`] if any data source cannot be emitted (unknown format,
/// inline row limit exceeded, invariant violation).
pub fn emit_sources(spec: &Spec, base_dir: Option<&Path>) -> Result<EmitOutput, EmitError> {
    let mut results = Vec::with_capacity(spec.data.len());

    for (name, data_source) in &spec.data {
        let ddl = match &data_source.kind {
            DataSourceKind::File(file_value) => {
                source::emit_file(name, file_value, data_source, base_dir)?
            }
            DataSourceKind::Query(sql) => SourceDdl {
                view_name: name.clone(),
                sql: format!("CREATE OR REPLACE VIEW {} AS {}", quoted_name(name), sql),
                source_kind: SourceKindTag::Query,
                remote_location: None,
            },
            DataSourceKind::Shorthand(s) => SourceDdl {
                view_name: name.clone(),
                sql: format!("CREATE OR REPLACE VIEW {} AS {}", quoted_name(name), s),
                source_kind: SourceKindTag::Query,
                remote_location: None,
            },
            DataSourceKind::InlineRows(rows) => {
                source::emit_inline_rows(name, rows, &data_source.extras)?
            }
            DataSourceKind::Typed(type_name) => {
                // Typed without a file: key — check if there's a file in extras
                if let Some(SpecValue::String(file_value)) = data_source.extras.get("file") {
                    source::emit_file(name, file_value, data_source, base_dir)?
                } else {
                    return Err(EmitError::InvariantViolation {
                        detail: format!(
                            "data source '{}' has type '{}' but no file: key — cannot emit SQL",
                            name, type_name
                        ),
                    });
                }
            }
            DataSourceKind::Opaque => {
                return Err(EmitError::InvariantViolation {
                    detail: format!(
                        "data source '{}' is opaque (no recognised keys) — cannot emit SQL",
                        name
                    ),
                });
            }
        };
        results.push(ddl);
    }

    Ok(EmitOutput {
        statements: results,
        warnings: unused_source_options(spec),
    })
}

/// Resolve a file path against a base directory.
///
/// HTTP(S) URLs pass through verbatim. Absolute paths pass through.
/// Relative paths are joined against `base_dir` if provided.
/// A `ducklake:` URI keeps its prefix and resolves the inner catalog
/// location by the same rules (so `ducklake:meta.ducklake` is
/// base-dir-relative while `ducklake:https://…` passes through verbatim).
pub(crate) fn resolve_path(file_value: &str, base_dir: Option<&Path>) -> String {
    // DuckLake URIs: resolve the catalog location inside the prefix.
    if let Some(inner) = file_value.strip_prefix("ducklake:") {
        return format!("ducklake:{}", resolve_path(inner, base_dir));
    }

    // HTTP(S) URLs pass through verbatim
    if file_value.starts_with("http://") || file_value.starts_with("https://") {
        return file_value.to_string();
    }

    let path = Path::new(file_value);

    // Absolute paths pass through
    if path.is_absolute() {
        return file_value.to_string();
    }

    // Relative paths: join against base_dir if provided
    match base_dir {
        Some(base) => base.join(path).to_string_lossy().into_owned(),
        None => file_value.to_string(),
    }
}

/// A resolved data location as the BODY of a SQL single-quoted string: every
/// `'` doubled, per the SQL standard.
///
/// Every reader call this crate emits interpolates a path into `'…'`, and until
/// this existed it interpolated it raw. A spec author typing an apostrophe into
/// a `file:` value therefore emitted `read_csv('/data/Hugh's.csv')` — a syntax
/// error at best, and at worst SQL of the author's choosing running on the
/// reader's machine. `spec_value_to_sql_literal` had escaped kwarg strings for
/// exactly this reason since it was written; the path beside them had not.
///
/// It matters more now than it did: with a file dialog on the front door the
/// path is no longer something an author typed into a checked-in spec, it is
/// whatever the operating system handed back — and `Hugh's data.csv` is an
/// ordinary name for a file on a Mac.
pub(crate) fn sql_path_literal(resolved_path: &str) -> String {
    resolved_path.replace('\'', "''")
}

/// `Some(resolved_path)` when the resolved data location is reached over
/// the network — an `http://` / `https://` URL, directly or inside a
/// `ducklake:` URI. This is what a [`SourceDdl::remote_location`] carries.
pub(crate) fn remote_location(resolved_path: &str) -> Option<String> {
    let inner = resolved_path
        .strip_prefix("ducklake:")
        .unwrap_or(resolved_path);
    if inner.starts_with("http://") || inner.starts_with("https://") {
        Some(resolved_path.to_string())
    } else {
        None
    }
}

/// Extract the file extension from a path, lowercased.
pub(crate) fn file_extension(file_value: &str) -> Option<String> {
    Path::new(file_value)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// Render a string as a single-quoted SQL literal, doubling embedded `'`.
fn sql_string_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Convert a `SpecValue` to a SQL literal for use in kwargs and inline rows.
pub(crate) fn spec_value_to_sql_literal(val: &SpecValue) -> String {
    match val {
        // Escape embedded single quotes (SQL-standard doubling) so string
        // literals — including interpolated param values and
        // inline data — are injection-safe.
        SpecValue::String(s) => sql_string_literal(s),
        SpecValue::Integer(n) => format!("{n}"),
        // A finite float is a bare numeric literal; non-finite values are
        // emitted as DuckDB's quoted specials (castable to DOUBLE) so this never
        // yields invalid SQL like a bare `NaN`/`inf` (which DuckDB reads as an
        // identifier). Positional param channels wrap the literal in CAST(... AS
        // DOUBLE), and comparisons cast the quoted form, so both stay valid.
        SpecValue::Float(f) => {
            if f.is_finite() {
                format!("{f}")
            } else if f.is_nan() {
                "'NaN'".to_string()
            } else if *f > 0.0 {
                "'Infinity'".to_string()
            } else {
                "'-Infinity'".to_string()
            }
        }
        SpecValue::Bool(b) => format!("{b}"),
        SpecValue::Null => "NULL".to_string(),
        SpecValue::Array(arr) => {
            let items: Vec<String> = arr.iter().map(spec_value_to_sql_literal).collect();
            format!("[{}]", items.join(", "))
        }
        SpecValue::Object(map) => {
            // Render as a DuckDB struct literal with single-quoted keys (and
            // embedded `'` doubled) so keys carrying spaces, punctuation, or
            // SQL syntax stay inside the literal rather than breaking out of
            // CSV `columns:`/`types:` kwargs or inline row cells.
            let pairs: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}: {}",
                        sql_string_literal(k),
                        spec_value_to_sql_literal(v)
                    )
                })
                .collect();
            format!("{{{}}}", pairs.join(", "))
        }
        // Param refs and expressions in kwargs are unusual — render as placeholders
        SpecValue::Param(p) => format!("${}", p.0),
        SpecValue::Expression(e) => {
            // Render expression as its raw text — interleave spans and params
            let mut out = String::new();
            for (i, span) in e.spans.iter().enumerate() {
                out.push_str(span);
                if let Some(p) = e.params.get(i) {
                    out.push('$');
                    out.push_str(&p.0);
                }
            }
            out
        }
        // An aggregate channel transform reaching a kwarg/literal position is
        // degenerate (aggregates belong on mark channels, consumed by the
        // hexbin / cell lowerers, not in data-source kwargs). Render the SQL
        // aggregate call so the output is at least valid SQL rather than a
        // panic. `count` with no column becomes `count(*)`.
        SpecValue::Aggregate { func, column } => match column {
            Some(col) => format!("{}({})", func.wire_name(), quoted_name(col)),
            None => format!("{}(*)", func.wire_name()),
        },
        // A positional bin reaching a kwarg/literal position is likewise
        // degenerate — bins belong on a rect's positional channel, consumed by
        // `RectLowerer`. Render what is binned so the output is at least
        // valid SQL naming the right thing.
        SpecValue::Bin { operand, .. } => operand.sql(),
        // A `sort:` reaching a kwarg/literal position is degenerate for the
        // same reason — it is a mark option consumed by `BarLowerer`, not a
        // value. Render the ordered column, which is the one identifier in it.
        SpecValue::Sort { by, .. } => quoted_name(by),
        // A computed channel is lowered by its mark. Reaching here is
        // degenerate too, and a bin has no SQL without its axis.
        SpecValue::Transform(t) => t.expr.to_sql().unwrap_or_else(|| "NULL".to_string()),
    }
}

// Observable-Plot default plot margins, pinned to
// `brightfield_render::layout::Margins::default()` (top 20, right 20, bottom
// 30, left 40). Duplicated here because brightfield-sql does not depend on
// brightfield-render; the pixel-space hexbin lowerer needs the plot AREA
// (declared size minus margins) to match the renderer's data→pixel mapping so
// hexes are regular on screen. render's `gpu_layout_defaults_match_observable_plot`
// guards these values on its side.
const PLOT_MARGIN_X: f64 = 40.0 + 20.0;
const PLOT_MARGIN_Y: f64 = 20.0 + 30.0;

/// The pixel AREA (`width`, `height`) of the plot enclosing the mark at
/// `mark_index` — its declared `width`/`height` (or Mosaic defaults) minus the
/// margins. This is the "static plot pixel extent at emit time" the
/// hexbin lowerer bins in. `None` when the mark is not inside a plot.
///
/// A margin the plot writes takes the place of its side's default, except under
/// a hexbin, whose lattice is laid out over the default margins.
fn enclosing_plot_area_px(
    spec: &Spec,
    mark_index: usize,
    kind: brightfield_spec::vocab::MarkKind,
) -> Option<(f64, f64)> {
    use brightfield_spec::layout::{
        DEFAULT_MARGIN_BOTTOM, DEFAULT_MARGIN_LEFT, DEFAULT_MARGIN_RIGHT, DEFAULT_MARGIN_TOP,
    };
    let dims = collect_mark_plot_dims(spec);
    let (w, h) = *dims.get(mark_index)?;
    let (mut across, mut up) = (PLOT_MARGIN_X, PLOT_MARGIN_Y);
    let plot = crate::plot_of_each_mark(spec).get(mark_index).copied()?;
    if let Some(plot) = plot.filter(|_| kind != brightfield_spec::vocab::MarkKind::Hexbin) {
        let written = brightfield_spec::layout::resolve_plot_margins_in(plot, &spec.params);
        across = written.left.unwrap_or(DEFAULT_MARGIN_LEFT)
            + written.right.unwrap_or(DEFAULT_MARGIN_RIGHT);
        up = written.top.unwrap_or(DEFAULT_MARGIN_TOP)
            + written.bottom.unwrap_or(DEFAULT_MARGIN_BOTTOM);
    }
    Some(((w - across).max(1.0), (h - up).max(1.0)))
}

/// The scale types the mark's enclosing plot declared, or linear on both axes
/// for a mark with no enclosing plot.
///
/// The companion of [`enclosing_plot_area_px`], and walked the same way. A
/// plot attribute reaches a mark's lowerer through this walk: the emit path
/// knows which plot the mark sits in, and the mark's own options do not carry
/// the attribute.
fn enclosing_plot_scales(spec: &Spec, mark_index: usize) -> brightfield_spec::layout::PlotCurves {
    collect_mark_plot_scales(spec)
        .get(mark_index)
        .copied()
        .unwrap_or_default()
}

/// [`brightfield_spec::layout::resolve_plot_curves_in`] for each mark, in
/// depth-first mark order — mirroring [`collect_marks`].
fn collect_mark_plot_scales(spec: &Spec) -> Vec<brightfield_spec::layout::PlotCurves> {
    fn walk(
        component: &Component,
        spec: &Spec,
        current: brightfield_spec::layout::PlotCurves,
        out: &mut Vec<brightfield_spec::layout::PlotCurves>,
    ) {
        match component {
            Component::Plot(plot) => {
                let here = brightfield_spec::layout::resolve_plot_curves_in(plot, &spec.params);
                for item in &plot.items {
                    walk(item, spec, here, out);
                }
            }
            Component::HConcat(concat) | Component::VConcat(concat) => {
                for item in &concat.items {
                    walk(item, spec, current, out);
                }
            }
            Component::Mark(_) => out.push(current),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        walk(
            root,
            spec,
            brightfield_spec::layout::PlotCurves::default(),
            &mut out,
        );
    }
    out
}

/// The explicit positional domains (`xDomain`, `yDomain`, `xyDomain`) the
/// mark's enclosing plot declared, resolved against runtime `param_values` and
/// `facts.domain_params`, and overridden per axis by any active settled
/// navigation extent in `facts.nav_domains` when that axis wrote numeric ends.
fn enclosing_plot_domains(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    facts: &SourceFacts,
) -> brightfield_spec::layout::DomainReadings {
    let params_overlay: Option<IndexMap<String, ParamNode>> = if facts.domain_params.is_empty()
        && param_values.is_none_or(IndexMap::is_empty)
    {
        None
    } else {
        let mut merged = spec.params.clone();
        for (k, bounds) in &facts.domain_params {
            let value = match bounds {
                Some(b) => SpecValue::Array(vec![SpecValue::Float(b.lo), SpecValue::Float(b.hi)]),
                None => SpecValue::Null,
            };
            merged.insert(k.clone(), ParamNode::Value(value));
        }
        if let Some(pv) = param_values {
            for (k, v) in pv {
                merged.insert(k.clone(), ParamNode::Value(v.clone()));
            }
        }
        Some(merged)
    };
    let params = params_overlay.as_ref().unwrap_or(&spec.params);
    let mut domains = collect_mark_plot_domains(spec, params)
        .get(mark_index)
        .cloned()
        .unwrap_or_default();
    if let Some((nav_x, nav_y)) = facts.nav_domains.get(&mark_index) {
        if let (Some(bounds), brightfield_spec::layout::DomainReading::Ends { key, .. }) =
            (nav_x, &domains.x)
        {
            domains.x = brightfield_spec::layout::DomainReading::Ends {
                key,
                lo: bounds.lo,
                hi: bounds.hi,
            };
        }
        if let (Some(bounds), brightfield_spec::layout::DomainReading::Ends { key, .. }) =
            (nav_y, &domains.y)
        {
            domains.y = brightfield_spec::layout::DomainReading::Ends {
                key,
                lo: bounds.lo,
                hi: bounds.hi,
            };
        }
    }
    domains
}

/// [`brightfield_spec::layout::data_domains_in`] for each mark, in depth-first
/// mark order — mirroring [`collect_mark_plot_scales`].
fn collect_mark_plot_domains(
    spec: &Spec,
    params: &IndexMap<String, ParamNode>,
) -> Vec<brightfield_spec::layout::DomainReadings> {
    fn walk(
        component: &Component,
        params: &IndexMap<String, ParamNode>,
        current: &brightfield_spec::layout::DomainReadings,
        out: &mut Vec<brightfield_spec::layout::DomainReadings>,
    ) {
        match component {
            Component::Plot(plot) => {
                let here = brightfield_spec::layout::data_domains_in(plot, params);
                for item in &plot.items {
                    walk(item, params, &here, out);
                }
            }
            Component::HConcat(concat) | Component::VConcat(concat) => {
                for item in &concat.items {
                    walk(item, params, current, out);
                }
            }
            Component::Mark(_) => out.push(current.clone()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        walk(
            root,
            params,
            &brightfield_spec::layout::DomainReadings::default(),
            &mut out,
        );
    }
    out
}

/// The stack offset the mark's enclosing plot declared, or
/// [`brightfield_spec::layout::StackOffset::None`] for a mark with no
/// enclosing plot.
///
/// The companion of `enclosing_plot_scales`, walked the same way and for the
/// same reason: the attribute sits on the plot and the mark's own options do
/// not carry it.
pub fn enclosing_plot_stack_offset(
    spec: &Spec,
    mark_index: usize,
) -> brightfield_spec::layout::StackOffset {
    collect_mark_stack_offsets(spec)
        .get(mark_index)
        .copied()
        .unwrap_or_default()
}

/// [`brightfield_spec::layout::resolve_plot_stack_offset`] for each mark, in
/// depth-first mark order — mirroring [`collect_mark_plot_scales`].
fn collect_mark_stack_offsets(spec: &Spec) -> Vec<brightfield_spec::layout::StackOffset> {
    fn walk(
        component: &Component,
        current: brightfield_spec::layout::StackOffset,
        out: &mut Vec<brightfield_spec::layout::StackOffset>,
    ) {
        match component {
            Component::Plot(plot) => {
                let here = brightfield_spec::layout::resolve_plot_stack_offset(plot);
                for item in &plot.items {
                    walk(item, here, out);
                }
            }
            Component::HConcat(concat) | Component::VConcat(concat) => {
                for item in &concat.items {
                    walk(item, current, out);
                }
            }
            Component::Mark(_) => out.push(current),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        walk(
            root,
            brightfield_spec::layout::StackOffset::default(),
            &mut out,
        );
    }
    out
}

/// The columns the mark at `mark_index` is split into small multiples by,
/// judged against the plot that holds it; empty for a mark with no plot.
#[must_use]
pub fn enclosing_plot_facets(
    spec: &Spec,
    mark_index: usize,
) -> brightfield_spec::layout::MarkFacets {
    fn walk(
        component: &Component,
        plot: Option<&brightfield_spec::ast::PlotNode>,
        left: &mut usize,
    ) -> Option<brightfield_spec::layout::MarkFacets> {
        match component {
            Component::Plot(node) => node.items.iter().find_map(|i| walk(i, Some(node), left)),
            Component::HConcat(concat) | Component::VConcat(concat) => {
                concat.items.iter().find_map(|i| walk(i, plot, left))
            }
            Component::Mark(mark) => {
                if *left == 0 {
                    return Some(
                        plot.map(|p| brightfield_spec::layout::resolve_mark_facets(mark, p))
                            .unwrap_or_default(),
                    );
                }
                *left -= 1;
                None
            }
            _ => None,
        }
    }
    let mut left = mark_index;
    spec.root
        .as_ref()
        .and_then(|root| walk(root, None, &mut left))
        .unwrap_or_default()
}

/// Declared plot `(width, height)` for each mark, in depth-first mark order —
/// mirroring [`collect_marks`]. A mark inside a plot inherits that plot's
/// declared size (or the Mosaic defaults); a mark with no enclosing plot gets
/// the defaults.
fn collect_mark_plot_dims(spec: &Spec) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_mark_plot_dims_in(root, None, &mut out);
    }
    out
}

fn collect_mark_plot_dims_in(
    component: &Component,
    current: Option<(f64, f64)>,
    out: &mut Vec<(f64, f64)>,
) {
    use brightfield_spec::ast::PlotNode;
    use brightfield_spec::layout::{DEFAULT_PLOT_HEIGHT, DEFAULT_PLOT_WIDTH};

    fn plot_dim(node: &PlotNode, key: &str, default: f64) -> f64 {
        node.attributes
            .get(key)
            .and_then(|v| match v {
                SpecValue::Integer(n) => Some(*n as f64),
                SpecValue::Float(f) => Some(*f),
                _ => None,
            })
            .unwrap_or(default)
    }

    match component {
        Component::Plot(plot) => {
            let dims = (
                plot_dim(plot, "width", DEFAULT_PLOT_WIDTH),
                plot_dim(plot, "height", DEFAULT_PLOT_HEIGHT),
            );
            for item in &plot.items {
                collect_mark_plot_dims_in(item, Some(dims), out);
            }
        }
        Component::HConcat(concat) | Component::VConcat(concat) => {
            for item in &concat.items {
                collect_mark_plot_dims_in(item, current, out);
            }
        }
        Component::Mark(_) => {
            out.push(current.unwrap_or((
                brightfield_spec::layout::DEFAULT_PLOT_WIDTH,
                brightfield_spec::layout::DEFAULT_PLOT_HEIGHT,
            )));
        }
        _ => {}
    }
}

/// Collect all `Mark` nodes from the spec's component tree (depth-first).
pub fn collect_marks(spec: &Spec) -> Vec<&Mark> {
    let mut marks = Vec::new();
    if let Some(root) = &spec.root {
        collect_marks_from_component(root, &mut marks);
    }
    marks
}

fn collect_marks_from_component<'a>(component: &'a Component, marks: &mut Vec<&'a Mark>) {
    match component {
        Component::Plot(plot) => {
            for item in &plot.items {
                collect_marks_from_component(item, marks);
            }
        }
        Component::HConcat(concat) | Component::VConcat(concat) => {
            for child in &concat.items {
                collect_marks_from_component(child, marks);
            }
        }
        Component::Mark(mark) => marks.push(mark),
        // Legends, interactors, inputs, spacers don't contain marks
        _ => {}
    }
}

/// The plot node each mark sits in, indexed like [`collect_marks`].
///
/// **The join a renderer needs and the AST does not carry.** A `Mark` has no
/// back-pointer to its plot, and a plot-level attribute — `projectionType`
/// especially — has to reach the mark that draws under it. Built from
/// [`collect_plot_groups`] and `collect_plot_nodes` rather than by a third walk
/// of the tree, so the mark ordering here is the same ordering the engine
/// returns results in by construction and not by two traversals agreeing.
///
/// `None` for a bare mark that is not inside any plot (degenerate; Mosaic marks
/// normally live in a plot), which reads as "this mark's plot names no
/// projection".
#[must_use]
pub fn plot_of_each_mark(spec: &Spec) -> Vec<Option<&PlotNode>> {
    let nodes = brightfield_spec::layout::collect_plot_nodes(spec);
    let mut out: Vec<Option<&PlotNode>> = vec![None; collect_marks(spec).len()];
    for group in collect_plot_groups(spec) {
        let Some((_, node)) = nodes.iter().find(|(path, _)| *path == group.plot_path) else {
            continue;
        };
        for mi in group.mark_indices {
            if let Some(slot) = out.get_mut(mi) {
                *slot = Some(*node);
            }
        }
    }
    out
}

/// Whether the mark's enclosing plot rounds the ends of its axes.
fn enclosing_plot_axis_ends(spec: &Spec, mark_index: usize) -> brightfield_spec::layout::AxisEnds {
    plot_of_each_mark(spec)
        .get(mark_index)
        .copied()
        .flatten()
        .map(|plot| brightfield_spec::layout::resolve_axis_ends_in(plot, &spec.params))
        .unwrap_or_default()
}

/// Collect marks paired with their depth-first component paths.
///
/// Path format mirrors `brightfield-engine`'s `build_mark_index_map`:
/// `root/<container>[<idx>]/.../mark[<wirename>]`. Used by `emit_query` to
/// compute a mark's parent plot path for selection self-exclusion.
pub fn collect_marks_with_paths(spec: &Spec) -> Vec<(&Mark, String)> {
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_marks_with_paths_in(root, "root", &mut out);
    }
    out
}

fn collect_marks_with_paths_in<'a>(
    component: &'a Component,
    prefix: &str,
    out: &mut Vec<(&'a Mark, String)>,
) {
    match component {
        Component::Plot(plot) => {
            for (i, item) in plot.items.iter().enumerate() {
                let child = format!("{prefix}/plot[{i}]");
                collect_marks_with_paths_in(item, &child, out);
            }
        }
        Component::HConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                let child = format!("{prefix}/hconcat[{i}]");
                collect_marks_with_paths_in(item, &child, out);
            }
        }
        Component::VConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                let child = format!("{prefix}/vconcat[{i}]");
                collect_marks_with_paths_in(item, &child, out);
            }
        }
        Component::Mark(mark) => {
            let path = format!("{prefix}/mark[{}]", mark.kind.wire_name());
            out.push((mark, path));
        }
        _ => {}
    }
}

/// A plot and the flat mark indices it owns.
///
/// `mark_indices` are indices into the depth-first mark order produced by
/// [`collect_marks`] — i.e. the same order the engine executes and returns
/// results in — so a consumer can pull each plot's results out of a flat
/// `execute_all` vector. `plot_path` is the plot node's component path (e.g.
/// `root`, `root/hconcat[0]`), matching the identity attached to the layout
/// tree, so a positioned plot rect joins back to its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlotGroup {
    /// Component path of the owning plot node.
    pub plot_path: String,
    /// Indices (into [`collect_marks`] order) of the marks in this plot.
    pub mark_indices: Vec<usize>,
}

/// Group the spec's marks by their owning plot, in first-appearance order.
///
/// One [`PlotGroup`] per `Plot` node, carrying the flat mark indices of every
/// mark inside it. Note the path scheme labels each *item* of a plot as
/// `plot[i]`, so the per-mark path's `plot[i]` segment is an item index, not the
/// plot's identity — grouping therefore keys on the plot node's own path
/// (computed by this walk) rather than `analysis::parent_plot`. A mark that is
/// not inside any plot (degenerate; Mosaic marks normally live in a plot) gets
/// its own single-mark group so it still renders.
pub fn collect_plot_groups(spec: &Spec) -> Vec<PlotGroup> {
    let mut groups: Vec<PlotGroup> = Vec::new();
    let mut next_mark: usize = 0;
    if let Some(root) = &spec.root {
        collect_plot_groups_in(root, "root", None, &mut next_mark, &mut groups);
    }
    groups
}

fn collect_plot_groups_in(
    component: &Component,
    path: &str,
    current_group: Option<usize>,
    next_mark: &mut usize,
    groups: &mut Vec<PlotGroup>,
) {
    match component {
        Component::Plot(plot) => {
            // A plot node is a render unit: open a group keyed on its own path,
            // then route its marks into it.
            let group_idx = groups.len();
            groups.push(PlotGroup {
                plot_path: path.to_string(),
                mark_indices: Vec::new(),
            });
            for (i, item) in plot.items.iter().enumerate() {
                collect_plot_groups_in(
                    item,
                    &format!("{path}/plot[{i}]"),
                    Some(group_idx),
                    next_mark,
                    groups,
                );
            }
        }
        Component::HConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_plot_groups_in(
                    item,
                    &format!("{path}/hconcat[{i}]"),
                    current_group,
                    next_mark,
                    groups,
                );
            }
        }
        Component::VConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_plot_groups_in(
                    item,
                    &format!("{path}/vconcat[{i}]"),
                    current_group,
                    next_mark,
                    groups,
                );
            }
        }
        Component::Mark(_) => {
            let idx = *next_mark;
            *next_mark += 1;
            match current_group {
                Some(g) => groups[g].mark_indices.push(idx),
                None => groups.push(PlotGroup {
                    plot_path: path.to_string(),
                    mark_indices: vec![idx],
                }),
            }
        }
        _ => {}
    }
}

/// Emit a query for a single mark in the spec.
///
/// `param_values` carries current runtime values for param substitution.
/// `None` falls back to `Prepared` mode with `?` placeholders.
///
/// `selection_predicates` carries per-contributor predicates for any selection
/// the mark's `filter_by` references (v2 runtime coordinator). The
/// outer slice is `(selection_name, contributors_for_that_selection)` —
/// `compile_selection` is invoked when the mark's filter_by selection name
/// matches an entry, and the mark's stable plot-node path is used as
/// `self_source` for crossfilter exclusion. `None` (or an empty slice) means "no live
/// selections" — the predicate falls back to `Predicate::True` and the
/// emitted query is unfiltered, the same behaviour as before this card.
///
/// # Errors
///
/// Returns `EmitError::UnsupportedMark` for marks whose `MarkKind` has no
/// registered lowering (defence-in-depth; preflight should reject first).
pub fn emit_query(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
) -> Result<EmittedQuery, EmitError> {
    let passes: Vec<Box<dyn crate::passes::Pass>> = vec![];
    emit_query_with_passes(
        spec,
        mark_index,
        param_values,
        selection_predicates,
        &passes,
    )
}

/// Lower a single mark to its query plan **before any selection threading** —
/// the pure lowerer output plus the mark's component path.
///
/// This is the seam the automatic pre-aggregation layer analyses: the cube
/// derivation needs the mark's plan *without* the live selection filter (the
/// active clause becomes cube dimensions instead), and it must see exactly the
/// plan [`emit_query`] starts from — so both call this one function.
///
/// # Errors
///
/// [`EmitError::InvariantViolation`] if `mark_index` is out of bounds;
/// otherwise whatever the mark's lowerer returns.
pub fn lower_mark_plan(spec: &Spec, mark_index: usize) -> Result<(QueryPlan, String), EmitError> {
    lower_mark_plan_keyed(spec, mark_index, &SourceFacts::default())
}

/// [`lower_mark_plan`], with what the spec's tables hold ([`SourceFacts`]).
/// The default lowers exactly as [`lower_mark_plan`] does.
///
/// A mark that reads `from: $param` is lowered as one that names the table
/// itself, so the plan holds the table's name and a change of table is a
/// change of plan.
///
/// # Errors
///
/// As [`lower_mark_plan`].
pub fn lower_mark_plan_keyed(
    spec: &Spec,
    mark_index: usize,
    facts: &SourceFacts,
) -> Result<(QueryPlan, String), EmitError> {
    lower_mark_plan_with_params(spec, mark_index, None, facts)
}

fn lower_mark_plan_with_params(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    facts: &SourceFacts,
) -> Result<(QueryPlan, String), EmitError> {
    // Use the path-aware mark walker so we can compute the parent plot
    // identity for selection self-exclusion (v2 decision 4).
    let marks_with_paths = collect_marks_with_paths(spec);
    let (mark, mark_path) =
        marks_with_paths
            .get(mark_index)
            .ok_or_else(|| EmitError::InvariantViolation {
                detail: format!(
                    "mark_index {} out of bounds (spec has {} marks)",
                    mark_index,
                    marks_with_paths.len()
                ),
            })?;

    let lowerers = default_lowerers();
    let ctx = LowerCtx {
        data_sources: &spec.data,
        params: &spec.params,
        plot_px: enclosing_plot_area_px(spec, mark_index, mark.kind),
        scales: enclosing_plot_scales(spec, mark_index),
        domains: enclosing_plot_domains(spec, mark_index, param_values, facts),
        stack_offset: enclosing_plot_stack_offset(spec, mark_index),
        axis_ends: enclosing_plot_axis_ends(spec, mark_index),
        facets: enclosing_plot_facets(spec, mark_index),
        geometry_keys: &facts.geometry_keys,
        dates: &facts.dates,
        zoned: &facts.zoned,
    };

    let read = reading_its_table(mark, spec, facts);
    let read = crate::readout_keys::without_absent(read, facts, &spec.params);
    let lowerer = find_lowerer(mark.kind, &lowerers);
    // A kind nothing draws is refused by name, whatever its channels hold.
    let drawn = lowerers.iter().any(|(kind, _)| *kind == mark.kind);
    let computed = if drawn {
        crate::computed::lower_computed(&read, &ctx, lowerer)?
    } else {
        None
    };
    let plan = match computed {
        Some(plan) => plan,
        None => {
            crate::readout_keys::split_by_readout(lowerer.lower(&read, &ctx)?, &read, ctx.params)
        }
    };
    Ok((plan, (*mark_path).to_string()))
}

/// `mark` with the table its `from: $param` names now in place of the
/// parameter, or `mark` itself when it names its table.
fn reading_its_table<'a>(
    mark: &'a Mark,
    spec: &Spec,
    facts: &SourceFacts,
) -> std::borrow::Cow<'a, Mark> {
    use brightfield_spec::ast::{table_param, MarkData};
    match &mark.data {
        Some(MarkData::From { source, .. }) if table_param(source).is_some() => {
            let table = facts.table(source, &spec.params).to_string();
            let mut read = mark.clone();
            if let Some(MarkData::From { source, .. }) = &mut read.data {
                *source = table;
            }
            std::borrow::Cow::Owned(read)
        }
        _ => std::borrow::Cow::Borrowed(mark),
    }
}

/// Whether `plan` ranks a bar's bands, whole or panel by panel. A selection
/// narrows the rows such a ranking is of, so it belongs beneath it.
fn plan_ranks_bands(plan: &QueryPlan) -> bool {
    match plan {
        QueryPlan::RankBands { .. } => true,
        QueryPlan::Projection { input, columns } => ranks_bands(columns) || plan_ranks_bands(input),
        QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. }
        | QueryPlan::Filter { input, .. } => plan_ranks_bands(input),
        _ => false,
    }
}

/// Thread a compiled selection predicate into a lowered plan at the
/// semantically correct level.
///
/// For a **row-level plan** (Source / Filter / Projection chains) the filter
/// wraps the whole plan — the historical placement, byte-unchanged.
///
/// For an **aggregating plan** (`Aggregation` / `AggregateScalar`, possibly
/// under `Order` and `Limit`) the predicate is pushed onto the aggregation's *input*: a
/// selection filters the base rows that get aggregated, it does not filter the
/// aggregated output (whose columns are the group keys and aggregate aliases —
/// the brushed column is usually not among them, and even when an alias
/// collides, filtering bins is not filtering rows). This is the Mosaic
/// semantics the pre-aggregation layer's cube rewrite reproduces, so the
/// direct query and the cube-served query cannot disagree.
fn apply_selection_filter(plan: QueryPlan, predicate: Predicate) -> QueryPlan {
    // A window over rows covers the ones the selection keeps, so the selection
    // goes beneath it and nowhere else in the plan.
    if holds_window(&plan) {
        return filter_beneath_window(plan, &predicate);
    }
    match plan {
        QueryPlan::Order { input, keys } => QueryPlan::Order {
            input: Box::new(apply_selection_filter(*input, predicate)),
            keys,
        },
        // A `sort: {limit: n}` bar is `Limit{Order{Aggregation{…}}}`, and the
        // filter has to reach past the truncation as well as past the order.
        // Wrapping here instead would filter the top n rather than take the
        // top n of what the selection keeps — a different chart, and the one
        // both corpus `barX` marks would have drawn, since each carries a
        // `filterBy`.
        QueryPlan::Limit {
            input,
            limit,
            offset,
        } => QueryPlan::Limit {
            input: Box::new(apply_selection_filter(*input, predicate)),
            limit,
            offset,
        },
        // The totals bands are ranked by are totals of the rows the selection
        // keeps, sampled or not.
        QueryPlan::RankBands {
            input,
            band,
            value,
            dir,
            limit,
        } => QueryPlan::RankBands {
            input: Box::new(apply_selection_filter(*input, predicate)),
            band,
            value,
            dir,
            limit,
        },
        QueryPlan::Sample {
            input,
            modulus,
            whole,
        } if plan_ranks_bands(&input) => QueryPlan::Sample {
            input: Box::new(apply_selection_filter(*input, predicate)),
            modulus,
            whole,
        },
        QueryPlan::Aggregation {
            input,
            group_by,
            aggregates,
        } => QueryPlan::Aggregation {
            input: Box::new(QueryPlan::Filter { input, predicate }),
            group_by,
            aggregates,
        },
        QueryPlan::AggregateScalar { input, aggregates } => QueryPlan::AggregateScalar {
            input: Box::new(QueryPlan::Filter { input, predicate }),
            aggregates,
        },
        // A split bar's ranking of its bands sits above its rows, grouped or
        // not, and the selection narrows the rows the ranking is of.
        QueryPlan::Projection { input, columns } if ranks_bands(&columns) => {
            QueryPlan::Projection {
                input: Box::new(apply_selection_filter(*input, predicate)),
                columns,
            }
        }
        QueryPlan::Filter {
            input,
            predicate: outer,
        } if matches!(&*input, QueryPlan::Projection { columns, .. } if ranks_bands(columns)) => {
            QueryPlan::Filter {
                input: Box::new(apply_selection_filter(*input, predicate)),
                predicate: outer,
            }
        }
        QueryPlan::PixelGrid { input, mut grid } => {
            let input = match grid.narrow(predicate) {
                Predicate::True => input,
                predicate => Box::new(QueryPlan::Filter { input, predicate }),
            };
            QueryPlan::PixelGrid { input, grid }
        }
        // The rows are grouped inside the join, and that is where a selection
        // narrows them: every shape stays in the result and only its value
        // moves. Above the join the rows' own columns are not in scope.
        QueryPlan::AttachShapes {
            input,
            shapes,
            shapes_key,
            key,
            shape_columns,
            shapes_filter,
            values,
        } => QueryPlan::AttachShapes {
            input: Box::new(apply_selection_filter(*input, predicate)),
            shapes,
            shapes_key,
            key,
            shape_columns,
            shapes_filter,
            values,
        },
        other => QueryPlan::Filter {
            input: Box::new(other),
            predicate,
        },
    }
}

/// Whether a computed column in `plan` reads the rows around it.
fn holds_window(plan: &QueryPlan) -> bool {
    match plan {
        QueryPlan::Compute {
            input, windowed, ..
        } => *windowed || holds_window(input),
        QueryPlan::Filter { input, .. }
        | QueryPlan::Projection { input, .. }
        | QueryPlan::Aggregation { input, .. }
        | QueryPlan::AggregateScalar { input, .. }
        | QueryPlan::Bin { input, .. }
        | QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. }
        | QueryPlan::RankBands { input, .. }
        | QueryPlan::Sample { input, .. }
        | QueryPlan::PixelGrid { input, .. }
        | QueryPlan::AttachShapes { input, .. } => holds_window(input),
        QueryPlan::Source { .. } | QueryPlan::Singleton { .. } | QueryPlan::InlineRows { .. } => {
            false
        }
    }
}

/// `plan` with `predicate` on the rows its windowed columns are worked out
/// over.
fn filter_beneath_window(mut plan: QueryPlan, predicate: &Predicate) -> QueryPlan {
    match &mut plan {
        QueryPlan::Compute {
            input,
            windowed: true,
            ..
        } => {
            let rows = std::mem::replace(
                &mut **input,
                QueryPlan::Singleton {
                    columns: Vec::new(),
                },
            );
            **input = QueryPlan::Filter {
                input: Box::new(rows),
                predicate: predicate.clone(),
            };
        }
        // A range along the grid's own axis moves its ends, window or not.
        QueryPlan::PixelGrid { input, grid } => {
            let left = grid.narrow(predicate.clone());
            if left != Predicate::True {
                let rows = std::mem::replace(
                    &mut **input,
                    QueryPlan::Singleton {
                        columns: Vec::new(),
                    },
                );
                **input = filter_beneath_window(rows, &left);
            }
        }
        QueryPlan::Compute { input, .. }
        | QueryPlan::Filter { input, .. }
        | QueryPlan::Projection { input, .. }
        | QueryPlan::Aggregation { input, .. }
        | QueryPlan::AggregateScalar { input, .. }
        | QueryPlan::Bin { input, .. }
        | QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. }
        | QueryPlan::RankBands { input, .. }
        | QueryPlan::Sample { input, .. }
        | QueryPlan::AttachShapes { input, .. } => {
            let rows = std::mem::replace(
                &mut **input,
                QueryPlan::Singleton {
                    columns: Vec::new(),
                },
            );
            **input = filter_beneath_window(rows, predicate);
        }
        QueryPlan::Source { .. } | QueryPlan::Singleton { .. } | QueryPlan::InlineRows { .. } => {}
    }
    plan
}

/// The selection name a mark subscribes to via `data: { filterBy: $name }`,
/// with the mark's component path — the pre-aggregation layer's per-mark
/// lookup. `None` for an out-of-bounds index or a mark without `filterBy`.
#[must_use]
pub fn mark_selection_name(spec: &Spec, mark_index: usize) -> Option<(String, String)> {
    let marks_with_paths = collect_marks_with_paths(spec);
    let (mark, mark_path) = marks_with_paths.get(mark_index)?;
    let name = mark_filter_by_name(mark)?;
    Some((name.to_string(), (*mark_path).to_string()))
}

/// Interpolate `$name` scalar params into a SQL string — the same
/// substitution [`emit_query`] applies to its rendered SQL, exposed for
/// callers (the pre-aggregation layer) that render additional SQL from the
/// same plans and must agree byte-for-byte on param handling.
#[must_use]
pub fn interpolate_sql(sql: &str, params: &ParamValues) -> String {
    interpolate_params(sql, params)
}

/// Emit a query for a single mark, applying the given passes to the plan.
///
/// Pass-aware variant of [`emit_query`]. Same `param_values` /
/// `selection_predicates` contract, and never sampled — see
/// [`emit_query_sampled`].
pub fn emit_query_with_passes(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
    extra_passes: &[Box<dyn crate::passes::Pass>],
) -> Result<EmittedQuery, EmitError> {
    emit_query_sampled(
        spec,
        mark_index,
        param_values,
        selection_predicates,
        extra_passes,
        None,
    )
}

/// [`emit_query_with_passes`], plus the one place a pushed-down sample is
/// introduced.
///
/// `sample: None` reproduces the unsampled emission **byte for byte** — the
/// plan is not touched, so an unsampled chart's SQL and its query count are
/// unchanged by this feature's existence, which
/// `sample_leaves_unsampled_emission_byte_identical` asserts.
///
/// # Where the clause goes, and why both bounds are silent if broken
///
/// The sample is inserted immediately after the mark's plan is lowered, which
/// puts it in the one position that satisfies two constraints pulling in
/// opposite directions:
///
/// - **Above the mark's projection.** [`QueryPlan::Sample`] renders
///   `hash(_s)`, and `_s` is whatever the subquery beneath it projects. Placed
///   under the mark's channel projection it would hash the SOURCE row — which
///   DuckDB compiles to `hash(struct_pack(<every column>))` and which
///   therefore requires reading every column, destroying parquet projection
///   pushdown on the exact query that needed it most.
/// - **Below the highlight projection.** The highlight pass appends a
///   `(<pred>) AS __bf_selected` column. If the sample sat above that, the
///   selected-flag would be part of the hashed tuple and **the sample would
///   reshuffle on every selection change** — a brush would silently redraw a
///   different subset of points, which is precisely the determinism the whole
///   scheme exists to provide.
///   `sample_sits_below_the_highlight_projection_so_a_brush_cannot_reshuffle_it`
///   pins this structurally — by extracting the hashed subquery's own text and
///   requiring the flag to be absent from it, not by comparing where two
///   substrings land, which an earlier version did and which held under the
///   very relocation it existed to catch. What that placement costs when it is
///   wrong is measured over rows in `brightfield-engine`'s
///   `the_highlight_flag_must_stay_outside_the_hashed_tuple`: 41-43% of the
///   drawn set re-drawn by a single brush move.
///
/// The [`Predicate`] threading in between is order-free: the hash is a function
/// of the row, so sampling then filtering and filtering then sampling select
/// the same rows.
///
/// Emitting here also keeps the pre-aggregation layer consistent for free.
/// [`lower_mark_plan`] is what the cube derivation analyses, and it runs
/// *before* this, so the cube never sees a `Sample` node. The two paths cannot
/// both engage anyway: a sample is only applied to a NON-aggregating plan (an
/// aggregating mark's picture is O(bins), not O(rows), so it has nothing to
/// gain and its output rows are not the rows anyone means), while the cube only
/// serves aggregating plans — and the cube's own chain check rejects unknown
/// node kinds through a catch-all, so a `Sample` in a chain would decline the
/// cube rather than mis-serve it. `sampling_and_the_cube_stay_disjoint` asserts
/// the guard rather than trusting the argument.
pub fn emit_query_sampled(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
    extra_passes: &[Box<dyn crate::passes::Pass>],
    sample: Option<SampleRate>,
) -> Result<EmittedQuery, EmitError> {
    emit_query_keyed(
        spec,
        mark_index,
        param_values,
        selection_predicates,
        extra_passes,
        sample,
        &SourceFacts::default(),
    )
}

/// [`emit_query_sampled`], with what the spec's tables hold ([`SourceFacts`]).
/// The default emits exactly what [`emit_query_sampled`] does.
///
/// # Errors
///
/// As [`emit_query_sampled`].
pub fn emit_query_keyed(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
    extra_passes: &[Box<dyn crate::passes::Pass>],
    sample: Option<SampleRate>,
    facts: &SourceFacts,
) -> Result<EmittedQuery, EmitError> {
    let plan = plan_for_mark_keyed(
        spec,
        mark_index,
        param_values,
        selection_predicates,
        sample,
        facts,
    )?;

    // Apply optimisation passes (built-in + caller-provided).
    let plan = apply_passes(plan, extra_passes);

    let plan_hash = plan.hash_structural();
    let mut bindings: Vec<Binding> = Vec::new();
    let rendered = render_query(&plan, &mut bindings);

    // Interpolate scalar param values into the emitted SQL (Decision 1).
    // `$name` placeholders in lowerer-emitted projections / filter
    // expressions are substituted with escaped literals via
    // `spec_value_to_sql_literal`; names absent from `param_values` are left
    // intact. `plan_hash` stays STRUCTURAL — `execute_emitted` runs this concrete
    // `sql` directly and dedups on the literal SQL string via the LRU sql_cache,
    // so the value need not enter the hash. (An earlier value-fold into plan_hash
    // was removed: it was redundant with the direct execution and made the
    // plan-stability cache grow unbounded under a swept param — see
    // engine::execute_emitted.)
    let sql = match param_values {
        Some(params) => interpolate_params(&rendered, params),
        None => rendered,
    };

    Ok(EmittedQuery {
        sql,
        bindings,
        plan_hash,
    })
}

/// The plan a mark's caller-provided passes are handed — everything
/// [`emit_query_sampled`] builds **before** `extra_passes` run, and nothing
/// after.
///
/// It exists so a caller can ask a pass a question ABOUT the plan it is going
/// to be applied to and get an answer from the same plan the emitter will use.
/// The one caller today is the navigation layer: a
/// [`NavigationFilterPass`](crate::navigation_filter_pass::NavigationFilterPass)
/// resolves each axis against the plan's shape and emits nothing for an axis it
/// cannot place honestly, and the chart pane has to be able to SAY that a mark
/// did not rescope. Re-deriving "does this mark aggregate" beside the emitter
/// would be one refactor away from disagreeing with it silently, which is
/// exactly how the decline came to be computed and thrown away in the first
/// place.
///
/// `param_values` decide two things here: whether an area whose `z` is a param
/// stacks, and so whether its places are sampled whole, and the ends of a
/// domain a param gives, which a mark that bins cuts its cells from. A scalar
/// param in an expression is written into the rendered SQL, not into the plan.
///
/// # Errors
///
/// As [`emit_query_sampled`].
pub fn plan_for_mark(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
    sample: Option<SampleRate>,
) -> Result<QueryPlan, EmitError> {
    plan_for_mark_keyed(
        spec,
        mark_index,
        param_values,
        selection_predicates,
        sample,
        &SourceFacts::default(),
    )
}

/// [`plan_for_mark`], with what the spec's tables hold ([`SourceFacts`]). The
/// default plans exactly as [`plan_for_mark`] does.
///
/// # Errors
///
/// As [`plan_for_mark`].
pub fn plan_for_mark_keyed(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
    sample: Option<SampleRate>,
    facts: &SourceFacts,
) -> Result<QueryPlan, EmitError> {
    let (mut plan, mark_path) = lower_mark_plan_with_params(spec, mark_index, param_values, facts)?;
    let marks_with_paths = collect_marks_with_paths(spec);
    let (mark, _) = marks_with_paths
        .get(mark_index)
        .expect("bounds checked by lower_mark_plan");

    // The sample, at the one position that is above the mark's projection and
    // below the highlight projection. Guarded by `plan_returns_rows` so
    // aggregating plans (bins) and literal mark plans (`InlineRows`,
    // `Singleton`, checked in `inline_rows_mark_is_not_sampled_or_highlight_projected`)
    // stay unsampled, and skipped when a row-picking `select:` is active so the
    // mark picks from all rows.
    if let Some(rate) = sample {
        let plot_offset = enclosing_plot_stack_offset(spec, mark_index);
        let interval_stacked_rect =
            brightfield_spec::analysis::stacked_rect(mark, param_values, plot_offset).is_some()
                && mark.options.contains_key("interval");
        if plan_returns_rows(&plan)
            && !interval_stacked_rect
            && brightfield_spec::layout::mark_row_select(mark, param_values).is_none()
        {
            plan = QueryPlan::Sample {
                input: Box::new(plan),
                modulus: rate.modulus(),
                // A stack missing some of its series' rows would end short.
                whole: brightfield_spec::analysis::stacked_area(mark, param_values)
                    .or_else(|| {
                        brightfield_spec::analysis::stacked_rect(mark, param_values, plot_offset)
                    })
                    .map(|stack| stack.band),
            };
        }
    }

    // Selection threading: if the mark has a filter_by reference and the
    // referenced name is a selection (`selection_node`), compile the live
    // contributors into a predicate and thread it into the lowered plan.
    // The mark's own path goes with it, since a clause can spare a whole plot
    // or this one mark (`brightfield_spec::contributor`).
    if let Some(selection_name) = mark_filter_by_name(mark) {
        if let Some(sel_node) = selection_node(spec, selection_name) {
            let contributors: &[(String, Predicate)] = selection_predicates
                .and_then(|all| {
                    all.iter()
                        .find(|(n, _)| n == selection_name)
                        .map(|(_, c)| c.as_slice())
                })
                .unwrap_or(&[]);
            let predicate = compile_selection(&sel_node, &mark_path, contributors);
            // Skip wrapping in Predicate::True case so unfiltered queries
            // stay structurally identical to pre-card behaviour (relied on
            // by existing render-shape tests).
            if predicate != Predicate::True {
                plan = apply_selection_filter(plan, predicate);
            }
        }
    }

    // Highlight membership projection: if this mark's plot carries a
    // `highlight, by: $sel` interactor, project a per-row boolean
    // `(<pred>) AS __bf_selected` OUTSIDE the (possibly filtered) plan instead of
    // filtering — the mark keeps its full batch and DIMS the non-matching rows.
    // Membership evaluates against the source table (so a
    // splom panel highlights on a column it does not plot). An empty selection
    // compiles to `True` → no projection → the mark renders exactly as at rest.
    //
    // AN AGGREGATING PLAN TAKES THE OTHER BRANCH, and the guard that sends it
    // there stays. The reason it was written is still true: the rows of an
    // aggregating plan are GROUPS, so there is no row for a per-row membership
    // boolean to be about, and a `(<pred>)` in the select list of a `GROUP BY`
    // is neither grouped nor aggregated: DuckDB rejects it whenever the
    // brushed column is not one of the mark's own grouping dimensions, which is
    // exactly the cross-filter case. What changes is that an additive group
    // (`count` or `sum`) gets its matching conditional selected part
    // (`selected_part_aggregate`), which is in the same units as the drawn bar,
    // while non-additive aggregates (`avg`, `min`, `max`) get no column because
    // a subset's mean or extremum is not a part of the whole bar.
    //
    // That second branch is narrowed to marks `mark_can_honour_highlight`
    // accepts, which is where the render side reads a highlight. A column no
    // renderer looks at is SQL a chart pays for and nobody sees, and the
    // aggregating families outside that list (heatmaps, rasters, hexbins and
    // contours) have no bar to draw a part of.
    //
    // One departure from the filterBy path above: a highlight does not
    // self-exclude (`HIGHLIGHT_NO_SELF_EXCLUDE`), because the brushed plot must
    // dim its OWN rows (`highlight_does_not_self_exclude`). A declared VALUE param is not a selection and is skipped (analysis
    // warns HighlightBindingNonSelection).
    let mark_highlight_by = collect_mark_highlight_by(spec);
    if let Some(Some(selection_name)) = mark_highlight_by.get(mark_index) {
        if let Some(sel_node) = selection_node(spec, selection_name) {
            let contributors: &[(String, Predicate)] = selection_predicates
                .and_then(|all| {
                    all.iter()
                        .find(|(n, _)| n == selection_name)
                        .map(|(_, c)| c.as_slice())
                })
                .unwrap_or(&[]);
            let predicate = compile_selection(&sel_node, HIGHLIGHT_NO_SELF_EXCLUDE, contributors);
            if predicate != Predicate::True {
                plan = if plan_aggregates(&plan) {
                    if brightfield_spec::analysis::mark_can_honour_highlight(mark) {
                        project_selected_count(plan, &predicate)
                    } else {
                        plan
                    }
                } else if plan_returns_rows(&plan) {
                    QueryPlan::Projection {
                        input: Box::new(plan),
                        columns: vec![
                            "*".to_string(),
                            format!("({predicate}) AS {SELECTED_COLUMN}"),
                        ],
                    }
                } else {
                    plan
                };
            }
        }
    }

    Ok(plan)
}

/// Add the per-group selected part to an aggregating plan, as a second
/// aggregate beside the additive measure the mark already asked for.
///
/// The predicate sits inside the aggregate rather than in a `WHERE` (a summed
/// boolean for `COUNT(*)`, or a `FILTER (WHERE ...)` conditional `sum` for
/// `sum(col)`). Two things follow, and both are the reason this shape was
/// chosen over filtering.
///
/// * **The group keeps its full measure.** The mark stays unfiltered, so its
///   bar is still the whole total and the selected part is in the same units as
///   that total. A `WHERE` would give the subset and lose the denominator.
/// * **The brushed column need not be a grouping dimension.** The expression is
///   inside an aggregate, so it is legal over any column of the aggregation's
///   input, which is what makes the cross-filter case (brush one column, group
///   by another) expressible at all.
///
/// Non-additive aggregates (`avg`, `min`, `max`) or unrecognised expressions
/// are left untouched (`selected_part_aggregate` returns `None`, verified by
/// `non_additive_bar_aggregates_project_no_selected_column`) so a bar receives
/// no row count against an incompatible measure.
///
/// One query, not two: the total and the selected part come back in the same
/// grouped result.
///
/// Walks the row-preserving wrappers a lowerer puts above its aggregation
/// (`Order`, `Limit`, `Filter`) to reach it. A `Projection` that
/// passes its input's columns on (`*`), as a split bar's ranking does, is
/// walked through too; one that names its output columns is left as it is,
/// since it would project the added aggregate away.
fn project_selected_count(plan: QueryPlan, predicate: &Predicate) -> QueryPlan {
    match plan {
        QueryPlan::Order { input, keys } => QueryPlan::Order {
            input: Box::new(project_selected_count(*input, predicate)),
            keys,
        },
        QueryPlan::Limit {
            input,
            limit,
            offset,
        } => QueryPlan::Limit {
            input: Box::new(project_selected_count(*input, predicate)),
            limit,
            offset,
        },
        QueryPlan::Projection { input, columns }
            if columns.first().is_some_and(|c| c == "*") && plan_aggregates(&input) =>
        {
            QueryPlan::Projection {
                input: Box::new(project_selected_count(*input, predicate)),
                columns,
            }
        }
        QueryPlan::Filter {
            input,
            predicate: outer,
        } if plan_aggregates(&input) => QueryPlan::Filter {
            input: Box::new(project_selected_count(*input, predicate)),
            predicate: outer,
        },
        QueryPlan::Aggregation {
            input,
            group_by,
            mut aggregates,
        } => {
            if let Some(selected) = selected_part_aggregate(&aggregates, predicate) {
                aggregates.push(selected);
            }
            QueryPlan::Aggregation {
                input,
                group_by,
                aggregates,
            }
        }
        QueryPlan::AggregateScalar {
            input,
            mut aggregates,
        } => {
            if let Some(selected) = selected_part_aggregate(&aggregates, predicate) {
                aggregates.push(selected);
            }
            QueryPlan::AggregateScalar { input, aggregates }
        }
        other => other,
    }
}

/// Build the conditional selected-part aggregate matching the plan's primary
/// value aggregate, or `None` when the aggregate is non-additive.
///
/// * `COUNT(*)` emits `CAST(SUM(CAST((<pred>) AS INT)) AS DOUBLE) AS __bf_selected_count`.
/// * `COUNT(col)` emits `CAST(COUNT(col) FILTER (WHERE <pred>) AS DOUBLE) AS __bf_selected_count`.
/// * `sum(col)` emits `CAST(COALESCE(sum(col) FILTER (WHERE <pred>), 0) AS DOUBLE) AS __bf_selected_count`.
///   `COALESCE(..., 0)` matches `COUNT`'s zero for groups with no selected rows,
///   so an unselected group's label reads `0 / total` rather than dropping the
///   selected half.
/// * Any other aggregate (`avg`, `min`, `max`, or opaque `Raw`) returns `None`.
///
/// [`AggregateExpr::Raw`] rather than a typed call, deliberately: the
/// pre-aggregation layer treats `Raw` as opaque and bails to the direct query,
/// which is the right answer here. The predicate is rewritten on every gesture,
/// so a cube keyed on the plan that carried it would be stale the moment the
/// brush moved.
fn selected_part_aggregate(
    aggregates: &[AggregateExpr],
    predicate: &Predicate,
) -> Option<AggregateExpr> {
    match aggregates.first()? {
        AggregateExpr::Call(AggregateCall {
            func: AggregateFunction::Count,
            args,
            filter: None,
            ..
        }) if args.as_slice() == ["*"] => Some(AggregateExpr::Raw(format!(
            "CAST(SUM(CAST(({predicate}) AS INT)) AS DOUBLE) AS {SELECTED_COUNT_COLUMN}"
        ))),
        AggregateExpr::Call(AggregateCall {
            func: AggregateFunction::Count,
            args,
            filter: None,
            ..
        }) if args.len() == 1 => Some(AggregateExpr::Raw(format!(
            "CAST(COUNT({}) FILTER (WHERE {predicate}) AS DOUBLE) AS {SELECTED_COUNT_COLUMN}",
            args[0]
        ))),
        AggregateExpr::Call(AggregateCall {
            func: AggregateFunction::Sum,
            args,
            filter: None,
            ..
        }) if args.len() == 1 => {
            let col = &args[0];
            Some(AggregateExpr::Raw(format!(
                "CAST(COALESCE(sum({col}) FILTER (WHERE {predicate}), 0) AS DOUBLE) AS {SELECTED_COUNT_COLUMN}"
            )))
        }
        _ => None,
    }
}

/// **Whose contribution a step-rows query is allowed to drop.**
///
/// Under `select: crossfilter` every consumer of a selection drops the clause
/// its OWN plot published, so the brushed plot keeps drawing the whole table
/// while its siblings narrow. That is right for a mark — a plot that erased the
/// points the hand is still holding would fight the gesture — and wrong for
/// anything that is not a mark, because a surface that published no clause has
/// none to drop. There is therefore no one query that answers for both, and the
/// choice cannot be inferred from the mark index: it is a fact about the
/// **caller**, so this type makes every call site state it.
///
/// The variants exist because reading it off the mark is exactly what the rows
/// pane did wrong. It read mark 0 of a generated dashboard — the hero's ghost
/// layer, which carries no `filterBy:` at all — and would still have read 240
/// of 240 rows had it read the hero's subset layer instead, because a brush on
/// the map is the hero's own contribution and the hero drops it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowsAudience {
    /// A mark drawn on a plot. Crossfilter drops the clause that plot
    /// published — [`compile_selection`] is given the mark's own component
    /// path — so this is byte-identical to what
    /// [`emit_query`] compiles for the same mark, and
    /// the chart and a grid asking as `Plot` cannot resolve two WHERE clauses.
    Plot,
    /// A surface that draws no mark and publishes no clause: the grid pane, a
    /// status band's count, an export. [`compile_selection`] is given
    /// [`crate::lower::NO_SELF_EXCLUDE`], which matches no contributor path, so
    /// the query carries the selection's **value**: each contributor's
    /// predicate under the declared resolution.
    Reader,
}

impl RowsAudience {
    /// The `self_source` [`compile_selection`] is given for a mark at
    /// `mark_path`.
    fn self_source(self, mark_path: &str) -> &str {
        match self {
            Self::Plot => mark_path,
            Self::Reader => crate::lower::NO_SELF_EXCLUDE,
        }
    }
}

/// Emit the ROW-LEVEL query for a mark's step — every column of the step's
/// materialisation, under the *same* static `data.filter` and the *same* live
/// selection predicate the chart's [`emit_query`] applies to that mark.
///
/// This is the seam that makes a tabular ("grid") surface and a chart surface at
/// one step **unable to disagree about the PREDICATE when both ask as the same
/// [`RowsAudience`]**: both read from the identical source view, both compile
/// through the one `mark_filter_by_name` + `compile_selection` path below, and
/// both push the result into DuckDB rather than filtering a materialised result
/// client-side. The chart query then projects its channels (and may aggregate);
/// the grid query keeps `SELECT *`.
///
/// The audience is the term that used to be implied, and implying it is what
/// produced a grid pane listing 240 rows under a brush that selected 45. A mark
/// asks as [`RowsAudience::Plot`] and a surface that is not a mark asks as
/// [`RowsAudience::Reader`]; under `select: crossfilter` those are two different
/// WHERE clauses **on purpose**, and the enum's own doc says why.
///
/// It is **not** a claim that the two draw the same rows, and since sampling
/// landed it would be false as one. Above the renderer's drawable ceiling the
/// chart's plan carries an extra [`QueryPlan::Sample`] clause — a
/// `hash(row) % 2^k = 0` predicate on the row's own bytes — and says so in the
/// plot's ink. This function emits no such clause and is never given the sample
/// rate: **the grid is the unsampled view**, deliberately, because it is where
/// someone goes when they doubt the picture. One divergence, in one direction,
/// declared on the surface that has it.
///
/// Only marks with `data: { from: <source> }` have a materialisation to grid;
/// an inline-data or data-less mark returns [`EmitError::UnsupportedMark`].
///
/// # Errors
///
/// [`EmitError::InvariantViolation`] if `mark_index` is out of bounds, or
/// [`EmitError::UnsupportedMark`] for a mark without a `from`-source. A page of
/// rows alone ([`brightfield_spec::analysis::rows_page`]) has no mark, and its
/// rows are read at index 0.
pub fn emit_rows_query(
    spec: &Spec,
    mark_index: usize,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
    audience: RowsAudience,
) -> Result<EmittedQuery, EmitError> {
    let marks_with_paths = collect_marks_with_paths(spec);
    // A page of rows alone has no mark to read them at, and is read as though
    // its source were mark 0. No plot publishes into its selection, so
    // both audiences drop nothing.
    if let Some(page) = brightfield_spec::analysis::rows_page(spec).filter(|_| mark_index == 0) {
        let plan = QueryPlan::Source {
            table: page.source.to_string(),
        };
        return Ok(emit_rows_plan(
            spec,
            plan,
            page.filter_by,
            crate::lower::NO_SELF_EXCLUDE,
            param_values,
            selection_predicates,
        ));
    }
    let (mark, mark_path) =
        marks_with_paths
            .get(mark_index)
            .ok_or_else(|| EmitError::InvariantViolation {
                detail: format!(
                    "mark_index {} out of bounds (spec has {} marks)",
                    mark_index,
                    marks_with_paths.len()
                ),
            })?;

    // The grid reads the step's SOURCE view directly, so it needs a `from`
    // source. Inline / data-less marks have no materialisation to tabulate.
    let (source, extras) = match &mark.data {
        Some(brightfield_spec::ast::MarkData::From { source, extras, .. }) => (source, extras),
        _ => {
            return Err(EmitError::UnsupportedMark {
                kind: format!(
                    "{} (grid rows need data: {{ from: ... }})",
                    mark.kind.wire_name()
                ),
            })
        }
    };

    // SELECT * FROM <source>, plus the step's static `data.filter` — the row
    // shape of the materialisation before any channel projection or aggregation.
    let base = QueryPlan::Source {
        table: table_read(spec, source, param_values).to_string(),
    };
    let plan = crate::lower::apply_data_filter(extras, base);

    // What `audience` decides is the self-exclusion identity: a mark passes its
    // own component path and drops the clauses that spare it, a reader passes
    // the sentinel and drops nothing.
    Ok(emit_rows_plan(
        spec,
        plan,
        mark_filter_by_name(mark),
        audience.self_source(mark_path),
        param_values,
        selection_predicates,
    ))
}

/// The source [`emit_rows_query`] reads the rows at `mark_index` from: the
/// mark's own, or a page of rows alone's at index 0. `None` where that function
/// refuses the index. `params` holds the values a `from: $param` is read by,
/// and the file's own stand in for one it leaves out.
#[must_use]
pub fn rows_source<'a>(
    spec: &'a Spec,
    mark_index: usize,
    params: Option<&'a ParamValues>,
) -> Option<&'a str> {
    if let Some(page) = brightfield_spec::analysis::rows_page(spec).filter(|_| mark_index == 0) {
        return Some(page.source);
    }
    match collect_marks(spec).get(mark_index)?.data.as_ref()? {
        brightfield_spec::ast::MarkData::From { source, .. } => {
            Some(table_read(spec, source, params))
        }
        brightfield_spec::ast::MarkData::Inline(_) => None,
    }
}

/// The table a mark's `from` reads under `params`, or under the file's own
/// values for a parameter `params` leaves out.
fn table_read<'a>(spec: &'a Spec, from: &'a str, params: Option<&'a ParamValues>) -> &'a str {
    use brightfield_spec::ast::{declared_table, table_named, table_param};
    match table_param(from).filter(|name| params.is_some_and(|p| p.contains_key(*name))) {
        Some(_) => table_named(from, |name| params?.get(name)),
        None => declared_table(from, &spec.params),
    }
}

/// [`emit_rows_query`]'s SQL for the rows of `plan` under the selection
/// `filter_by` names: the same live selection filter and the same
/// `compile_selection` a chart's mark receives.
fn emit_rows_plan(
    spec: &Spec,
    mut plan: QueryPlan,
    filter_by: Option<&str>,
    self_source: &str,
    param_values: Option<&ParamValues>,
    selection_predicates: Option<&[SelectionPredicate]>,
) -> EmittedQuery {
    if let Some(selection_name) = filter_by {
        if let Some(sel_node) = selection_node(spec, selection_name) {
            let contributors: &[(String, Predicate)] = selection_predicates
                .and_then(|all| {
                    all.iter()
                        .find(|(n, _)| n == selection_name)
                        .map(|(_, c)| c.as_slice())
                })
                .unwrap_or(&[]);
            let predicate = compile_selection(&sel_node, self_source, contributors);
            if predicate != Predicate::True {
                plan = QueryPlan::Filter {
                    input: Box::new(plan),
                    predicate,
                };
            }
        }
    }

    let plan_hash = plan.hash_structural();
    let mut bindings: Vec<Binding> = Vec::new();
    let rendered = render_query(&plan, &mut bindings);
    let sql = match param_values {
        Some(params) => interpolate_params(&rendered, params),
        None => rendered,
    };

    EmittedQuery {
        sql,
        bindings,
        plan_hash,
    }
}

/// Substitute `$name` param placeholders in `sql` with escaped literals drawn
/// from `params` (Decision 1). Matching is identifier-boundary aware
/// (`$name` consumes a maximal `[A-Za-z0-9_]` run); a `$name` whose identifier
/// is absent from `params` is emitted verbatim, mirroring binding.rs's
/// Interpolated fallthrough.
///
/// Three forms are read, as [`brightfield_spec::transform`] writes them:
/// `$name` is the value as a literal, `$$name` the value as a quoted column
/// name, and `$#name` a pair of values as the bounds of a window frame.
///
/// A `$name` inside a quoted string, a quoted identifier or a comment is left
/// as it is, as the tokeniser that finds a spec's params leaves it: only code
/// is interpolated. A param with no value, or one whose value cannot take the
/// form asked for, keeps its placeholder, so the query fails naming it.
///
/// Values route through `spec_value_to_sql_literal` or `quoted_name`,
/// which escape them, so interpolation is injection-safe for typed
/// `SpecValue`s.
pub fn interpolate_params(sql: &str, params: &ParamValues) -> String {
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut at = 0;
    while at < bytes.len() {
        let skipped = match bytes[at] {
            quote @ (b'\'' | b'"') => Some(quoted_end(bytes, at, quote)),
            b'-' if bytes.get(at + 1) == Some(&b'-') => {
                Some(sql[at..].find('\n').map_or(sql.len(), |n| at + n))
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                Some(sql[at + 2..].find("*/").map_or(sql.len(), |n| at + n + 4))
            }
            _ => None,
        };
        if let Some(end) = skipped {
            out.push_str(&sql[at..end]);
            at = end;
            continue;
        }
        if bytes[at] != b'$' {
            let end = sql[at..]
                .char_indices()
                .nth(1)
                .map_or(sql.len(), |(n, _)| at + n);
            out.push_str(&sql[at..end]);
            at = end;
            continue;
        }
        let form = bytes.get(at + 1).copied();
        let start = at + 1 + usize::from(matches!(form, Some(b'$' | b'#')));
        let end = sql[start..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(sql.len(), |n| start + n);
        let written = params.get(&sql[start..end]).and_then(|value| match form {
            Some(b'$') => match value {
                SpecValue::String(name) => Some(quoted_name(name)),
                _ => None,
            },
            Some(b'#') => brightfield_spec::transform::frame_bounds_of(value)
                .map(|(from, to)| brightfield_spec::transform::frame_bounds_sql(&from, &to)),
            _ => Some(param_literal(value)),
        });
        match written {
            Some(value) => out.push_str(&value),
            None => out.push_str(&sql[at..end]),
        }
        at = end;
    }
    out
}

/// A param's value as a literal. A param written `{ date: '2013-05-13' }` holds
/// an instant, as it does in Mosaic, and not a struct with one field.
pub(crate) fn param_literal(value: &SpecValue) -> String {
    if let SpecValue::Object(map) = value {
        if let (1, Some(SpecValue::String(written))) = (map.len(), map.get("date")) {
            let kind = if written.len() > "2013-05-13".len() {
                "TIMESTAMP"
            } else {
                "DATE"
            };
            return format!("{kind} {}", sql_string_literal(written));
        }
    }
    spec_value_to_sql_literal(value)
}

/// The end of the quoted text that opens at `start`, one past its closing
/// quote. A doubled quote is part of the text.
fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut at = start + 1;
    while at < bytes.len() {
        if bytes[at] == quote {
            if bytes.get(at + 1) != Some(&quote) {
                return at + 1;
            }
            at += 1;
        }
        at += 1;
    }
    bytes.len()
}

/// The `by:` selection name of a mark's enclosing plot's `highlight` interactor,
/// for each mark in depth-first order (mirroring [`collect_marks`]). `None` when
/// the plot has no `highlight` interactor or its `by:` is not a lifted `Param`.
/// A mark inherits its innermost enclosing plot's highlight.
fn collect_mark_highlight_by(spec: &Spec) -> Vec<Option<String>> {
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_mark_highlight_by_in(root, None, &mut out);
    }
    out
}

fn collect_mark_highlight_by_in(
    component: &Component,
    current: Option<&str>,
    out: &mut Vec<Option<String>>,
) {
    match component {
        Component::Plot(plot) => {
            // A highlight interactor is scoped to its own plot; a mark takes its
            // INNERMOST enclosing plot's highlight (matching the analysis
            // subscriber registration), so a nested sub-plot without its own
            // highlight does not inherit an outer plot's.
            let by = plot_highlight_by_name(&plot.items);
            for item in &plot.items {
                collect_mark_highlight_by_in(item, by.as_deref(), out);
            }
        }
        Component::HConcat(concat) | Component::VConcat(concat) => {
            for item in &concat.items {
                collect_mark_highlight_by_in(item, current, out);
            }
        }
        Component::Mark(_) => out.push(current.map(str::to_string)),
        _ => {}
    }
}

/// The selection name a plot's `highlight` interactor consumes (`by: $sel`), if
/// present. Scans a plot's items for a `highlight` [`InteractorKind`] whose
/// `by:` lifted to a `Param` ref.
fn plot_highlight_by_name(items: &[Component]) -> Option<String> {
    for item in items {
        if let Component::Interactor(i) = item {
            if i.kind == InteractorKind::Highlight {
                if let Some(ValueOrParamRef::Param(pr)) = i.options.get("by") {
                    return Some(pr.0.clone());
                }
            }
        }
    }
    None
}

/// A `self_source` that matches no real contributor path, so
/// `compile_selection`'s crossfilter branch excludes NOTHING. Highlight passes
/// this (unlike filterBy) because "brush a region, grey the rest" must dim the
/// brushed plot's OWN rows too — a highlight-bound mark self-excluding its own
/// plot's contribution would leave the brushed plot un-dimmed (FIX B).
///
/// The sentinel itself is [`crate::lower::NO_SELF_EXCLUDE`], shared rather than
/// re-spelled: two independently declared "can never collide" strings are two
/// things that have to go on not colliding.
const HIGHLIGHT_NO_SELF_EXCLUDE: &str = crate::lower::NO_SELF_EXCLUDE;

/// **How the selection `name` combines its clauses**: its `params:` declaration,
/// or `intersect` where the file never declares it, which is what Mosaic makes
/// of a name it first meets in an `as:` or a `filterBy:`. `None` for a declared
/// value, which is not a selection.
///
/// Every surface that resolves a selection asks here, so a chart's query, its
/// rows, its highlight, its pre-aggregation and the readout of what a brush
/// holds cannot disagree about an undeclared one.
#[must_use]
pub fn selection_node<'a>(spec: &'a Spec, name: &str) -> Option<Cow<'a, SelectionNode>> {
    match spec.params.get(name) {
        Some(ParamNode::Selection(node)) => Some(Cow::Borrowed(node)),
        Some(ParamNode::Value(_)) => None,
        None => Some(Cow::Owned(SelectionNode {
            select: SelectionResolution::Intersect,
            status: ImplStatus::Implemented,
            options: IndexMap::new(),
        })),
    }
}

/// Whether a plan AGGREGATES in SQL anywhere in its tree — a GROUP BY or scalar
/// aggregate restricts the output columns, so appending `(<pred>) AS
/// __bf_selected` over it could reference a column the aggregate dropped and
/// SQL-error. Highlight skips the membership projection for such a plan (the
/// runtime guard; analysis also warns `HighlightOnAggregate`). A
/// row-level plan (Source / Filter / Projection over a source) exposes every
/// source column, so the projection is always safe there.
fn plan_aggregates(plan: &QueryPlan) -> bool {
    match plan {
        QueryPlan::Aggregation { .. }
        | QueryPlan::AggregateScalar { .. }
        | QueryPlan::PixelGrid { .. }
        | QueryPlan::AttachShapes { .. } => true,
        QueryPlan::Filter { input, .. }
        | QueryPlan::Projection { input, .. }
        | QueryPlan::Compute { input, .. }
        | QueryPlan::Bin { input, .. }
        | QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. }
        | QueryPlan::RankBands { input, .. }
        | QueryPlan::Sample { input, .. } => plan_aggregates(input),
        QueryPlan::Source { .. } | QueryPlan::Singleton { .. } | QueryPlan::InlineRows { .. } => {
            false
        }
    }
}

/// Whether `plan` returns its source's rows one for one: no `GROUP BY`, no
/// scalar aggregate and no bin anywhere in its tree, over a named source. A
/// filter, an order, a limit or a sample keeps fewer rows or reorders them, and
/// each row it keeps is still a row of the source.
///
/// A count taken over such a plan's batch is a count of rows, and over any
/// other plan it is a count of groups, bins or summary rows. The renderer's
/// count of the rows past a fixed axis end asks this, so the question of which
/// marks draw rows is answered by the plan the emitter ran rather than by a
/// second reading of the spec.
#[must_use]
pub fn plan_returns_rows(plan: &QueryPlan) -> bool {
    match plan {
        QueryPlan::Aggregation { .. }
        | QueryPlan::AggregateScalar { .. }
        | QueryPlan::Bin { .. }
        | QueryPlan::Singleton { .. }
        | QueryPlan::PixelGrid { .. }
        | QueryPlan::InlineRows { .. }
        | QueryPlan::AttachShapes { .. } => false,
        QueryPlan::Filter { input, .. }
        | QueryPlan::Projection { input, .. }
        | QueryPlan::Compute { input, .. }
        | QueryPlan::Order { input, .. }
        | QueryPlan::Limit { input, .. }
        | QueryPlan::RankBands { input, .. }
        | QueryPlan::Sample { input, .. } => plan_returns_rows(input),
        QueryPlan::Source { .. } => true,
    }
}

/// Extract the selection name that this mark's `data.filter_by` references,
/// if any. Returns `None` for marks without `filter_by` or with inline data.
fn mark_filter_by_name(mark: &Mark) -> Option<&str> {
    match &mark.data {
        Some(brightfield_spec::ast::MarkData::From {
            filter_by: Some(pr),
            ..
        }) => Some(pr.0.as_str()),
        _ => None,
    }
}

/// `spec` with the `filterBy` of the mark at `index` taken off, so the mark
/// reads its whole source whatever the selection holds. `None` for a mark that
/// names no selection.
///
/// The name is removed, rather than the selection's clauses, so the answer does
/// not depend on what a selection with no clause lets through.
#[must_use]
pub fn without_filter_by(spec: &Spec, index: usize) -> Option<Spec> {
    mark_filter_by_name(collect_marks(spec).get(index)?)?;
    let mut spec = spec.clone();
    let mut left = index;
    let mark = nth_mark_mut(spec.root.as_mut()?, &mut left)?;
    if let Some(brightfield_spec::ast::MarkData::From { filter_by, .. }) = &mut mark.data {
        *filter_by = None;
    }
    Some(spec)
}

/// The mark `left` places on from here, in [`collect_marks`]' order.
fn nth_mark_mut<'a>(component: &'a mut Component, left: &mut usize) -> Option<&'a mut Mark> {
    let items = match component {
        Component::Mark(mark) if *left == 0 => return Some(mark),
        Component::Mark(_) => {
            *left -= 1;
            return None;
        }
        Component::Plot(plot) => &mut plot.items,
        Component::HConcat(concat) | Component::VConcat(concat) => &mut concat.items,
        _ => return None,
    };
    items.iter_mut().find_map(|item| nth_mark_mut(item, left))
}

/// Emit queries for all marks in the spec.
///
/// Returns one `Result` per mark. Unimplemented marks return
/// `Err(EmitError::UnsupportedMark)`.
pub fn emit_all_queries(
    spec: &Spec,
    param_values: Option<&ParamValues>,
) -> Vec<Result<EmittedQuery, EmitError>> {
    let marks = collect_marks(spec);
    (0..marks.len())
        .map(|i| emit_query(spec, i, param_values, None))
        .collect()
}

#[cfg(test)]
mod query_tests {
    use super::*;
    use brightfield_spec::{parse_spec, Format};

    /// A geo layer whose table takes its shapes through a key: a selection
    /// narrows the rows inside the grouping, under the join, so every shape is
    /// still drawn and only the values move. The plan aggregates, so it is
    /// neither sampled nor counted as rows.
    #[test]
    fn geo_with_a_key_takes_a_selection_inside_the_grouping() {
        use crate::lower::{GeoLowerer, GeometryKey, MarkLower};
        let src = "data:\n  t: [{ iso_a3: FRA, geom: x }]\nplot:\n  - mark: geo\n    data: { from: t }\n    fill: { count: }\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let marks = collect_marks_with_paths(&spec);
        let mut keys = IndexMap::new();
        keys.insert(
            "t".to_string(),
            GeometryKey {
                key: "iso_a3".to_string(),
                shapes: "countries".to_string(),
                shapes_key: "iso_a3".to_string(),
            },
        );
        let ctx = LowerCtx {
            data_sources: &spec.data,
            params: &spec.params,
            plot_px: None,
            scales: brightfield_spec::layout::PlotCurves::default(),
            domains: brightfield_spec::layout::DomainReadings::default(),
            stack_offset: brightfield_spec::layout::StackOffset::default(),
            axis_ends: Default::default(),
            facets: brightfield_spec::layout::MarkFacets::default(),
            geometry_keys: &keys,
            dates: &std::collections::BTreeSet::new(),
            zoned: &std::collections::BTreeSet::new(),
        };
        let plan = GeoLowerer.lower(marks[0].0, &ctx).expect("lowers");
        assert!(plan_aggregates(&plan));
        assert!(!plan_returns_rows(&plan));
        let filtered = apply_selection_filter(plan, Predicate::Expr("\"region\" = 'EU'".into()));
        let sql = crate::render::render_query(&filtered, &mut Vec::new());
        assert_eq!(
            sql,
            "SELECT * FROM (SELECT s.\"geom\", s.\"iso_a3\", s.\"name\", a.__bf_count \
             FROM \"countries\" AS s LEFT JOIN \
             (SELECT \"iso_a3\", CAST(COUNT(*) AS DOUBLE) AS __bf_count \
             FROM (SELECT * FROM (SELECT * FROM \"t\") AS _f WHERE \"region\" = 'EU') AS _a GROUP BY 1) AS a \
             ON s.\"iso_a3\" = a.\"iso_a3\") AS _o ORDER BY \"iso_a3\" ASC"
        );
    }

    // -----------------------------------------------------------------------
    // Param-effect routing — interpolation + plan_hash fold
    // -----------------------------------------------------------------------

    /// a `$param` placeholder is substituted with its concrete value.
    #[test]
    fn interpolate_scalar_param() {
        let mut params = ParamValues::new();
        params.insert("k".to_string(), SpecValue::Integer(20));
        let sql = interpolate_params("SELECT * FROM t WHERE x > $k", &params);
        assert_eq!(sql, "SELECT * FROM t WHERE x > 20");
    }

    /// a `$name` not in param_values is left intact (no partial
    /// interpolation), and identifier boundaries are respected — `$k` must not
    /// consume `$k2`.
    #[test]
    fn interpolate_unknown_and_boundaries() {
        let mut params = ParamValues::new();
        params.insert("k".to_string(), SpecValue::Integer(1));
        let sql = interpolate_params("$k2 + $k + $unknown", &params);
        assert_eq!(
            sql, "$k2 + 1 + $unknown",
            "only the exact known $k is inlined"
        );
    }

    /// a string-valued param is emitted quoted and escaped
    /// (single-quote doubling) — never raw — so interpolation is injection-safe.
    #[test]
    fn interpolation_escapes_string_param() {
        let mut params = ParamValues::new();
        params.insert("s".to_string(), SpecValue::String("O'Brien".to_string()));
        let sql = interpolate_params("WHERE name = $s", &params);
        assert_eq!(sql, "WHERE name = 'O''Brien'");
        assert!(!sql.contains("$s"), "raw placeholder must be gone");
    }

    /// pefr review regression: interpolation is string-literal aware —
    /// a `$name`-looking substring inside a single-quoted SQL string literal (e.g.
    /// a `data.filter` value) is left untouched, while a real placeholder in SQL
    /// code is still substituted. Doubled quotes (`''`) inside the literal do not
    /// prematurely close it.
    #[test]
    fn pefr_interpolation_skips_string_literals() {
        let mut params = ParamValues::new();
        params.insert("k".to_string(), SpecValue::Integer(99));
        let sql = interpolate_params("WHERE label = 'cost is $k' AND v > $k", &params);
        assert_eq!(
            sql, "WHERE label = 'cost is $k' AND v > 99",
            "the quoted $k stays literal; only the code-position $k is inlined"
        );
        // An escaped quote inside the literal must not end the string early.
        let sql2 = interpolate_params("WHERE a = 'x''$k y' AND b > $k", &params);
        assert_eq!(sql2, "WHERE a = 'x''$k y' AND b > 99");
    }

    /// a bare `$param` positional channel is projected into the
    /// SELECT as `$param AS "<param>"`, and interpolation yields `<value> AS
    /// "<param>"` — the channel reaches the query rather than being dropped.
    #[test]
    fn param_channel_projected() {
        let src = "params:\n  k: 3\ndata:\n  t: [{ x: 1 }, { x: 2 }]\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: $k\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let mut params = ParamValues::new();
        params.insert("k".to_string(), SpecValue::Integer(20));
        let emitted = emit_query(&spec, 0, Some(&params), None).unwrap();
        assert!(
            emitted.sql.contains("AS \"k\""),
            "param channel must be projected with the param-named alias: {}",
            emitted.sql
        );
        assert!(
            emitted.sql.contains("20"),
            "param value must be interpolated into the projection: {}",
            emitted.sql
        );
        assert!(
            !emitted.sql.contains("$k"),
            "no raw placeholder should survive: {}",
            emitted.sql
        );
    }

    /// a `data.filter` expression lowers into a WHERE clause and
    /// its `$param` is interpolated (Decision 2).
    #[test]
    fn data_filter_lowers_to_where() {
        let src = "params:\n  k: 0\ndata:\n  t: [{ x: 1 }, { x: 5 }]\nplot:\n  - mark: dot\n    data: { from: t, filter: \"x > $k\" }\n    x: x\n    y: x\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let mut params = ParamValues::new();
        params.insert("k".to_string(), SpecValue::Integer(2));
        let emitted = emit_query(&spec, 0, Some(&params), None).unwrap();
        assert!(
            emitted.sql.to_uppercase().contains("WHERE"),
            "data.filter must lower to a WHERE: {}",
            emitted.sql
        );
        assert!(
            emitted.sql.contains("x > 2"),
            "the filter param must be interpolated: {}",
            emitted.sql
        );
    }

    /// A selection filter on an AGGREGATING mark (density) lands INSIDE the
    /// aggregation — filtering the base rows that get aggregated — never
    /// outside it (where the brushed column is not among the output columns
    /// and the filter would either error or filter bins instead of rows).
    /// This is the placement the pre-aggregation cube rewrite reproduces, so
    /// direct and cube-served queries cannot disagree.
    #[test]
    fn selection_filter_on_aggregate_mark_filters_base_rows() {
        let src = "params:\n  brush:\n    select: intersect\ndata:\n  t: [{ x: 1, y: 9 }, { x: 2, y: 1 }]\nplot:\n  - mark: densityY\n    data: { from: t, filterBy: $brush }\n    x: x\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let selections: Vec<SelectionPredicate> = vec![(
            "brush".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::Expr("\"y\" <= 5".to_string()),
            )],
        )];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).unwrap();
        let sql = &emitted.sql;
        let group_pos = sql.find("GROUP BY").expect("density aggregates");
        let pred_pos = sql.find("\"y\" <= 5").expect("selection predicate present");
        assert!(
            pred_pos < group_pos,
            "the selection WHERE must sit inside (before) the aggregation, got: {sql}"
        );
        // Still parseable SQL.
        crate::conform::parse_and_normalise(sql).expect("valid SQL");
    }

    /// The same selection on a ROW-LEVEL mark (dot) keeps the historical
    /// outer-wrap placement, byte-identical.
    #[test]
    fn selection_filter_on_row_mark_wraps_outside_unchanged() {
        let src = "params:\n  brush:\n    select: intersect\ndata:\n  t: [{ x: 1, y: 9 }]\nplot:\n  - mark: dot\n    data: { from: t, filterBy: $brush }\n    x: x\n    y: y\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let selections: Vec<SelectionPredicate> = vec![(
            "brush".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::Expr("\"y\" <= 5".to_string()),
            )],
        )];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).unwrap();
        assert_eq!(
            emitted.sql, "SELECT * FROM (SELECT * FROM \"t\") AS _f WHERE (\"y\" <= 5)",
            "row-level placement is unchanged"
        );
    }

    /// `lower_mark_plan` returns the pure pre-selection plan (identical to
    /// what `emit_query` starts from) plus the mark's component path, and
    /// `mark_selection_name` resolves the mark's filterBy binding.
    #[test]
    fn lower_mark_plan_and_selection_name_expose_the_preagg_seam() {
        let src = "params:\n  brush:\n    select: intersect\ndata:\n  t: [{ x: 1 }]\nplot:\n  - mark: densityY\n    data: { from: t, filterBy: $brush }\n    x: x\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let (plan, path) = lower_mark_plan(&spec, 0).expect("lowers");
        assert!(
            matches!(plan, QueryPlan::Order { .. }),
            "density lowers to Order(Aggregation(..)) with no selection filter"
        );
        assert_eq!(path, "root/plot[0]/mark[densityY]");
        let (name, sel_path) = mark_selection_name(&spec, 0).expect("filterBy resolves");
        assert_eq!(name, "brush");
        assert_eq!(sel_path, path);
        assert!(
            mark_selection_name(&spec, 9).is_none(),
            "out of bounds → None"
        );
    }

    /// pefr review regression (#4): a filter with NO `$param` parses to
    /// a plain String and must still lower to a WHERE with the raw predicate —
    /// never quoted into a constant string (which would silently pass every row).
    #[test]
    fn pefr_param_free_filter_lowers_to_where() {
        let src = "data:\n  t: [{ x: 1 }, { x: 5 }]\nplot:\n  - mark: dot\n    data: { from: t, filter: \"x > 2\" }\n    x: x\n    y: x\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let emitted = emit_query(&spec, 0, None, None).unwrap();
        assert!(
            emitted.sql.to_uppercase().contains("WHERE"),
            "a param-free filter must lower to a WHERE: {}",
            emitted.sql
        );
        assert!(
            emitted.sql.contains("x > 2") && !emitted.sql.contains("'x > 2'"),
            "the filter must appear as raw predicate text, not a quoted constant: {}",
            emitted.sql
        );
    }

    /// plan_hash is STRUCTURAL — a param that does NOT appear in a
    /// mark's SQL (the SQL-invariant / pure tier) yields an identical plan_hash
    /// across values, so nothing perturbs the plan record. This is the property
    /// relies on for selection params (which route through concrete
    /// predicates carrying no `$name`).
    #[test]
    fn sql_invariant_param_keeps_plan_hash() {
        let src = "params:\n  k: 1\ndata:\n  t: [{ x: 1 }]\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: x\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let mut p1 = ParamValues::new();
        p1.insert("k".to_string(), SpecValue::Integer(1));
        let mut p2 = ParamValues::new();
        p2.insert("k".to_string(), SpecValue::Integer(999));
        let h1 = emit_query(&spec, 0, Some(&p1), None).unwrap().plan_hash;
        let h2 = emit_query(&spec, 0, Some(&p2), None).unwrap().plan_hash;
        assert_eq!(
            h1, h2,
            "a param absent from the mark's SQL must not perturb plan_hash"
        );
    }

    /// Refined: a channel-param value change is reflected in the
    /// concrete emitted SQL (the data-shape effect), while plan_hash stays
    /// STRUCTURAL. execute_emitted runs this concrete SQL directly and dedups on
    /// the literal string via the LRU sql_cache, so the value need not enter the
    /// hash — the earlier value-fold was removed as redundant + unbounded.
    #[test]
    fn emit_channel_param_changes_sql_not_structural_hash() {
        let src = "params:\n  k: 3\ndata:\n  t: [{ x: 1 }]\nplot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: $k\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let mut p3 = ParamValues::new();
        p3.insert("k".to_string(), SpecValue::Integer(3));
        let mut p20 = ParamValues::new();
        p20.insert("k".to_string(), SpecValue::Integer(20));
        let e3 = emit_query(&spec, 0, Some(&p3), None).unwrap();
        let e20 = emit_query(&spec, 0, Some(&p20), None).unwrap();
        assert_ne!(
            e3.sql, e20.sql,
            "the concrete emitted SQL must reflect the channel-param value"
        );
        assert_eq!(
            e3.plan_hash, e20.plan_hash,
            "plan_hash is structural — unchanged by a param value"
        );
    }

    #[test]
    fn emit_query_unsupported_mark() {
        // Use a mark kind that has no lowerer (rule is the unimplemented
        // stand-in now that geo is wired — the placeholder swap dance).
        let src = "plot:\n  - mark: rule\n    data: { from: flights }\ndata:\n  flights: { file: flights.parquet }\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let result = emit_query(&spec, 0, None, None);
        assert!(result.is_err());
        match result.unwrap_err() {
            EmitError::UnsupportedMark { kind } => assert_eq!(kind, "rule"),
            other => panic!("expected UnsupportedMark, got {other:?}"),
        }
    }

    #[test]
    fn emit_query_succeeds_for_from_data() {
        // SimpleLowerer handles line marks with data.from
        let src = "plot:\n  - mark: line\n    data: { from: flights }\ndata:\n  flights: { file: flights.parquet }\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let result = emit_query(&spec, 0, None, None);
        assert!(result.is_ok(), "SimpleLowerer should handle line+data.from");
        let emitted = result.unwrap();
        assert!(
            emitted.sql.contains("flights"),
            "emitted SQL should reference the source table"
        );
    }

    #[test]
    fn emit_query_out_of_bounds() {
        let src = "plot:\n  - mark: dot\n    data: { from: t }\ndata:\n  t: { file: t.parquet }\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let result = emit_query(&spec, 99, None, None);
        assert!(matches!(result, Err(EmitError::InvariantViolation { .. })));
    }

    #[test]
    fn emit_rows_query_shares_predicate_with_chart() {
        // A dot mark that filters by a selection. The chart query projects its
        // channels; the grid (rows) query keeps SELECT *. Both must push the
        // SAME selection predicate into the SQL WHERE — that is the "grid and
        // chart cannot disagree" seam.
        let src = r#"
params:
  brush:
    select: intersect
data:
  t: { file: t.parquet }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;

        // A distinctive predicate contributed from a DIFFERENT plot node so
        // self-exclusion does not drop it.
        let pred_text = "x > 42".to_string();
        let selections: Vec<SelectionPredicate> = vec![(
            "brush".to_string(),
            vec![(
                "root/plot[99]".to_string(),
                Predicate::Expr(pred_text.clone()),
            )],
        )];

        let chart = emit_query(&spec, 0, None, Some(&selections)).expect("chart emit");
        let rows = emit_rows_query(&spec, 0, None, Some(&selections), RowsAudience::Plot)
            .expect("rows emit");

        // Both surfaces carry the identical predicate — pushed into DuckDB.
        assert!(
            chart.sql.contains(&pred_text),
            "chart SQL must push the predicate: {}",
            chart.sql
        );
        assert!(
            rows.sql.contains(&pred_text),
            "grid SQL must push the same predicate: {}",
            rows.sql
        );
        // The grid keeps every column; the chart projected x/y channels.
        assert!(
            rows.sql.contains("SELECT *"),
            "grid rows query is row-level SELECT *: {}",
            rows.sql
        );
        assert!(
            rows.sql.contains("\"t\"") || rows.sql.contains(" t "),
            "grid rows query reads the same source view: {}",
            rows.sql
        );
    }

    #[test]
    fn emit_rows_query_rejects_inline_mark() {
        // Inline data has no materialisation view to tabulate.
        let src = "plot:\n  - mark: dot\n    data:\n      - { x: 1, y: 2 }\n    x: x\n    y: y\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let result = emit_rows_query(&spec, 0, None, None, RowsAudience::Plot);
        assert!(matches!(result, Err(EmitError::UnsupportedMark { .. })));
    }

    #[test]
    fn emit_all_queries_returns_per_mark_results() {
        let src = "plot:\n  - mark: line\n    data: { from: t }\n  - mark: dot\n    data: { from: t }\ndata:\n  t: { file: t.parquet }\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let results = emit_all_queries(&spec, None);
        assert_eq!(results.len(), 2, "should have one result per mark");
        // SimpleLowerer handles both line and dot with data.from
        for result in &results {
            assert!(
                result.is_ok(),
                "line and dot with data.from should succeed via SimpleLowerer"
            );
        }
    }

    #[test]
    fn emit_query_no_marks_spec() {
        // A spec with no marks — just data
        let src = "data:\n  t: { file: t.parquet }\n";
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let result = emit_query(&spec, 0, None, None);
        assert!(matches!(result, Err(EmitError::InvariantViolation { .. })));
    }

    // ----- Conformance snapshots for statistical marks -----
    //
    // Snapshots capture the emitted SQL string only. They do NOT capture
    // the rendered Vello scene — that's a future-card concern (cross-platform
    // float reproducibility around the Gaussian kernel will need tolerance
    // comparison if we ever snapshot rendered pixels).

    #[test]
    fn density1d_x_snapshot() {
        let src = r#"
data:
  athletes: { file: athletes.parquet }
plot:
  - mark: densityY
    data: { from: athletes }
    x: weight
"#;
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let emitted = emit_query(&spec, 0, None, None).expect("emit");
        // Stable shape: filter NULLs, group by an equiwidth bucket centre
        // aliased to the channel column, count. (Portable `floor(...)` binning,
        // not width_bucket — follow-up #4.)
        assert!(emitted.sql.contains("floor"));
        assert!(emitted.sql.contains("\"weight\""));
        assert!(emitted.sql.contains("AS \"weight\""));
        // Bucket CENTRE, not index: `0.5` offset + `least` top-bucket clamp.
        assert!(emitted.sql.contains("0.5"));
        assert!(emitted.sql.contains("least"));
        assert!(emitted.sql.contains("COUNT(*)"));
        assert!(emitted.sql.contains("IS NOT NULL"));
        assert!(emitted.sql.contains("GROUP BY 1"));
        // Deterministic row order — GROUP BY output order is unspecified, and
        // draw order must not jitter between renders.
        assert!(emitted.sql.contains("ORDER BY \"weight\" ASC"));
    }

    #[test]
    fn density2d_snapshot() {
        let src = r#"
data:
  athletes: { file: athletes.parquet }
plot:
  - mark: density
    data: { from: athletes }
    x: weight
    y: height
    thresholds: 16
"#;
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let emitted = emit_query(&spec, 0, None, None).expect("emit");
        assert!(emitted.sql.contains("AS \"weight\""));
        assert!(emitted.sql.contains("AS \"height\""));
        assert!(emitted.sql.contains("\"weight\""));
        assert!(emitted.sql.contains("\"height\""));
        // Bucket CENTRES, not indices.
        assert!(emitted.sql.contains("0.5"));
        assert!(emitted.sql.contains("16"));
        assert!(emitted.sql.contains("GROUP BY 1, 2"));
        // Deterministic row order: x centre, then y centre.
        assert!(emitted
            .sql
            .contains("ORDER BY \"weight\" ASC, \"height\" ASC"));
    }

    #[test]
    fn linear_regression_snapshot() {
        let src = r#"
data:
  athletes: { file: athletes.parquet }
plot:
  - mark: regressionY
    data: { from: athletes }
    x: weight
    y: height
"#;
        let spec = parse_spec(src, Format::Yaml).unwrap().spec;
        let emitted = emit_query(&spec, 0, None, None).expect("emit");
        // Aggregate-scalar shape: SELECT regr_* FROM (...) AS _as
        assert!(emitted.sql.contains("regr_slope"));
        assert!(emitted.sql.contains("regr_intercept"));
        assert!(emitted.sql.contains("regr_count"));
        assert!(emitted.sql.contains("regr_avgx"));
        assert!(emitted.sql.contains("regr_sxx"));
        assert!(emitted.sql.contains("regr_sxy"));
        assert!(emitted.sql.contains("regr_syy"));
        // Data extents the renderer builds its x/y scales from.
        assert!(emitted.sql.contains("AS x_min"));
        assert!(emitted.sql.contains("AS x_max"));
        assert!(emitted.sql.contains("AS y_min"));
        assert!(emitted.sql.contains("AS y_max"));
        assert!(!emitted.sql.contains("GROUP BY"));
    }

    // -----------------------------------------------------------------------
    // Highlight membership projection
    // -----------------------------------------------------------------------

    const HIGHLIGHT_SPEC: &str = r#"
params:
  brush: { select: single }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: intervalXY
    as: $brush
  - select: highlight
    by: $brush
"#;

    /// a highlight-bound mark with an ACTIVE selection projects
    /// `(<pred>) AS __bf_selected` — and does NOT wrap the plan in a WHERE, so
    /// the mark keeps its full batch and dims (highlight-not-filter).
    #[test]
    fn highlight_projects_membership_column() {
        let spec = parse_spec(HIGHLIGHT_SPEC, Format::Yaml).unwrap().spec;
        let selections = vec![(
            "brush".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::Expr("a > 1".to_string()),
            )],
        )];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
        assert!(
            emitted.sql.contains(SELECTED_COLUMN),
            "membership projection present: {}",
            emitted.sql
        );
        assert!(emitted.sql.contains("a > 1"), "the predicate is projected");
        assert!(
            !emitted.sql.to_uppercase().contains("WHERE"),
            "highlight must not filter rows: {}",
            emitted.sql
        );
    }

    /// A mark that draws no rows has none to be in the selection, and its query
    /// has no column for the predicate to name.
    #[test]
    fn a_highlight_leaves_a_mark_that_reads_no_table_alone() {
        for mark in ["sphere", "graticule", "hexgrid"] {
            let text = format!(
                "params:\n  brush: {{ select: single }}\nplot:\n- {{ mark: {mark} }}\n\
                 - {{ mark: dot, data: {{ from: t }}, x: a, y: b }}\n\
                 - {{ select: highlight, by: $brush }}\n"
            );
            let spec = parse_spec(&text, Format::Yaml).unwrap().spec;
            let selections = vec![(
                "brush".to_string(),
                vec![(
                    "root/other".to_string(),
                    Predicate::Expr("a > 1".to_string()),
                )],
            )];
            let sql = |index| {
                emit_query(&spec, index, None, Some(&selections))
                    .expect("emit")
                    .sql
            };
            assert!(!sql(0).contains("a > 1"), "{mark}: {}", sql(0));
            assert!(sql(1).contains("a > 1"), "the dot is still dimmed");
        }
    }

    /// with NO live selection a highlight plot's mark emits SQL
    /// byte-identical to the same plot without any highlight interactor — the
    /// at-rest look, so example PNGs don't move.
    #[test]
    fn empty_selection_no_projection() {
        let spec = parse_spec(HIGHLIGHT_SPEC, Format::Yaml).unwrap().spec;
        let at_rest = emit_query(&spec, 0, None, None).expect("emit");
        assert!(
            !at_rest.sql.contains(SELECTED_COLUMN),
            "empty selection projects nothing: {}",
            at_rest.sql
        );
        // Same spec sans the highlight interactor emits the identical SQL.
        let plain_yaml = r#"
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
"#;
        let plain = parse_spec(plain_yaml, Format::Yaml).unwrap().spec;
        let plain_sql = emit_query(&plain, 0, None, None).expect("emit").sql;
        assert_eq!(
            at_rest.sql, plain_sql,
            "at rest, highlight is invisible in the SQL"
        );
    }

    /// a mark that is BOTH `filterBy` one selection and `highlight` on
    /// another resolves per its explicit bindings — a WHERE for the filter AND a
    /// `__bf_selected` projection for the highlight, composed.
    #[test]
    fn filter_and_highlight_compose() {
        let yaml = r#"
params:
  click: { select: single }
  range: { select: single }
plot:
  - mark: dot
    data: { from: t, filterBy: $click }
    x: a
    y: b
  - select: highlight
    by: $range
"#;
        let spec = parse_spec(yaml, Format::Yaml).unwrap().spec;
        let selections = vec![
            (
                "click".to_string(),
                vec![("root/c".to_string(), Predicate::Expr("a = 1".to_string()))],
            ),
            (
                "range".to_string(),
                vec![("root/r".to_string(), Predicate::Expr("b > 2".to_string()))],
            ),
        ];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
        assert!(
            emitted.sql.to_uppercase().contains("WHERE"),
            "filter applied: {}",
            emitted.sql
        );
        assert!(emitted.sql.contains("a = 1"), "filter predicate");
        assert!(
            emitted.sql.contains(SELECTED_COLUMN),
            "highlight projection: {}",
            emitted.sql
        );
        assert!(emitted.sql.contains("b > 2"), "highlight predicate");
    }

    /// an aggregate mark (heatmap) is guarded — no membership
    /// projection is appended even with an active selection, so the query can't
    /// A plan returns rows when it neither aggregates nor bins: a dot over
    /// columns does, and a binned rectY, a heatmap and a density do not. A
    /// sample and a filter keep the answer.
    #[test]
    fn plan_returns_rows_only_for_a_plan_that_neither_aggregates_nor_bins() {
        let plan = |marks: &str| {
            let yaml = format!("plot:\n{marks}");
            let spec = parse_spec(&yaml, Format::Yaml).unwrap().spec;
            plan_for_mark(&spec, 0, None, None, None).expect("plan")
        };
        let dot = plan("  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n");
        assert!(plan_returns_rows(&dot), "a dot over columns: {dot:?}");
        let sampled = QueryPlan::Sample {
            input: Box::new(dot.clone()),
            modulus: 4,
            whole: None,
        };
        assert!(
            plan_returns_rows(&sampled),
            "a sampled dot still returns rows"
        );
        let filtered =
            plan("  - mark: dot\n    data: { from: t, filter: \"a > 1\" }\n    x: a\n    y: b\n");
        assert!(plan_returns_rows(&filtered), "a filtered dot: {filtered:?}");
        for (what, marks) in [
            (
                "a binned rectY",
                "  - mark: rectY\n    data: { from: t }\n    x: { bin: a }\n    y: { count: null }\n",
            ),
            (
                "a heatmap",
                "  - mark: heatmap\n    data: { from: t }\n    x: a\n    y: b\n",
            ),
            (
                "a densityY",
                "  - mark: densityY\n    data: { from: t }\n    x: a\n",
            ),
        ] {
            let p = plan(marks);
            assert!(!plan_returns_rows(&p), "{what} returns rows: {p:?}");
        }
    }

    #[test]
    fn row_picking_select_mark_is_not_sampled() {
        let rate = SampleRate::from_exponent(3).expect("valid rate");
        let literal_spec = parse_spec(
            "plot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n    select: last\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let literal_plan = plan_for_mark(&literal_spec, 0, None, None, Some(rate)).expect("plan");
        assert!(
            !matches!(literal_plan, QueryPlan::Sample { .. }),
            "mark with `select: last` must not be sampled: {literal_plan:?}"
        );

        let param_spec = parse_spec(
            "params: { pick: last }\nplot:\n  - mark: text\n    data: { from: t }\n    x: a\n    y: b\n    text: lbl\n    select: $pick\n",
            Format::Yaml,
        )
        .expect("parses")
        .spec;
        let mut active = ParamValues::new();
        active.insert("pick".to_string(), SpecValue::String("last".to_string()));
        let unsampled_plan =
            plan_for_mark(&param_spec, 0, Some(&active), None, Some(rate)).expect("plan");
        assert!(
            !matches!(unsampled_plan, QueryPlan::Sample { .. }),
            "mark with param-bound `select: last` must not be sampled: {unsampled_plan:?}"
        );

        let mut cleared = ParamValues::new();
        cleared.insert("pick".to_string(), SpecValue::Null);
        let sampled_plan =
            plan_for_mark(&param_spec, 0, Some(&cleared), None, Some(rate)).expect("plan");
        assert!(
            matches!(sampled_plan, QueryPlan::Sample { .. }),
            "mark with cleared `select: $pick` resumes sampling: {sampled_plan:?}"
        );
    }

    /// A summary on any mark that draws one is one row a group, `count` of a
    /// column leaves out its empty values, and the plain axis passes through.
    #[test]
    fn a_summary_groups_a_dot_a_line_and_an_area_as_it_groups_a_bar() {
        for kind in ["barY", "dot", "line", "lineY", "areaY"] {
            let plan = |y: &str| {
                let yaml = format!(
                    "plot:\n  - mark: {kind}\n    data: {{ from: t }}\n    x: weather\n    y: {y}\n"
                );
                let spec = parse_spec(&yaml, Format::Yaml).unwrap().spec;
                plan_for_mark(&spec, 0, None, None, None).expect("plan")
            };
            let avg = plan("{ avg: wind }");
            assert!(plan_aggregates(&avg), "{kind}: {avg:?}");
            assert!(!plan_returns_rows(&avg), "{kind}: {avg:?}");
            let rendered = |y| format!("{:?}", plan(y));
            assert!(rendered("{ count: wind }").contains("wind"), "{kind}");
            assert!(!rendered("{ count: }").contains("wind"), "{kind}");
            assert!(!plan_aggregates(&plan("wind")), "{kind}");
        }
    }

    /// reference a grouped-away column and SQL-error.
    #[test]
    fn emit_skips_projection_for_aggregate() {
        let yaml = r#"
params:
  brush: { select: single }
plot:
  - mark: heatmap
    data: { from: t }
    x: a
    y: b
  - select: highlight
    by: $brush
"#;
        let spec = parse_spec(yaml, Format::Yaml).unwrap().spec;
        let selections = vec![(
            "brush".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::Expr("a > 1".to_string()),
            )],
        )];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
        assert!(
            !emitted.sql.contains(SELECTED_COLUMN),
            "aggregate plan is guarded out of the projection: {}",
            emitted.sql
        );
    }

    /// A BINNED RECT aggregates, and is a honouring family, so its highlight
    /// arrives as a per-GROUP count of selected rows rather than a per-row
    /// boolean — summed as a boolean inside the aggregate, over a column the
    /// mark does not group by.
    #[test]
    fn aggregating_honouring_mark_counts_the_selected_rows_per_group() {
        let yaml = r#"
params:
  brush: { select: single }
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: power }
    y: { count: }
  - select: highlight
    by: $brush
"#;
        let spec = parse_spec(yaml, Format::Yaml).unwrap().spec;
        let selections = vec![(
            "brush".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::Expr("temp > 1".to_string()),
            )],
        )];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
        assert!(
            emitted.sql.contains(&format!(
                "SUM(CAST((temp > 1) AS INT)) AS DOUBLE) AS {SELECTED_COUNT_COLUMN}"
            )),
            "the selected count is summed as a boolean inside the aggregate: {}",
            emitted.sql
        );
        // The predicate is inside the aggregate, never a WHERE: the group keeps
        // its full count, so the bar drawn from it is still the whole.
        assert!(
            !emitted.sql.to_uppercase().contains("WHERE (TEMP > 1)"),
            "highlight must not filter the rows it counts: {}",
            emitted.sql
        );
        // And no per-row boolean: `__bf_selected_count` contains that name as a
        // prefix, so the absence has to be asked with the counts removed first.
        assert!(
            !emitted
                .sql
                .replace(SELECTED_COUNT_COLUMN, "")
                .contains(SELECTED_COLUMN),
            "no per-row membership boolean on a grouped plan: {}",
            emitted.sql
        );
    }

    /// A bar that counts a column counts the selected rows that hold one, a
    /// count of rows counts them all, and a summarised dot or line has no
    /// selected part to draw.
    #[test]
    fn a_highlight_over_a_count_of_a_column_counts_that_column() {
        let sql = |mark: &str, y: &str| {
            let yaml = format!(
                "params:\n  brush: {{ select: single }}\nplot:\n  - mark: {mark}\n    data: {{ from: t }}\n    x: weather\n    y: {y}\n  - select: highlight\n    by: $brush\n"
            );
            let spec = parse_spec(&yaml, Format::Yaml).unwrap().spec;
            let selections = vec![(
                "brush".to_string(),
                vec![(
                    "root/other".to_string(),
                    Predicate::Expr("temp > 1".to_string()),
                )],
            )];
            emit_query(&spec, 0, None, Some(&selections))
                .expect("emit")
                .sql
        };
        let column = sql("barY", "{ count: wind }");
        assert!(
            column.contains(&format!(
                "CAST(COUNT(\"wind\") FILTER (WHERE temp > 1) AS DOUBLE) AS {SELECTED_COUNT_COLUMN}"
            )),
            "{column}"
        );
        let rows = sql("barY", "{ count: }");
        assert!(rows.contains("SUM(CAST((temp > 1) AS INT))"), "{rows}");
        for mark in ["dot", "line"] {
            let drawn = sql(mark, "{ count: wind }");
            assert!(!drawn.contains(SELECTED_COUNT_COLUMN), "{mark}: {drawn}");
        }
    }

    /// The same binned rect, at rest, emits SQL byte-identical to the plot
    /// without any highlight interactor.
    #[test]
    fn an_aggregating_mark_at_rest_is_byte_identical() {
        let with = r#"
params:
  brush: { select: single }
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: power }
    y: { count: }
  - select: highlight
    by: $brush
"#;
        let without = r#"
plot:
  - mark: rectY
    data: { from: t }
    x: { bin: power }
    y: { count: }
"#;
        let a = parse_spec(with, Format::Yaml).unwrap().spec;
        let b = parse_spec(without, Format::Yaml).unwrap().spec;
        assert_eq!(
            emit_query(&a, 0, None, None).expect("emit").sql,
            emit_query(&b, 0, None, None).expect("emit").sql,
            "at rest, highlight is invisible in an aggregating mark's SQL too"
        );
    }

    /// A bar aggregating with `sum` projects a conditional `sum` over the same
    /// column beside the whole sum, rather than a row count.
    #[test]
    fn sum_aggregated_bar_projects_conditional_sum_not_row_count() {
        for (mark, x, y) in [
            ("barX", "{ sum: amount }", "region"),
            ("barY", "region", "{ sum: amount }"),
        ] {
            let yaml = format!(
                "params:\n  brush: {{ select: crossfilter }}\nplot:\n  - mark: {mark}\n    \
                 data: {{ from: t }}\n    x: {x}\n    y: {y}\n  - select: highlight\n    \
                 by: $brush\n"
            );
            let spec = parse_spec(&yaml, Format::Yaml).unwrap().spec;
            let selections = vec![(
                "brush".to_string(),
                vec![(
                    "root/other".to_string(),
                    Predicate::Expr("region = 'north'".to_string()),
                )],
            )];
            let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
            let want = format!(
                "CAST(COALESCE(sum(\"amount\") FILTER (WHERE (region = 'north')), 0) AS DOUBLE) AS {SELECTED_COUNT_COLUMN}"
            );
            assert!(
                emitted.sql.contains(&want),
                "{mark} sum must project conditional sum `{want}`, got: {}",
                emitted.sql
            );
            assert!(
                !emitted.sql.contains("AS INT"),
                "{mark} sum must not project a boolean row count: {}",
                emitted.sql
            );
        }
    }

    /// Non-additive bar aggregates (`avg`/`mean`, `min`, `max`) withhold the
    /// selected-part column altogether rather than projecting a row count.
    #[test]
    fn non_additive_bar_aggregates_project_no_selected_column() {
        for agg in ["mean", "avg", "min", "max"] {
            let yaml = format!(
                "params:\n  brush: {{ select: crossfilter }}\nplot:\n  - mark: barX\n    \
                 data: {{ from: t }}\n    x: {{ {agg}: amount }}\n    y: region\n  \
                 - select: highlight\n    by: $brush\n"
            );
            let spec = parse_spec(&yaml, Format::Yaml).unwrap().spec;
            let selections = vec![(
                "brush".to_string(),
                vec![(
                    "root/other".to_string(),
                    Predicate::Expr("region = 'north'".to_string()),
                )],
            )];
            let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
            assert!(
                !emitted.sql.contains(SELECTED_COUNT_COLUMN),
                "{agg} bar must not project {SELECTED_COUNT_COLUMN}: {}",
                emitted.sql
            );
            assert!(
                !emitted.sql.contains(SELECTED_COLUMN),
                "{agg} bar must not project {SELECTED_COLUMN}: {}",
                emitted.sql
            );
        }
    }

    /// FIX A: a `by:` selection created ONLY by an `as:` binding and
    /// never declared in `params:` (weather's `$range` shape) still projects the
    /// membership column — the emit gate must not require a `spec.params` entry.
    #[test]
    fn asbound_only_selection_projects() {
        let yaml = r#"
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: intervalX
    as: $range
  - select: highlight
    by: $range
    fill: '#ccc'
    fillOpacity: 0.2
"#;
        let spec = parse_spec(yaml, Format::Yaml).unwrap().spec;
        assert!(
            spec.params.get("range").is_none(),
            "range is as-bound only — not in params"
        );
        let selections = vec![(
            "range".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::Expr("a > 1".to_string()),
            )],
        )];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
        assert!(
            emitted.sql.contains(SELECTED_COLUMN),
            "an as-bound-only highlight selection still projects: {}",
            emitted.sql
        );
        assert!(emitted.sql.contains("a > 1"));
    }

    /// The mark asked for loses its selection and the others keep theirs,
    /// counted across plots as [`collect_marks`] counts.
    #[test]
    fn without_filter_by_takes_the_selection_off_one_mark() {
        let spec = brightfield_spec::parse_spec(
            r"
params:
  brush: { select: crossfilter }
data:
  t: [{ v: 1 }]
hconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: v, y: v }
  - vconcat:
      - plot:
          - { mark: dot, data: { from: t, filterBy: $brush }, x: v, y: v }
          - { mark: dot, data: { from: t, filterBy: $brush }, x: v, y: v }
",
            brightfield_spec::Format::Yaml,
        )
        .expect("parses")
        .spec;
        let names = |spec: &Spec| -> Vec<bool> {
            collect_marks(spec)
                .into_iter()
                .map(|mark| mark_filter_by_name(mark).is_some())
                .collect()
        };
        assert_eq!(names(&spec), [false, true, true]);
        assert!(without_filter_by(&spec, 0).is_none());
        assert_eq!(
            names(&without_filter_by(&spec, 1).expect("mark 1 is filtered")),
            [false, false, true]
        );
        assert_eq!(
            names(&without_filter_by(&spec, 2).expect("mark 2 is filtered")),
            [false, true, false]
        );
        assert!(without_filter_by(&spec, 3).is_none());
    }

    /// A selection named only by `as:` and `filterBy:` filters as the same file
    /// does with it declared `intersect`: every contributor's clause applies,
    /// the brushing plot's own included, to the chart and to its rows.
    #[test]
    fn an_undeclared_selection_filters_as_a_declared_intersect() {
        let body = r#"
vconcat:
  - plot:
      - mark: areaY
        data: { from: walk, filterBy: $brush }
        x: t
        y: v
      - select: intervalX
        as: $brush
  - plot:
      - mark: dot
        data: { from: walk, filterBy: $brush }
        x: t
        y: v
"#;
        let undeclared = parse_spec(body, Format::Yaml).unwrap().spec;
        let declared = parse_spec(
            &format!("params:\n  brush: {{ select: intersect }}\n{body}"),
            Format::Yaml,
        )
        .unwrap()
        .spec;
        let selections = vec![(
            "brush".to_string(),
            vec![
                (
                    "root/vconcat[0]".to_string(),
                    Predicate::Expr("t > 1".to_string()),
                ),
                (
                    "root/vconcat[1]".to_string(),
                    Predicate::Expr("v < 9".to_string()),
                ),
            ],
        )];
        for mark in 0..2 {
            let chart = |spec: &Spec| {
                emit_query(spec, mark, None, Some(&selections))
                    .expect("emit")
                    .sql
            };
            let rows = |spec: &Spec| {
                emit_rows_query(spec, mark, None, Some(&selections), RowsAudience::Plot)
                    .expect("emit rows")
                    .sql
            };
            for sql in [chart(&undeclared), rows(&undeclared)] {
                assert!(sql.contains("t > 1") && sql.contains("v < 9"), "{sql}");
            }
            assert_eq!(chart(&undeclared), chart(&declared));
            assert_eq!(rows(&undeclared), rows(&declared));
        }
    }

    /// FIX B: highlight does NOT self-exclude — a plot that BRUSHES and
    /// HIGHLIGHTS the same crossfilter selection must still dim its OWN rows. With
    /// the mark's own plot as the contributor, the crossfilter self-exclusion that
    /// is correct for filterBy would (wrongly) drop it to empty → no projection.
    #[test]
    fn highlight_does_not_self_exclude() {
        let yaml = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: intervalX
    as: $sel
  - select: highlight
    by: $sel
"#;
        let spec = parse_spec(yaml, Format::Yaml).unwrap().spec;
        // Contributor == the mark's OWN plot node ("root") — the self-source that
        // filterBy would exclude.
        let selections = vec![(
            "sel".to_string(),
            vec![("root".to_string(), Predicate::Expr("a > 1".to_string()))],
        )];
        let emitted = emit_query(&spec, 0, None, Some(&selections)).expect("emit");
        assert!(
            emitted.sql.contains(SELECTED_COLUMN),
            "highlight includes the mark's own plot contribution (no self-exclusion): {}",
            emitted.sql
        );
        assert!(emitted.sql.contains("a > 1"));
    }

    // -----------------------------------------------------------------------
    // Structured clause equivalence — full emission path
    // -----------------------------------------------------------------------

    /// Swapping a selection contributor's string-form predicate for its
    /// structured Interval emits byte-identical SQL through the FULL path
    /// (compile_selection → lower → passes → render): structure (and its
    /// scale/pixel metadata) rides along without changing one emitted byte.
    #[test]
    fn structured_interval_selection_emits_identical_sql() {
        use crate::ir::{ClauseMeta, ScalarValue, ScaleDescriptor};

        let yaml = r#"
params:
  brush: { select: intersect }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
"#;
        let spec = parse_spec(yaml, Format::Yaml).unwrap().spec;

        let string_selections: Vec<SelectionPredicate> = vec![(
            "brush".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::And(vec![
                    Predicate::Expr("x >= 3".to_string()),
                    Predicate::Expr("x <= 7".to_string()),
                ]),
            )],
        )];
        let structured_selections: Vec<SelectionPredicate> = vec![(
            "brush".to_string(),
            vec![(
                "root/other".to_string(),
                Predicate::Interval {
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
                },
            )],
        )];

        let from_string = emit_query(&spec, 0, None, Some(&string_selections)).expect("emit");
        let from_structured =
            emit_query(&spec, 0, None, Some(&structured_selections)).expect("emit");
        assert_eq!(
            from_structured.sql, from_string.sql,
            "structured Interval and its string form emit byte-identical SQL"
        );
        assert_eq!(from_structured.bindings, from_string.bindings);
        assert!(from_string.sql.contains("x >= 3"), "{}", from_string.sql);
    }

    /// Same equivalence for the structured Point clause: the single-value and
    /// union forms each emit byte-identically to their string counterparts.
    #[test]
    fn structured_point_selection_emits_identical_sql() {
        use crate::ir::ScalarValue;

        let yaml = r#"
params:
  click: { select: single }
plot:
  - mark: dot
    data: { from: t, filterBy: $click }
    x: x
    y: y
"#;
        let spec = parse_spec(yaml, Format::Yaml).unwrap().spec;

        let cases: Vec<(Predicate, Predicate)> = vec![
            (
                Predicate::Expr("sport = 'Athletics'".to_string()),
                Predicate::Point {
                    column: "sport".to_string(),
                    values: vec![ScalarValue::Text("Athletics".to_string())],
                    meta: None,
                },
            ),
            (
                Predicate::Or(vec![
                    Predicate::Expr("sport = 'Athletics'".to_string()),
                    Predicate::Expr("sport = 'Rowing'".to_string()),
                ]),
                Predicate::Point {
                    column: "sport".to_string(),
                    values: vec![
                        ScalarValue::Text("Athletics".to_string()),
                        ScalarValue::Text("Rowing".to_string()),
                    ],
                    meta: None,
                },
            ),
        ];
        for (string_form, structured) in cases {
            let sel = |p: Predicate| -> Vec<SelectionPredicate> {
                vec![("click".to_string(), vec![("root/other".to_string(), p)])]
            };
            let s1 = emit_query(&spec, 0, None, Some(&sel(string_form))).expect("emit");
            let s2 = emit_query(&spec, 0, None, Some(&sel(structured))).expect("emit");
            assert_eq!(
                s2.sql, s1.sql,
                "structured Point and its string form emit byte-identical SQL"
            );
        }
    }

    #[test]
    fn inline_rows_mark_is_not_sampled_or_highlight_projected() {
        let yaml = r#"
params:
  hl: { select: crossfilter }
data:
  pts:
    - { x: 1, y: 2 }
plot:
  - mark: dot
    data: { from: pts }
    x: x
    y: y
  - mark: text
    data: [{ label: Taxi Pickups }]
    text: label
    frameAnchor: top-left
  - mark: hexgrid
  - select: highlight
    by: $hl
"#;
        let spec = parse_spec(yaml, Format::Yaml).expect("parses").spec;
        let rate = SampleRate::from_modulus(8).expect("power of two");
        let sels: Vec<SelectionPredicate> = vec![(
            "hl".to_string(),
            vec![("root".to_string(), Predicate::Expr("\"x\" > 0".to_string()))],
        )];

        // Mark 0 (source-backed dot) IS sampled and highlight-projected.
        let dot =
            emit_query_sampled(&spec, 0, None, Some(&sels), &[], Some(rate)).expect("emit dot");
        assert!(
            dot.sql.contains("hash(_s) % 8 = 0"),
            "dot sampled: {}",
            dot.sql
        );
        assert!(
            dot.sql.contains("__bf_selected"),
            "dot highlighted: {}",
            dot.sql
        );

        // Mark 1 (inline-row text) is NEITHER sampled NOR highlight-projected.
        let text = emit_query_sampled(&spec, 1, None, Some(&sels), &[], Some(rate))
            .expect("emit inline text");
        assert_eq!(
            text.sql,
            "SELECT * FROM (VALUES ('Taxi Pickups')) AS _i(\"label\")"
        );

        // Mark 2 (singleton hexgrid) is NEITHER sampled NOR highlight-projected.
        let hexgrid =
            emit_query_sampled(&spec, 2, None, Some(&sels), &[], Some(rate)).expect("emit hexgrid");
        assert_eq!(hexgrid.sql, "SELECT 1 AS __bf_hexgrid");
    }

    #[test]
    fn runtime_param_and_navigated_domain_override_raster_bounds() {
        use crate::lower::DomainBounds;

        let yaml = r#"
params:
  ends: [0, 100]
plot:
  - mark: raster
    data: { from: trips }
    x: px
    y: py
xDomain: $ends
yDomain: [0, 50]
"#;
        let spec = parse_spec(yaml, Format::Yaml).expect("parses").spec;

        // Runtime ParamValues move xDomain from [0, 100] to [100, 200].
        let mut params = ParamValues::new();
        params.insert(
            "ends".to_string(),
            SpecValue::Array(vec![SpecValue::Float(100.0), SpecValue::Float(200.0)]),
        );
        let moved = emit_query(&spec, 0, Some(&params), None).expect("emit moved");
        assert!(
            moved
                .sql
                .contains("\"px\" >= CAST(100.0 AS DOUBLE) AND \"px\" <= CAST(200.0 AS DOUBLE)"),
            "runtime param domain must replace initial spec.params: {}",
            moved.sql
        );

        // Settled navigation extent overrides the navigated axis while keeping
        // the untouched axis on its written domain.
        let mut facts = SourceFacts::default();
        facts
            .nav_domains
            .insert(0, (DomainBounds::new(50.0, 150.0), None));
        let panned =
            emit_query_keyed(&spec, 0, None, None, &[], None, &facts).expect("emit panned");
        assert!(
            panned
                .sql
                .contains("\"px\" >= CAST(50.0 AS DOUBLE) AND \"px\" <= CAST(150.0 AS DOUBLE)"),
            "navigated x extent must override written xDomain: {}",
            panned.sql
        );
        assert!(
            panned
                .sql
                .contains("\"py\" >= CAST(0.0 AS DOUBLE) AND \"py\" <= CAST(50.0 AS DOUBLE)"),
            "untouched yDomain must stay in place: {}",
            panned.sql
        );
    }
}
