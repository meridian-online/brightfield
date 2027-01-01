//! Static analysis of param dependencies and subscriber relationships.
//!
//! Pure functions of a parsed [`Spec`] — no I/O, no DuckDB.
//! Produces a [`SpecAnalysis`] containing the subscriber graph, dependency DAG,
//! topological order, and diagnostic warnings.

use std::collections::{HashMap, HashSet, VecDeque};

use indexmap::{IndexMap, IndexSet};

use crate::ast::{
    AggregateFunc, BinOperand, Component, DataSource, DataSourceKind, Input, Interactor, Mark,
    ParamNode, ParamRef, PlotNode, Spec, SpecValue, ValueOrParamRef,
};
use crate::contributor::{contributor, Spares};
use crate::error::ParseError;
use crate::layout::Series;
use crate::parse::ParseWarning;
use crate::transform::{channel_output, ChannelExpr};
use crate::vocab::{InputKind, InteractorKind, MarkKind};

// ---------------------------------------------------------------------------
// Type enums
// ---------------------------------------------------------------------------

/// Classification of an input widget's output type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WidgetOutputType {
    ScalarNumeric,
    ScalarString,
    Selection,
    ArrayString,
}

impl WidgetOutputType {
    /// Derive the output type from an `InputKind` **alone**, ignoring the
    /// widget's options.
    ///
    /// The kind is not the whole answer, so this is not what the type checker
    /// calls — see [`WidgetOutputType::from_input`]. It stays because the kind
    /// → default-output mapping is the base case that function builds on, and
    /// is worth pinning on its own.
    pub fn from_input_kind(kind: InputKind) -> Self {
        match kind {
            InputKind::Slider => WidgetOutputType::ScalarNumeric,
            InputKind::Menu => WidgetOutputType::ScalarString,
            InputKind::Search => WidgetOutputType::ScalarString,
            InputKind::Table => WidgetOutputType::Selection,
        }
    }

    /// What this widget actually publishes — its kind, **as modified by
    /// `select:`**.
    ///
    /// `select:` is the switch. A widget carrying one does not publish its own
    /// scalar value; it publishes a *clause* of that kind into the selection
    /// named by `as:`. So `input: slider, select: interval, as: $query`
    /// outputs a Selection whatever a slider outputs by default, and binding
    /// it to `query: { select: single }` is correct — it is the shape the
    /// vendored `athlete-height.yaml` ships.
    ///
    /// The kind alone cannot tell the two apart, and the difference decides
    /// the rule: `input: slider` with **no** `select:` writing to a selection
    /// param really is publishing a bare number into a clause list, which is
    /// the error [`ParamDeclaredType::is_incompatible_with`] exists to catch.
    /// One key separates the legal spec from the broken one, so one key is
    /// what the classification reads.
    ///
    /// `walk_component` tests `input` *before* `select`, so a slider carrying
    /// `select:` parses as an `Input` (`input_carrying_select_parses_as_an_input`)
    /// and reaches this classifier directly. Reading `select:` here is what
    /// distinguishes a clause-publishing slider from a scalar slider.
    #[must_use]
    pub fn from_input(input: &Input) -> Self {
        if input.options.contains_key("select") {
            return WidgetOutputType::Selection;
        }
        Self::from_input_kind(input.kind)
    }

    /// Classify `input` in the context of `spec`'s declared parameters.
    ///
    /// Per Mosaic 0.36.0, an `input: slider` targeting a declared `Selection`
    /// with a `field:` or `column:` defaults `select:` to `'point'` and
    /// therefore publishes a `Selection` clause even when `select:` is omitted.
    #[must_use]
    pub fn from_input_for_spec(input: &Input, params: &IndexMap<String, ParamNode>) -> Self {
        if slider_selection_mode_in(input, params).is_some() {
            return WidgetOutputType::Selection;
        }
        Self::from_input(input)
    }
}

/// Resolve whether an `input: slider` publishes a selection clause
/// (`Some(is_point)`, where `true` = `point` and `false` = `interval`) or a
/// scalar parameter (`None`).
///
/// Shared by `build_interval_sliders`, `check_param_type_mismatches`, and
/// `PageSliderModel` so analysis, rail controls, and page widgets agree on one
/// rule (Mosaic 0.36.0 defaults omitted `select:` to `point` whenever `as:` is
/// a selection and `field:` or `column:` is supplied).
#[must_use]
pub fn slider_selection_mode(spec: &Spec, input: &Input) -> Option<bool> {
    slider_selection_mode_in(input, &spec.params)
}

fn slider_selection_mode_in(input: &Input, params: &IndexMap<String, ParamNode>) -> Option<bool> {
    if input.kind != InputKind::Slider {
        return None;
    }
    let select_opt = match input.options.get("select") {
        Some(ValueOrParamRef::Value(SpecValue::String(s))) => Some(s.as_str()),
        _ => None,
    };
    if let Some(kind) = select_opt {
        return match kind {
            "interval" | "intervalX" | "intervalY" | "intervalXY" => Some(false),
            "point" => Some(true),
            _ => None,
        };
    }
    let has_field = input.options.contains_key("field") || input.options.contains_key("column");
    let targets_selection = match input.as_param.as_ref().and_then(|p| params.get(&p.0)) {
        Some(ParamNode::Selection(_)) => true,
        Some(ParamNode::Value(_)) => false,
        // Undeclared `as: $s` with a `column:`/`field:` creates a selection in Mosaic.
        None => input.as_param.is_some() && has_field,
    };
    if targets_selection && has_field {
        Some(true)
    } else {
        None
    }
}

/// Classification of a param's declared type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamDeclaredType {
    ScalarNumeric,
    ScalarString,
    ScalarBool,
    Selection,
    Array,
}

impl ParamDeclaredType {
    /// Derive the declared type from a `ParamNode`.
    pub fn from_param_node(node: &ParamNode) -> Self {
        match node {
            ParamNode::Value(v) => match v {
                SpecValue::Integer(_) | SpecValue::Float(_) => ParamDeclaredType::ScalarNumeric,
                SpecValue::String(_) => ParamDeclaredType::ScalarString,
                SpecValue::Bool(_) => ParamDeclaredType::ScalarBool,
                SpecValue::Array(_) => ParamDeclaredType::Array,
                SpecValue::Object(_)
                | SpecValue::Null
                | SpecValue::Param(_)
                | SpecValue::Expression(_)
                | SpecValue::Aggregate { .. }
                | SpecValue::Bin { .. }
                | SpecValue::Sort { .. }
                | SpecValue::Transform(_) => ParamDeclaredType::ScalarString,
            },
            ParamNode::Selection(_) => ParamDeclaredType::Selection,
        }
    }

    /// Whether a widget output type is provably incompatible with this
    /// declared type. Conservative: only flags clear mismatches.
    ///
    /// Both directions of the scalar↔selection error are here, and both are
    /// real — which is why the `widget` argument has to come from
    /// [`WidgetOutputType::from_input`] rather than from the input's kind.
    ///
    /// - **A clause-producing widget writing to a plain scalar param** has
    ///   nowhere to put the clause. `input: table` always produces a
    ///   selection; any widget carrying `select:` produces one too.
    /// - **A scalar-producing widget writing to a selection param** has no
    ///   clause to contribute. `input: slider` with no `select:` publishes a
    ///   number, and a number is not a clause.
    ///
    /// What must NOT be flagged is the shape upstream Mosaic ships:
    /// `input: slider, select: interval, as: $query` over
    /// `query: { select: single }`. That is not an exception to the second
    /// rule — with `select:` read, the slider outputs a Selection and the
    /// rule passes it. Reading the widget's KIND instead classifies it
    /// ScalarNumeric, and the only way to keep it quiet is to delete the
    /// second rule outright, which takes the genuine mismatch with it.
    pub fn is_incompatible_with(&self, widget: WidgetOutputType) -> bool {
        match (self, widget) {
            // A selection/clause-producing widget writing to a scalar param.
            (ParamDeclaredType::ScalarNumeric, WidgetOutputType::Selection) => true,
            (ParamDeclaredType::ScalarString, WidgetOutputType::Selection) => true,
            (ParamDeclaredType::ScalarBool, WidgetOutputType::Selection) => true,
            // A bare scalar widget writing to a selection param — a number
            // published into a clause list. Only reachable for a widget with
            // no `select:`, because one carrying it is classified Selection.
            (ParamDeclaredType::Selection, WidgetOutputType::ScalarNumeric) => true,
            // Everything else is not provably wrong: a selection param
            // receiving a string/array is a shape Mosaic does use.
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Subscriber graph
// ---------------------------------------------------------------------------

/// A component path identifying where a param is referenced.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ComponentPath(pub String);

/// Return the longest prefix of `path` that ends in a `/plot[<digits>]`
/// segment, or `path` unchanged if no such segment exists.
///
/// Used by the runtime selection coordinator (v2) for self-exclusion
/// identity. A mark inside `root/vconcat[0]/plot[1]/mark[dot]` belongs to the
/// plot at `root/vconcat[0]/plot[1]`; an interactor inside the same plot at
/// `root/vconcat[0]/plot[1]/interactor[intervalX]` shares the same parent
/// prefix. String equality on the result of `parent_plot` is the
/// "view's own predicate" identity rule (v2 decision 4).
///
/// Behaviour:
/// - `parent_plot("root/vconcat[0]/plot[1]/mark[dot]")` → `"root/vconcat[0]/plot[1]"`
/// - `parent_plot("root/plot[0]/interactor[intervalX]")` → `"root/plot[0]"`
/// - `parent_plot("root/mark[dot]")` → `"root/mark[dot]"` (no plot in path → unchanged)
/// - `parent_plot("root")` → `"root"` (degenerate)
pub fn parent_plot(path: &str) -> &str {
    // Walk byte indices forward, recording the end of the last `/plot[N]`
    // segment we have seen. A plot segment is `/plot[<digits>]` followed
    // by either `/` (continuation) or end-of-string (terminal).
    //
    // Linear single-pass; no allocation; returns a &str slice into `path`.
    let bytes = path.as_bytes();
    let pat = b"/plot[";
    let mut last_end: Option<usize> = None;
    let mut i = 0;
    while i + pat.len() <= bytes.len() {
        if &bytes[i..i + pat.len()] == pat {
            // Scan digits after the `[`.
            let mut j = i + pat.len();
            let digits_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start && j < bytes.len() && bytes[j] == b']' {
                // The plot segment runs from `i` (inclusive of the leading `/`)
                // to `j + 1` (exclusive — past the closing `]`).
                let end = j + 1;
                last_end = Some(end);
                // Skip past this segment to keep matching nested plots.
                // Plot inside plot is rare but the longest-match rule says
                // we should still pick the deepest one.
                i = end;
                continue;
            }
        }
        i += 1;
    }
    match last_end {
        Some(end) => &path[..end],
        None => path,
    }
}

/// Return the STABLE identity of the plot a component lives in: the path prefix
/// BEFORE the synthetic `/plot[i]` item segment.
///
/// Unlike [`parent_plot`] — which keeps the `/plot[i]` segment and so returns a
/// *different* string for a plot's mark (`…/plot[0]`) than for its interactor
/// (`…/plot[1]`), because `i` is the component's item-index — every component
/// inside one plot maps to the SAME `plot_node_path`. This is the identity
/// crossfilter self-exclusion must compare on: the contributor is an interactor
/// and the subscriber is a mark, and they have to agree for a plot to recognise
/// its own predicate. It equals the plot-node path `collect_plot_groups` keys
/// on.
///
/// Behaviour:
/// - `plot_node_path("root/hconcat[0]/plot[1]/mark[dot]")` → `"root/hconcat[0]"`
/// - `plot_node_path("root/hconcat[0]/plot[0]/interactor[intervalX]")` → `"root/hconcat[0]"`
/// - `plot_node_path("root/plot[2]/mark[bar]")` → `"root"`
/// - `plot_node_path("root/mark[dot]")` → `"root/mark[dot]"` (no plot segment → unchanged)
pub fn plot_node_path(path: &str) -> &str {
    // Same digit-validated scan as `parent_plot`, but we keep the START of the
    // last `/plot[N]` segment rather than its end, and slice up to it.
    let bytes = path.as_bytes();
    let pat = b"/plot[";
    let mut last_start: Option<usize> = None;
    let mut i = 0;
    while i + pat.len() <= bytes.len() {
        if &bytes[i..i + pat.len()] == pat {
            let mut j = i + pat.len();
            let digits_start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start && j < bytes.len() && bytes[j] == b']' {
                last_start = Some(i);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    match last_start {
        Some(start) => &path[..start],
        None => path,
    }
}

/// Map from param name to the set of component paths that consume it.
pub type SubscriberGraph = HashMap<String, Vec<ComponentPath>>;

/// Build the subscriber graph from a parsed Spec.
pub fn build_subscriber_graph(spec: &Spec) -> SubscriberGraph {
    let mut graph: SubscriberGraph = HashMap::new();

    // Seed all declared params so dead params appear with empty vecs.
    for name in spec.params.keys() {
        graph.entry(name.clone()).or_default();
    }

    // Walk data sources for param refs in expressions.
    for (ds_name, ds) in &spec.data {
        // DataSource doesn't contain direct param refs in the current AST,
        // but future extensions might. Skip for now.
        let _ = (ds_name, ds);
    }

    // Walk the component tree.
    if let Some(root) = &spec.root {
        collect_subscribers(root, "root", &mut graph);
    }

    graph
}

fn collect_subscribers(component: &Component, path: &str, graph: &mut SubscriberGraph) {
    match component {
        Component::Mark(m) => {
            collect_mark_subscribers(m, path, graph);
        }
        Component::Input(inp) => {
            collect_input_subscribers(inp, path, graph);
        }
        Component::Interactor(i) => {
            // Interactor `as:` writes to a selection, which is a param.
            if let Some(ValueOrParamRef::Param(pr)) = i.options.get("as") {
                graph
                    .entry(pr.0.clone())
                    .or_default()
                    .push(ComponentPath(format!("{path}/interactor")));
            }
            // Pan/zoom interactors bind selections via `x:` and `y:`.
            if let Some((axes, _)) = PanAxes::from_interactor_kind(i.kind) {
                for (key, active) in [("x", axes.moves_x()), ("y", axes.moves_y())] {
                    if active {
                        if let Some(ValueOrParamRef::Param(pr)) = i.options.get(key) {
                            graph
                                .entry(pr.0.clone())
                                .or_default()
                                .push(ComponentPath(format!("{path}/interactor")));
                        }
                    }
                }
            }
            // filterBy on interactor
            if let Some(ValueOrParamRef::Param(pr)) = i.options.get("filterBy") {
                graph
                    .entry(pr.0.clone())
                    .or_default()
                    .push(ComponentPath(format!("{path}/interactor")));
            }
        }
        Component::Plot(p) => {
            // A param a plot attribute names (`xTicks: $n`, `xDomain: [$lo, $hi]`)
            // is read by the plot, so it is not dead. The path is not a mark's,
            // so the engine's mark-only dispatch leaves it alone — except for
            // `xDomain` / `yDomain` / `xyDomain`, which bound grid marks' SQL
            // queries and therefore also subscribe any grid mark in this plot.
            for (key, value) in &p.attributes {
                collect_spec_value_subscribers(value, &format!("{path}/plot/{key}"), graph);
                if matches!(key.as_str(), "xDomain" | "yDomain" | "xyDomain") {
                    for (i, item) in p.items.iter().enumerate() {
                        if let Component::Mark(m) = item {
                            if matches!(
                                m.kind,
                                MarkKind::Density
                                    | MarkKind::DensityX
                                    | MarkKind::DensityY
                                    | MarkKind::Raster
                                    | MarkKind::Heatmap
                                    | MarkKind::Contour
                                    | MarkKind::DenseLine
                                    | MarkKind::RasterTile
                            ) {
                                let mark_path =
                                    format!("{path}/plot[{i}]/mark[{}]", m.kind.wire_name());
                                collect_spec_value_subscribers(value, &mark_path, graph);
                            }
                        }
                    }
                }
            }
            for (i, item) in p.items.iter().enumerate() {
                collect_subscribers(item, &format!("{path}/plot[{i}]"), graph);
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_subscribers(item, &format!("{path}/hconcat[{i}]"), graph);
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_subscribers(item, &format!("{path}/vconcat[{i}]"), graph);
            }
        }
        Component::Legend(l) => {
            for (k, v) in &l.options {
                // `as: $sel` on a legend is a selection PRODUCER binding
                // (legend click-to-filter), not a subscription —
                // registering it here wired the legend backwards, making
                // `$sel` look consumed by the very legend that writes it.
                // Producer bindings surface via [`build_legend_bindings`];
                // any other param ref in a legend option keeps its
                // subscriber semantics.
                if k == "as" {
                    continue;
                }
                if let ValueOrParamRef::Param(pr) = v {
                    graph
                        .entry(pr.0.clone())
                        .or_default()
                        .push(ComponentPath(format!("{path}/legend")));
                }
            }
        }
        Component::HSpace(_) | Component::VSpace(_) => {}
    }
}

fn collect_mark_subscribers(mark: &Mark, path: &str, graph: &mut SubscriberGraph) {
    let mark_path = format!("{path}/mark[{}]", mark.kind.wire_name());

    // Mark data filterBy + any params in the `filter` expression (which lowers
    // to a WHERE). Only the `filter` extra affects the emitted query,
    // so subscribing on other extras would trigger re-executions that change
    // nothing; scope the walk to `filter`.
    if let Some(crate::ast::MarkData::From {
        source,
        filter_by,
        extras,
    }) = &mark.data
    {
        // `from: $param`: another value is another table.
        if let Some(name) = crate::ast::table_param(source) {
            graph
                .entry(name.to_string())
                .or_default()
                .push(ComponentPath(mark_path.clone()));
        }
        if let Some(pr) = filter_by {
            graph
                .entry(pr.0.clone())
                .or_default()
                .push(ComponentPath(mark_path.clone()));
        }
        if let Some(filter) = extras.get("filter") {
            collect_spec_value_subscribers(filter, &mark_path, graph);
        }
    } else if let Some(crate::ast::MarkData::Inline(rows)) = &mark.data {
        for row in rows {
            collect_spec_value_subscribers(row, &mark_path, graph);
        }
    }

    // Mark options — scan for param refs in expressions and direct refs.
    for v in mark.options.values() {
        collect_value_or_param_ref_subscribers(v, &mark_path, graph);
    }
}

fn collect_input_subscribers(inp: &Input, path: &str, graph: &mut SubscriberGraph) {
    let input_path = format!("{path}/input[{}]", inp.kind.wire_name());

    // filter_by consumes a param
    if let Some(ref pr) = inp.filter_by {
        graph
            .entry(pr.0.clone())
            .or_default()
            .push(ComponentPath(input_path.clone()));
    }

    // Remaining options may contain param refs
    for v in inp.options.values() {
        collect_value_or_param_ref_subscribers(v, &input_path, graph);
    }
}

fn collect_value_or_param_ref_subscribers(
    v: &ValueOrParamRef<SpecValue>,
    path: &str,
    graph: &mut SubscriberGraph,
) {
    match v {
        ValueOrParamRef::Param(pr) => {
            graph
                .entry(pr.0.clone())
                .or_default()
                .push(ComponentPath(path.to_string()));
        }
        ValueOrParamRef::Value(sv) => {
            collect_spec_value_subscribers(sv, path, graph);
        }
    }
}

fn collect_spec_value_subscribers(sv: &SpecValue, path: &str, graph: &mut SubscriberGraph) {
    match sv {
        SpecValue::Object(map) => {
            for v in map.values() {
                collect_spec_value_subscribers(v, path, graph);
            }
        }
        SpecValue::Array(arr) => {
            for v in arr {
                collect_spec_value_subscribers(v, path, graph);
            }
        }
        // A param referenced directly, or embedded in a SQL expression (e.g. a
        // `filter: "x > $k"` or an expression channel), subscribes the owning
        // component to that param — so a data-shape param
        // change re-executes the mark.
        SpecValue::Param(pr) => {
            graph
                .entry(pr.0.clone())
                .or_default()
                .push(ComponentPath(path.to_string()));
        }
        SpecValue::Expression(e) => {
            for pr in &e.params {
                graph
                    .entry(pr.0.clone())
                    .or_default()
                    .push(ComponentPath(path.to_string()));
            }
        }
        SpecValue::Transform(t) => t.expr.for_each_param(&mut |pr| {
            graph
                .entry(pr.0.clone())
                .or_default()
                .push(ComponentPath(path.to_string()));
        }),
        // The expression inside a bin is held as text, and a param in it moves
        // the bins.
        SpecValue::Bin {
            operand: BinOperand::Expression(text),
            ..
        } => {
            for pr in crate::expr::tokenise(text).params {
                graph
                    .entry(pr.0)
                    .or_default()
                    .push(ComponentPath(path.to_string()));
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Dependency DAG
// ---------------------------------------------------------------------------

/// A directed edge in the param dependency DAG: consuming `from` produces `to`
/// via an intermediate component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamEdge {
    pub from: String,
    pub to: String,
}

/// Build the dependency DAG and return a topological order.
/// Returns Err if a cycle is detected.
pub fn build_dependency_dag(spec: &Spec) -> Result<(Vec<ParamEdge>, Vec<String>), ParseError> {
    let mut edges: Vec<ParamEdge> = Vec::new();

    // Find input widgets that both consume and produce params.
    if let Some(root) = &spec.root {
        collect_dag_edges(root, &mut edges);
    }

    // Build adjacency list for topological sort.
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    let mut in_degree: HashMap<String, usize> = HashMap::new();

    // Seed all declared params.
    for name in spec.params.keys() {
        adj.entry(name.clone()).or_default();
        in_degree.entry(name.clone()).or_insert(0);
    }

    for edge in &edges {
        adj.entry(edge.from.clone())
            .or_default()
            .push(edge.to.clone());
        *in_degree.entry(edge.to.clone()).or_insert(0) += 1;
        in_degree.entry(edge.from.clone()).or_insert(0);
    }

    // Kahn's algorithm for topological sort.
    let mut queue: VecDeque<String> = VecDeque::new();
    for (name, &deg) in &in_degree {
        if deg == 0 {
            queue.push_back(name.clone());
        }
    }

    let mut order: Vec<String> = Vec::new();
    while let Some(node) = queue.pop_front() {
        order.push(node.clone());
        if let Some(neighbors) = adj.get(&node) {
            for neighbor in neighbors {
                if let Some(deg) = in_degree.get_mut(neighbor) {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(neighbor.clone());
                    }
                }
            }
        }
    }

    if order.len() != in_degree.len() {
        // Cycle detected — find the participants.
        let ordered_set: HashSet<&String> = order.iter().collect();
        let cycle_participants: Vec<String> = in_degree
            .keys()
            .filter(|k| !ordered_set.contains(k))
            .cloned()
            .collect();
        return Err(ParseError::SchemaViolation {
            path: "params".into(),
            detail: format!(
                "circular param dependency detected among: {}",
                cycle_participants.join(", ")
            ),
            span: None,
        });
    }

    Ok((edges, order))
}

/// Topological order of `root` and all its descendants in the param
/// dependency DAG. Returns a vec with `root` as the first element followed by
/// every transitively-downstream param, in an order that places parents
/// before children.
///
/// Used by [`crate::ast::Spec`] consumers (the runtime coordinator) when a
/// param-change event fires: walking this order re-executes subscribing
/// marks at every level, so a change to a root param flows through chained
/// `filterBy`/`as_param` widgets in their declared dependency order.
///
/// Behaviour:
/// - Root is always included as the first element, even when it has no
///   outgoing edges (a leaf root returns `vec![root]`).
/// - The return order is a topological sort of the *descendant subgraph*,
///   not a slice of `analysis.topological_order` — this keeps the function
///   well-defined when the DAG contains other roots whose own descendants
///   precede `root` globally but should not appear in this walk.
/// - The DAG is acyclic by construction (cycles are rejected by
///   [`build_dependency_dag`] / [`analyse_spec`]); we use Kahn's algorithm
///   over the descendant subgraph for determinism.
/// - Self-edges are impossible by construction (`collect_dag_edges` skips
///   them — see `wnba-shots.yaml`).
#[must_use]
pub fn topological_descendants(analysis: &SpecAnalysis, root: &str) -> Vec<String> {
    // Build adjacency over `analysis.dependency_edges` keyed by `from`.
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &analysis.dependency_edges {
        adj.entry(edge.from.as_str())
            .or_default()
            .push(edge.to.as_str());
    }

    // Reachability sweep from `root` to delineate the descendant subgraph.
    // Iterative DFS; a node is added to `descendants` only on first visit.
    let mut descendants: HashSet<&str> = HashSet::new();
    let mut stack: Vec<&str> = vec![root];
    while let Some(node) = stack.pop() {
        if !descendants.insert(node) {
            continue;
        }
        if let Some(children) = adj.get(node) {
            for &child in children {
                if !descendants.contains(child) {
                    stack.push(child);
                }
            }
        }
    }

    // If `root` has no DAG presence at all (not in any edge), still include it.
    if descendants.is_empty() {
        return vec![root.to_string()];
    }

    // In-degree restricted to the descendant subgraph.
    let mut in_degree: HashMap<&str, usize> = HashMap::new();
    for &node in &descendants {
        in_degree.insert(node, 0);
    }
    for edge in &analysis.dependency_edges {
        if descendants.contains(edge.from.as_str()) && descendants.contains(edge.to.as_str()) {
            *in_degree.entry(edge.to.as_str()).or_insert(0) += 1;
        }
    }

    // Kahn's algorithm seeded with `root` first so it always appears at
    // index 0 (even if other descendant nodes also have in-degree 0,
    // which can only happen if they are unreachable from `root` — and
    // by construction `descendants` only contains reachable nodes).
    let mut queue: VecDeque<&str> = VecDeque::new();
    queue.push_back(root);
    // Other zero-in-degree nodes inside the subgraph (none, by construction
    // of reachability) — guarded loop below for robustness.
    for (&node, &deg) in &in_degree {
        if deg == 0 && node != root {
            queue.push_back(node);
        }
    }

    let mut order: Vec<String> = Vec::with_capacity(descendants.len());
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(node) = queue.pop_front() {
        if !seen.insert(node) {
            continue;
        }
        order.push(node.to_string());
        if let Some(children) = adj.get(node) {
            for &child in children {
                if !descendants.contains(child) {
                    continue;
                }
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(child);
                    }
                }
            }
        }
    }

    order
}

fn collect_dag_edges(component: &Component, edges: &mut Vec<ParamEdge>) {
    match component {
        Component::Input(inp) => {
            // An input that has as_param (writes to) and also consumes params
            // via filter_by or from creates a dependency edge.
            // Self-referential edges (filter_by == as_param) are skipped — a
            // widget that filters itself by the selection it contributes to is
            // valid Mosaic (e.g. wnba-shots.yaml).
            if let Some(ref target) = inp.as_param {
                if let Some(ref source) = inp.filter_by {
                    if source.0 != target.0 {
                        edges.push(ParamEdge {
                            from: source.0.clone(),
                            to: target.0.clone(),
                        });
                    }
                }
                // Also check options for param refs that create dependencies.
                for v in inp.options.values() {
                    if let ValueOrParamRef::Param(pr) = v {
                        if pr.0 != target.0 {
                            edges.push(ParamEdge {
                                from: pr.0.clone(),
                                to: target.0.clone(),
                            });
                        }
                    }
                }
            }
        }
        Component::Plot(p) => {
            for item in &p.items {
                collect_dag_edges(item, edges);
            }
        }
        Component::HConcat(c) | Component::VConcat(c) => {
            for item in &c.items {
                collect_dag_edges(item, edges);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Type checking
// ---------------------------------------------------------------------------

/// Check for type mismatches between input widgets and their target params.
pub fn check_param_type_mismatches(spec: &Spec) -> Vec<ParseWarning> {
    let mut warnings = Vec::new();
    if let Some(root) = &spec.root {
        check_type_mismatches_in(root, &spec.params, &mut warnings);
    }
    warnings
}

fn check_type_mismatches_in(
    component: &Component,
    params: &IndexMap<String, ParamNode>,
    warnings: &mut Vec<ParseWarning>,
) {
    match component {
        Component::Input(inp) => {
            if let Some(ref pr) = inp.as_param {
                if let Some(param_node) = params.get(&pr.0) {
                    // From the whole input, not just its kind: `select:` is
                    // what decides whether this widget publishes a value or a
                    // clause, and reading the kind alone gets one of the two
                    // scalar↔selection directions wrong whichever way it is
                    // resolved.
                    let widget_type = WidgetOutputType::from_input_for_spec(inp, params);
                    let param_type = ParamDeclaredType::from_param_node(param_node);
                    if param_type.is_incompatible_with(widget_type) {
                        warnings.push(ParseWarning::ParamTypeMismatch {
                            param: pr.0.clone(),
                            expected: format!("{param_type:?}"),
                            widget_kind: inp.kind.wire_name().to_string(),
                        });
                    }
                }
            }
        }
        Component::Plot(p) => {
            for item in &p.items {
                check_type_mismatches_in(item, params, warnings);
            }
        }
        Component::HConcat(c) | Component::VConcat(c) => {
            for item in &c.items {
                check_type_mismatches_in(item, params, warnings);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// filterBy validation
// ---------------------------------------------------------------------------

/// Collect all param/selection names that are created by `as:` bindings
/// on interactors, input widgets and legends (implicit param creation in
/// Mosaic), in the order the file binds them.
fn collect_as_bound_names(spec: &Spec) -> IndexSet<String> {
    let mut names = IndexSet::new();
    if let Some(root) = &spec.root {
        collect_as_names(root, &mut names);
    }
    names
}

fn collect_as_names(component: &Component, names: &mut IndexSet<String>) {
    match component {
        Component::Interactor(i) => {
            if let Some(ValueOrParamRef::Param(pr)) = i.options.get("as") {
                names.insert(pr.0.clone());
            }
            if let Some((axes, _)) = PanAxes::from_interactor_kind(i.kind) {
                for (key, active) in [("x", axes.moves_x()), ("y", axes.moves_y())] {
                    if active {
                        if let Some(ValueOrParamRef::Param(pr)) = i.options.get(key) {
                            names.insert(pr.0.clone());
                        }
                    }
                }
            }
        }
        Component::Input(inp) => {
            if let Some(ref pr) = inp.as_param {
                names.insert(pr.0.clone());
            }
        }
        // A legend makes the selection it names, as an interaction does.
        Component::Legend(l) => {
            if let Some(ValueOrParamRef::Param(pr)) = l.options.get("as") {
                names.insert(pr.0.clone());
            }
        }
        Component::Plot(p) => {
            for item in &p.items {
                collect_as_names(item, names);
            }
        }
        Component::HConcat(c) | Component::VConcat(c) => {
            for item in &c.items {
                collect_as_names(item, names);
            }
        }
        _ => {}
    }
}

/// The selections an `as:` makes without a `params:` entry and that a mark or
/// an input filters by, in the order the file binds them. One a highlight
/// alone reads is left out: it dims rows and filters none.
#[must_use]
pub fn undeclared_filter_selections(spec: &Spec) -> Vec<String> {
    let bound = collect_as_bound_names(spec);
    let known: HashSet<String> = bound.iter().cloned().collect();
    let mut filtered = SelectionSubscriberGraph::new();
    if let Some(root) = &spec.root {
        collect_selection_subscribers(root, "root", &known, &mut filtered);
    }
    bound
        .into_iter()
        .filter(|name| !spec.params.contains_key(name) && filtered.contains_key(name))
        .collect()
}

/// Check that no `filterBy` in the component tree names a plain value. A name
/// `params:` does not declare is a selection the file creates by naming it, which
/// holds nothing until something publishes to it.
///
/// Returns `Err` on the first `filterBy` that names a value.
pub fn validate_filter_by_refs(spec: &Spec) -> Result<(), ParseError> {
    if let Some(root) = &spec.root {
        validate_filter_by_in(root, &spec.params, "root")?;
    }
    Ok(())
}

fn validate_filter_by_in(
    component: &Component,
    params: &IndexMap<String, ParamNode>,
    path: &str,
) -> Result<(), ParseError> {
    match component {
        Component::Mark(m) => {
            if let Some(crate::ast::MarkData::From {
                filter_by: Some(pr),
                ..
            }) = &m.data
            {
                check_filter_by_ref(
                    &pr.0,
                    params,
                    &format!("{path}/mark[{}].data.filterBy", m.kind.wire_name()),
                )?;
            }
            // Also check filterBy in mark options (direct mark-level filterBy)
            if let Some(ValueOrParamRef::Param(pr)) = m.options.get("filterBy") {
                check_filter_by_ref(
                    &pr.0,
                    params,
                    &format!("{path}/mark[{}].filterBy", m.kind.wire_name()),
                )?;
            }
        }
        Component::Input(inp) => {
            if let Some(ref pr) = inp.filter_by {
                check_filter_by_ref(
                    &pr.0,
                    params,
                    &format!("{path}/input[{}].filterBy", inp.kind.wire_name()),
                )?;
            }
        }
        Component::Interactor(_) => {
            // Interactors don't have filterBy in the standard model
        }
        Component::Plot(p) => {
            for (i, item) in p.items.iter().enumerate() {
                validate_filter_by_in(item, params, &format!("{path}/plot[{i}]"))?;
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                validate_filter_by_in(item, params, &format!("{path}/hconcat[{i}]"))?;
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                validate_filter_by_in(item, params, &format!("{path}/vconcat[{i}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_filter_by_ref(
    name: &str,
    params: &IndexMap<String, ParamNode>,
    path: &str,
) -> Result<(), ParseError> {
    // If it's a declared value param, that's a type error.
    if let Some(ParamNode::Value(_)) = params.get(name) {
        return Err(ParseError::SchemaViolation {
            path: path.to_string(),
            detail: format!(
                "filterBy references value param `{name}`, but filterBy requires a selection"
            ),
            span: None,
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Cross-filter column reachability validation
// ---------------------------------------------------------------------------

/// A selection PRODUCER's column contribution: the stable plot-node path of the
/// contributing plot, and the SQL column the clause it dispatches constrains.
struct ProducerColumn {
    /// Plot-node identity of the contributor (self-exclusion key).
    plot: String,
    /// The column the dispatched clause targets.
    column: String,
}

/// One `filterBy` subscriber mark whose source schema is statically known.
struct InlineSubscriber {
    /// The mark's component path (the diagnostic's `mark` field).
    mark_path: String,
    /// Plot-node identity of the subscriber (self-exclusion key).
    plot: String,
    /// The selection name the mark filters by.
    selection: String,
    /// The columns the mark's inline source exposes (the projected alternatives).
    columns: Vec<String>,
}

/// Validate that no cross-filter targets a column a subscriber mark's source
/// cannot bind — the static half of a defence that keeps a raw DuckDB binder
/// error (`Referenced column … not found`) from being the first thing a user
/// sees when they brush.
///
/// A cross-filter carries a *column*, resolved from the producing plot's brush
/// (or legend) channel. Every mark that `filterBy`s that selection re-emits its
/// query with `WHERE <column> …`; if the mark's source does not expose that
/// column, DuckDB's binder rejects the query at interaction time. This check
/// makes that failure eager and legible for the cases it can PROVE.
///
/// # Soundness
///
/// The check fires only when the subscriber's source schema is fully known —
/// i.e. an **inline** (`data: [{…}]`) source, whose columns are the union of
/// its rows' keys (matching the `VALUES … AS t(cols)` view the SQL layer
/// builds). File, query, and remote sources have no statically-knowable schema, so a
/// cross-filter onto them is left to the runtime binder as an honest fallback
/// (never a false positive here).
///
/// It also fires only for a producer on a DIFFERENT plot than the subscriber. A
/// producer on the SAME plot as the subscriber is dropped by crossfilter
/// self-exclusion (a plot never filters itself), and a same-source same-plot
/// producer's column is a channel of that plot's own mark anyway — so scoping
/// to cross-plot contributions is both sound (a different-plot producer always
/// contributes, under every resolution) and complete for the failure this
/// guards.
///
/// A slider and a legend are the exceptions: neither spares any plot, so their
/// columns are checked against every subscriber, the legend's own plot
/// included.
///
/// Returns `Err` on the first violation, naming the mark, the column, and the
/// projected alternatives.
///
/// # Errors
///
/// [`ParseError::CrossfilterColumnUnprojected`] for the first cross-filter
/// whose column is provably absent from a subscriber mark's inline source.
pub fn validate_crossfilter_columns(spec: &Spec) -> Result<(), ParseError> {
    // Producer columns per selection, from brush interactors and bound legends.
    let mut producers: HashMap<String, Vec<ProducerColumn>> = HashMap::new();
    for b in build_brushable_bindings(spec) {
        let cols: Vec<&ChannelField> = match (&b.pick, b.kind) {
            // A plain value filters nothing by itself.
            (Some(pick), _) if pick.to_value => Vec::new(),
            (Some(pick), _) => pick.fields.iter().map(|f| &f.clause).collect(),
            (None, BrushKind::IntervalX) => b.channels.x.iter().collect(),
            (None, BrushKind::IntervalY) => b.channels.y.iter().collect(),
            (None, BrushKind::IntervalXY) => b.channels.x.iter().chain(&b.channels.y).collect(),
            // The clicked shape's rows are named by a column of the model, not
            // of a channel, so there is nothing here to check.
            (None, _) => Vec::new(),
        };
        // An expression's columns are not read out of its text, so whether a
        // subscriber exposes them is left to the runtime binder, as it is for
        // a source whose schema is not known here.
        for col in cols.into_iter().filter_map(ChannelField::column) {
            producers
                .entry(b.selection.clone())
                .or_default()
                .push(ProducerColumn {
                    plot: b.parent_plot.0.clone(),
                    column: col.to_string(),
                });
        }
    }
    // Legend producers publish an equality on the column their plot draws on
    // the legend's channel. A legend spares nothing, so it is entered under its
    // contributor name, which is no plot's path: the self-exclusion test below
    // never drops it, and a mark of the legend's own plot is checked too.
    // `build_legend_bindings` pushes binding warnings; they are already emitted
    // by the `analyse_spec` call, so a throwaway sink is correct here.
    //
    // A legend over a plot with no marks compares a placeholder name no
    // source is asked to hold, so it is left out: the file opens as it does
    // in Mosaic, where the clause is refused only once it is published.
    let mut sink: Vec<ParseWarning> = Vec::new();
    for lb in build_legend_bindings(spec, &mut sink) {
        if lb.is_placeholder(spec) {
            continue;
        }
        producers
            .entry(lb.selection.clone())
            .or_default()
            .push(ProducerColumn {
                plot: lb.contributor.0.clone(),
                column: lb.column.clone(),
            });
    }
    // Pan/zoom producers publish interval predicates on their `x:` / `y:`
    // selections over `xfield`/`yfield` or the prior mark's channel column.
    for pz in build_pan_zoom_bindings(spec) {
        for (sel, field) in [
            (&pz.x_selection, &pz.x_field),
            (&pz.y_selection, &pz.y_field),
        ] {
            if let (Some(sel), Some(col)) = (sel, field.as_ref().and_then(ChannelField::column)) {
                producers
                    .entry(sel.clone())
                    .or_default()
                    .push(ProducerColumn {
                        plot: pz.parent_plot.0.clone(),
                        column: col.to_string(),
                    });
            }
        }
    }
    // Interval sliders dispatch an interval over their OWN `column:`, which is
    // not any plot's channel — so `build_brushable_bindings` above cannot see
    // it, and before this a typo'd `column:` reached the user as a chart that
    // never filtered under a handle that said it did. Its contributor path
    // ends `/input[slider]`, which `plot_node_path` can never produce, so the
    // self-exclusion test below never drops it: a slider filters every
    // subscriber, including a plot that declares it as a child.
    for slider in build_interval_sliders(spec, &mut sink) {
        producers
            .entry(slider.selection.clone())
            .or_default()
            .push(ProducerColumn {
                plot: slider.path.0.clone(),
                column: slider.column.clone(),
            });
    }
    if producers.is_empty() {
        return Ok(());
    }

    // Subscriber marks whose inline source schema is statically known.
    let mut subscribers: Vec<InlineSubscriber> = Vec::new();
    if let Some(root) = &spec.root {
        collect_inline_filter_by_marks(root, "root", spec, &mut subscribers);
    }

    // First provably-unbindable (producer column ∉ subscriber schema) pair wins.
    for sub in &subscribers {
        let Some(contributors) = producers.get(&sub.selection) else {
            continue;
        };
        for pc in contributors {
            // A same-plot producer is self-excluded (crossfilter) or its column
            // is the plot's own channel — never a cross-plot binder failure.
            if pc.plot == sub.plot {
                continue;
            }
            if !sub.columns.iter().any(|c| c == &pc.column) {
                return Err(ParseError::CrossfilterColumnUnprojected {
                    mark: sub.mark_path.clone(),
                    column: pc.column.clone(),
                    alternatives: sub.columns.clone(),
                    span: None,
                });
            }
        }
    }
    Ok(())
}

/// Walk the component tree collecting every `filterBy` mark whose `from:` source
/// is an inline-rows source, recording the columns that source exposes.
fn collect_inline_filter_by_marks(
    component: &Component,
    path: &str,
    spec: &Spec,
    out: &mut Vec<InlineSubscriber>,
) {
    match component {
        Component::Mark(m) => {
            let mark_path = format!("{path}/mark[{}]", m.kind.wire_name());
            // Source + filterBy selection, mirroring `validate_filter_by_refs`:
            // the selection may sit on `data.filterBy` or a mark-level
            // `filterBy` option, but the source always comes from `data.from`.
            let Some(crate::ast::MarkData::From {
                source, filter_by, ..
            }) = &m.data
            else {
                return;
            };
            let selection = filter_by.as_ref().map(|pr| pr.0.clone()).or_else(|| {
                match m.options.get("filterBy") {
                    Some(ValueOrParamRef::Param(pr)) => Some(pr.0.clone()),
                    _ => None,
                }
            });
            let Some(selection) = selection else {
                return;
            };
            if let Some(columns) = inline_source_columns(spec, source) {
                out.push(InlineSubscriber {
                    plot: plot_node_path(&mark_path).to_string(),
                    mark_path,
                    selection,
                    columns,
                });
            }
        }
        Component::Plot(p) => {
            for (i, item) in p.items.iter().enumerate() {
                collect_inline_filter_by_marks(item, &format!("{path}/plot[{i}]"), spec, out);
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_inline_filter_by_marks(item, &format!("{path}/hconcat[{i}]"), spec, out);
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_inline_filter_by_marks(item, &format!("{path}/vconcat[{i}]"), spec, out);
            }
        }
        _ => {}
    }
}

/// The columns an inline-rows data source exposes, or `None` when the named
/// source is not inline (schema not statically knowable) or is malformed.
///
/// Mirrors the SQL layer's inline-view construction (`inline_rows_table`):
/// object rows take the union of keys across their rows in first-seen insertion
/// order (`inline_crossfilter_validation_unions_keys_across_heterogeneous_rows`);
/// array rows synthesise `c0, c1, …`. Mixed row shapes, zero-column rows, or
/// scalar rows are malformed (the SQL layer errors on them) and yield `None`
/// here — no schema to check against.
fn inline_source_columns(spec: &Spec, source: &str) -> Option<Vec<String>> {
    let ds = spec.data.get(source)?;
    let crate::ast::DataSourceKind::InlineRows(rows) = &ds.kind else {
        return None;
    };
    // A `select:` is SQL, so what it leaves is for DuckDB to say.
    if ds.extras.contains_key("select") {
        return None;
    }
    match rows.first()? {
        SpecValue::Object(_) => {
            let mut cols: Vec<String> = Vec::new();
            for row in rows {
                let SpecValue::Object(obj) = row else {
                    return None;
                };
                for k in obj.keys() {
                    if !cols.iter().any(|existing| existing == k) {
                        cols.push(k.clone());
                    }
                }
            }
            (!cols.is_empty()).then_some(cols)
        }
        SpecValue::Array(first) => {
            let width = first.len();
            if width == 0 {
                return None;
            }
            if !rows
                .iter()
                .all(|r| matches!(r, SpecValue::Array(a) if a.len() == width))
            {
                return None;
            }
            Some((0..width).map(|i| format!("c{i}")).collect())
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Interval sliders
// ---------------------------------------------------------------------------

/// One spec-declared **selection slider**: an `input: slider` node carrying
/// `select: interval` (or `intervalX`/`intervalY`/`intervalXY`/`point`), whose
/// handle pushes a clause over `field:` (or `column:`) into the selection named
/// by `as:`.
///
/// This lives here rather than in the shell because two things need the same
/// answer and must not derive it twice. The shell builds a widget from it; the
/// cross-filter column check needs the `column:` it will filter on, and could
/// not see it while the collection lived downstream of analysis — which is
/// exactly why a typo'd `column:` used to reach the user as a chart that never
/// filtered under a handle that said it did.
#[derive(Debug, Clone, PartialEq)]
pub struct IntervalSlider {
    /// The widget's own component path, with an `input[slider]` leaf.
    ///
    /// The leaf is load-bearing: it is the contributor identity crossfilter
    /// self-exclusion compares RAW against [`plot_node_path`] of each
    /// subscriber mark, and that function's output always ends at a `/plot[i]`
    /// boundary or a `/mark[…]` leaf — so it can never equal this. A slider
    /// has no picture of its own to spare, so it must filter every subscriber
    /// including a plot that declares it as a child.
    pub path: ComponentPath,
    /// The selection it contributes to (`as: $window` → `"window"`).
    pub selection: String,
    /// The column the pushed clause is over (`field:` if given, else `column:`).
    pub column: String,
    /// The source table (`from:`) when the slider's range can be read from data.
    pub from: Option<crate::ast::TableSource>,
    /// The column in `from:` whose min/max sets the range (`column:`).
    pub source_column: Option<String>,
    /// Optional `filterBy:` selection filtering the range query.
    pub filter_by: Option<String>,
    /// The widget's `label:`, when it declared one.
    pub label: Option<String>,
    /// The interval's fixed lower bound (`min:`), or `None` when read from data.
    pub min: Option<f64>,
    /// The upper bound (`max:`), or `None` when read from data.
    pub max: Option<f64>,
    /// The widget's `step:` (`None` = continuous or 1/500th of data range).
    pub step: Option<f64>,
    /// The handle's initial value as the spec declared it (`value:`).
    pub value: Option<f64>,
    /// `true` when `select: point` (equality clause), `false` for an interval clause.
    pub is_point: bool,
}

/// Every selection slider the spec declares, and a warning for every node that
/// asked for one and lacks both a literal range and a data source (`from:` +
/// `column:`) to derive one from.
pub fn build_interval_sliders(
    spec: &Spec,
    warnings: &mut Vec<ParseWarning>,
) -> Vec<IntervalSlider> {
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_interval_sliders(root, &spec.params, "root", &mut out, warnings);
    }
    out
}

/// Walk `component`, appending one slider per selection slider found.
///
/// The path scheme is [`crate::analysis::plot_node_path`]'s address space —
/// each container contributes `/<container>[i]` per item — so the paths this
/// produces are comparable with the mark paths self-exclusion tests them
/// against.
fn collect_interval_sliders(
    component: &Component,
    params: &IndexMap<String, ParamNode>,
    path: &str,
    out: &mut Vec<IntervalSlider>,
    warnings: &mut Vec<ParseWarning>,
) {
    match component {
        Component::Input(node) if node.kind == InputKind::Slider => {
            let literal = |key: &str| match node.options.get(key) {
                Some(ValueOrParamRef::Value(v)) => Some(v),
                _ => None,
            };
            let number = |key: &str| match literal(key) {
                Some(SpecValue::Integer(i)) => Some(*i as f64),
                Some(SpecValue::Float(f)) => Some(*f),
                _ => None,
            };
            let text = |key: &str| match literal(key) {
                Some(SpecValue::String(s)) => Some(s.clone()),
                _ => None,
            };
            let Some(is_point) = slider_selection_mode_in(node, params) else {
                return;
            };
            // Do not build a selection slider targeting a declared scalar param.
            if let Some(ParamNode::Value(_)) = node.as_param.as_ref().and_then(|p| params.get(&p.0))
            {
                return;
            }
            let widget_path = ComponentPath(format!("{path}/input[slider]"));
            let selection = node.as_param.as_ref().map(|p| p.0.clone());
            let source_column = text("column");
            let field = text("field").or_else(|| source_column.clone());
            let min = number("min");
            let max = number("max");
            let from = crate::ast::TableSource::from_input(node);
            let has_data_range = from.is_some() && source_column.is_some();

            let mut missing: Vec<String> = Vec::new();
            if selection.is_none() {
                missing.push("as".to_string());
            }
            if field.is_none() {
                missing.push("column".to_string());
            }
            if !has_data_range {
                if min.is_none() {
                    missing.push("min".to_string());
                }
                if max.is_none() {
                    missing.push("max".to_string());
                }
            }
            if !missing.is_empty() {
                warnings.push(ParseWarning::IntervalSliderIncomplete {
                    path: widget_path.0,
                    missing,
                });
                return;
            }
            let (Some(selection), Some(column)) = (selection, field) else {
                return;
            };
            out.push(IntervalSlider {
                path: widget_path,
                selection,
                column,
                from,
                source_column,
                filter_by: node.filter_by.as_ref().map(|p| p.0.clone()),
                label: text("label"),
                min,
                max,
                step: number("step"),
                value: number("value"),
                is_point,
            });
        }
        Component::Plot(node) => {
            for (i, item) in node.items.iter().enumerate() {
                collect_interval_sliders(item, params, &format!("{path}/plot[{i}]"), out, warnings);
            }
        }
        Component::HConcat(node) => {
            for (i, item) in node.items.iter().enumerate() {
                collect_interval_sliders(
                    item,
                    params,
                    &format!("{path}/hconcat[{i}]"),
                    out,
                    warnings,
                );
            }
        }
        Component::VConcat(node) => {
            for (i, item) in node.items.iter().enumerate() {
                collect_interval_sliders(
                    item,
                    params,
                    &format!("{path}/vconcat[{i}]"),
                    out,
                    warnings,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Interactor binding validation
// ---------------------------------------------------------------------------

/// An interactor's write binding to a named selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractorBinding {
    /// Component path of the interactor.
    pub path: ComponentPath,
    /// The selection name it writes to.
    pub selection: String,
}

/// Validate interactor `as:` bindings and collect warnings for missing or
/// non-selection targets.
///
/// An undeclared target is a selection the interactor makes, as it is in
/// Mosaic, so it is missing only when no mark or input filters by it and no
/// highlight reads it: then the name is most likely misspelt.
pub fn validate_interactor_bindings(spec: &Spec) -> Vec<ParseWarning> {
    let mut warnings = Vec::new();
    if let Some(root) = &spec.root {
        validate_interactor_bindings_in(root, &spec.params, "root", &mut warnings);
    }
    let subscribers = build_selection_subscriber_graph(spec);
    warnings.retain(|warning| match warning {
        ParseWarning::InteractorBindingMissing { name } => {
            subscribers.get(name).is_none_or(Vec::is_empty)
                && !spec
                    .root
                    .as_ref()
                    .is_some_and(|root| highlight_names(root, name) || pan_zoom_names(root, name))
        }
        _ => true,
    });
    warnings
}

/// Whether a plot's pan/zoom interactor names `selection` on an active axis.
fn pan_zoom_names(component: &Component, selection: &str) -> bool {
    match component {
        Component::Interactor(i) => {
            PanAxes::from_interactor_kind(i.kind).is_some_and(|(axes, _)| {
                [("x", axes.moves_x()), ("y", axes.moves_y())]
                    .into_iter()
                    .any(|(key, active)| {
                        active
                            && matches!(
                                i.options.get(key),
                                Some(ValueOrParamRef::Param(pr)) if pr.0 == selection
                            )
                    })
            })
        }
        Component::Plot(p) => p.items.iter().any(|c| pan_zoom_names(c, selection)),
        Component::HConcat(c) | Component::VConcat(c) => {
            c.items.iter().any(|c| pan_zoom_names(c, selection))
        }
        _ => false,
    }
}

/// Whether a plot's `highlight` names `selection`, whether or not the plot has
/// a mark that can dim for it. A name a highlight reads is not misspelt, which
/// is what this answers. Whether the highlight can act is a separate check, and
/// one that warns of aggregating marks and not of a plain line.
fn highlight_names(component: &Component, selection: &str) -> bool {
    match component {
        Component::Plot(p) => {
            plot_highlight_by(&p.items).is_some_and(|by| by.0 == selection)
                || p.items.iter().any(|c| highlight_names(c, selection))
        }
        Component::HConcat(c) => c.items.iter().any(|c| highlight_names(c, selection)),
        Component::VConcat(c) => c.items.iter().any(|c| highlight_names(c, selection)),
        _ => false,
    }
}

fn validate_interactor_bindings_in(
    component: &Component,
    params: &IndexMap<String, ParamNode>,
    path: &str,
    warnings: &mut Vec<ParseWarning>,
) {
    match component {
        Component::Interactor(i) => {
            if let Some(ValueOrParamRef::Param(pr)) = i.options.get("as") {
                match params.get(&pr.0) {
                    None => {
                        warnings
                            .push(ParseWarning::InteractorBindingMissing { name: pr.0.clone() });
                    }
                    // A nearest pick sets a plain value to what it picks.
                    Some(ParamNode::Value(_))
                        if matches!(
                            BrushKind::from_interactor_kind(i.kind),
                            Some(BrushKind::Nearest(_))
                        ) => {}
                    Some(ParamNode::Value(_)) => {
                        warnings.push(ParseWarning::InteractorBindingNonSelection {
                            name: pr.0.clone(),
                        });
                    }
                    Some(ParamNode::Selection(_)) => {} // valid
                }
            }
            if let Some((axes, _)) = PanAxes::from_interactor_kind(i.kind) {
                for (key, active) in [("x", axes.moves_x()), ("y", axes.moves_y())] {
                    if !active {
                        continue;
                    }
                    if let Some(ValueOrParamRef::Param(pr)) = i.options.get(key) {
                        if matches!(params.get(&pr.0), Some(ParamNode::Value(_))) {
                            warnings.push(ParseWarning::InteractorBindingNonSelection {
                                name: pr.0.clone(),
                            });
                        }
                    }
                }
            }
        }
        Component::Plot(p) => {
            warn_missing_pick_channels(p, params, path, warnings);
            for (i, item) in p.items.iter().enumerate() {
                validate_interactor_bindings_in(
                    item,
                    params,
                    &format!("{path}/plot[{i}]"),
                    warnings,
                );
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                validate_interactor_bindings_in(
                    item,
                    params,
                    &format!("{path}/hconcat[{i}]"),
                    warnings,
                );
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                validate_interactor_bindings_in(
                    item,
                    params,
                    &format!("{path}/vconcat[{i}]"),
                    warnings,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Undrawn scales
// ---------------------------------------------------------------------------

/// The ordinal scale names Plot gives a position axis. A bar or a cell draws
/// its band axis as one whatever the file writes there, so on that axis they
/// are drawn, not undrawn.
const ORDINAL_SCALES: [&str; 3] = ["band", "ordinal", "point"];

/// Whether a mark in `plot` draws `axis` as bands of a plain column
/// ([`crate::vocab::MarkKind::band_channels`]).
fn bands_axis(plot: &crate::ast::PlotNode, axis: crate::layout::PlotAxis) -> bool {
    use crate::ast::{Component, SpecValue, ValueOrParamRef};
    let wire = match axis {
        crate::layout::PlotAxis::X => "x",
        crate::layout::PlotAxis::Y => "y",
    };
    plot.items.iter().any(|item| match item {
        Component::Mark(mark) => {
            mark.kind.band_channels().contains(&wire)
                && matches!(
                    mark.options.get(wire),
                    Some(ValueOrParamRef::Value(SpecValue::String(_)))
                )
        }
        _ => false,
    })
}

/// Name each plot axis whose file asks for a scale this build does not draw.
///
/// `band`, `ordinal` and `point` on an axis a bar or a cell bands are drawn as
/// that band and are not named.
/// Asks [`crate::layout::read_plot_scales_in`] — the reading the drawn scale is
/// taken from — over each plot as built, so a `$param` is read through its
/// declared value and a `plotDefaults:` scale is named at each plot that
/// inherits it and so draws linear. An axis the file leaves on the default, or
/// sets to a scale this build draws, says nothing.
#[must_use]
pub fn check_undrawn_scales(spec: &Spec) -> Vec<ParseWarning> {
    use crate::layout::PlotAxis;
    use crate::layout::{chart_label, collect_plot_nodes, plot_scale_key, read_plot_scales_in};

    let mut warnings = Vec::new();
    let plots = collect_plot_nodes(spec);
    let total = plots.len();
    for (index, (_, plot)) in plots.iter().enumerate() {
        let readings = read_plot_scales_in(plot, &spec.params);
        for axis in [PlotAxis::X, PlotAxis::Y] {
            let (Some(attribute), Some(value)) =
                (plot_scale_key(axis), readings.axis(axis).undrawn())
            else {
                continue;
            };
            let banded = bands_axis(plot, axis);
            if ORDINAL_SCALES.contains(&value) && banded {
                continue;
            }
            warnings.push(ParseWarning::UndrawnScale {
                attribute: attribute.to_string(),
                value: value.to_string(),
                plot: chart_label(index, total, plot),
                banded,
            });
        }
    }
    warnings
}

// ---------------------------------------------------------------------------
// Axis ends that are not two numbers
// ---------------------------------------------------------------------------

/// Name each plot whose `xDomain`, `yDomain` or `xyDomain` holds a value that
/// is not two numbers with the low end first.
///
/// Asks [`crate::layout::read_domains_in`] — the reading the pinned ends are
/// taken from — over each plot as built, so a `$param` is read through its
/// declared value and a `plotDefaults:` domain is named at each plot that
/// inherits it. A key that fixes ends, `Fixed`, a `null` and a `$param` that
/// holds no value raise no warning. `xyDomain` is named once for a plot, however
/// many axes it landed on.
#[must_use]
pub fn check_unread_axis_ends(spec: &Spec) -> Vec<ParseWarning> {
    use crate::layout::{chart_label, collect_plot_nodes, read_domains_in, DomainReading};

    let mut warnings = Vec::new();
    let plots = collect_plot_nodes(spec);
    let total = plots.len();
    for (index, (_, plot)) in plots.iter().enumerate() {
        let readings = read_domains_in(plot, &spec.params);
        let mut named: Vec<(&str, &str)> = Vec::new();
        for reading in [&readings.x, &readings.y] {
            let DomainReading::Refused { key, value } = reading else {
                continue;
            };
            if named.contains(&(*key, value.as_str())) {
                continue;
            }
            named.push((key, value));
            warnings.push(ParseWarning::UnreadAxisEnds {
                attribute: (*key).to_string(),
                value: value.clone(),
                plot: chart_label(index, total, plot),
            });
        }
    }
    warnings
}

// ---------------------------------------------------------------------------
// Selection subscriber graph
// ---------------------------------------------------------------------------

/// Map from selection name to component paths that subscribe via filterBy.
pub type SelectionSubscriberGraph = HashMap<String, Vec<ComponentPath>>;

/// Build the selection subscriber graph — only tracks filterBy subscriptions
/// to selection params (distinct from the general subscriber graph).
/// Recognizes both declared selections and interactor-created implicit selections.
pub fn build_selection_subscriber_graph(spec: &Spec) -> SelectionSubscriberGraph {
    let mut graph: SelectionSubscriberGraph = HashMap::new();

    // Seed with declared selections.
    for (name, node) in &spec.params {
        if matches!(node, ParamNode::Selection(_)) {
            graph.entry(name.clone()).or_default();
        }
    }

    // Seed with as:-bound names (interactors and inputs create implicit selections).
    for name in collect_as_bound_names(spec) {
        graph.entry(name).or_default();
    }

    // Walk component tree collecting filterBy refs that target known selections.
    let known_selections: HashSet<String> = graph.keys().cloned().collect();
    if let Some(root) = &spec.root {
        collect_selection_subscribers(root, "root", &known_selections, &mut graph);
        // a `highlight, by: $sel` interactor makes its plot's
        // honouring marks subscribers to `$sel` too — a selection change must
        // re-query them (to re-project `__bf_selected`), not just the filterBy
        // subscribers. Registered after the filterBy walk so both sets compose.
        collect_highlight_subscribers(root, "root", &known_selections, &mut graph);
    }

    // A clause given to a selection reaches each one that includes it, so
    // their subscribers are its own too.
    let direct = graph.clone();
    for (name, subscribers) in &mut graph {
        for holder in crate::ast::selections_holding(&spec.params, name) {
            for path in direct.get(&holder).into_iter().flatten() {
                if !subscribers.contains(path) {
                    subscribers.push(path.clone());
                }
            }
        }
    }

    graph
}

fn collect_selection_subscribers(
    component: &Component,
    path: &str,
    known_selections: &HashSet<String>,
    graph: &mut SelectionSubscriberGraph,
) {
    match component {
        Component::Mark(m) => {
            let mark_path = format!("{path}/mark[{}]", m.kind.wire_name());
            // Mark data filterBy
            if let Some(crate::ast::MarkData::From {
                filter_by: Some(pr),
                ..
            }) = &m.data
            {
                if known_selections.contains(&pr.0) {
                    graph
                        .entry(pr.0.clone())
                        .or_default()
                        .push(ComponentPath(mark_path.clone()));
                }
            }
            // Direct mark-level filterBy
            if let Some(ValueOrParamRef::Param(pr)) = m.options.get("filterBy") {
                if known_selections.contains(&pr.0) {
                    graph
                        .entry(pr.0.clone())
                        .or_default()
                        .push(ComponentPath(mark_path));
                }
            }
        }
        Component::Input(inp) => {
            if let Some(ref pr) = inp.filter_by {
                if known_selections.contains(&pr.0) {
                    graph
                        .entry(pr.0.clone())
                        .or_default()
                        .push(ComponentPath(format!(
                            "{path}/input[{}]",
                            inp.kind.wire_name()
                        )));
                }
            }
        }
        Component::Plot(p) => {
            for (i, item) in p.items.iter().enumerate() {
                collect_selection_subscribers(
                    item,
                    &format!("{path}/plot[{i}]"),
                    known_selections,
                    graph,
                );
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_selection_subscribers(
                    item,
                    &format!("{path}/hconcat[{i}]"),
                    known_selections,
                    graph,
                );
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_selection_subscribers(
                    item,
                    &format!("{path}/vconcat[{i}]"),
                    known_selections,
                    graph,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Interactor bindings graph
// ---------------------------------------------------------------------------

/// Build the list of interactor-to-selection bindings.
pub fn build_interactor_bindings(spec: &Spec) -> Vec<InteractorBinding> {
    let mut bindings = Vec::new();
    if let Some(root) = &spec.root {
        collect_interactor_bindings(root, "root", &mut bindings);
    }
    bindings
}

fn collect_interactor_bindings(
    component: &Component,
    path: &str,
    bindings: &mut Vec<InteractorBinding>,
) {
    match component {
        Component::Interactor(i) => {
            if let Some(ValueOrParamRef::Param(pr)) = i.options.get("as") {
                bindings.push(InteractorBinding {
                    path: ComponentPath(format!("{path}/interactor[{}]", i.kind.wire_name())),
                    selection: pr.0.clone(),
                });
            }
            if let Some((axes, _)) = PanAxes::from_interactor_kind(i.kind) {
                for (key, active) in [("x", axes.moves_x()), ("y", axes.moves_y())] {
                    if active {
                        if let Some(ValueOrParamRef::Param(pr)) = i.options.get(key) {
                            bindings.push(InteractorBinding {
                                path: ComponentPath(format!(
                                    "{path}/interactor[{}]",
                                    i.kind.wire_name()
                                )),
                                selection: pr.0.clone(),
                            });
                        }
                    }
                }
            }
        }
        Component::Plot(p) => {
            for (i, item) in p.items.iter().enumerate() {
                collect_interactor_bindings(item, &format!("{path}/plot[{i}]"), bindings);
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_interactor_bindings(item, &format!("{path}/hconcat[{i}]"), bindings);
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_interactor_bindings(item, &format!("{path}/vconcat[{i}]"), bindings);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Brushable interactor bindings
// ---------------------------------------------------------------------------

/// The kind of gesture a brush, click, hover or region interactor draws. Lives
/// in `brightfield-spec` so [`SpecAnalysis`] can name each variant in
/// `brushable_bindings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrushKind {
    /// X-only interval brush (intervalX).
    IntervalX,
    /// Y-only interval brush (intervalY).
    IntervalY,
    /// 2D interval brush (intervalXY).
    IntervalXY,
    /// Point selection over the channels the file names (`toggle`), or over `z`
    /// or the colour (`toggleZ`, `toggleColor`).
    Point,
    /// X-channel point selection (toggleX): `x = <clicked value>`.
    PointX,
    /// Y-channel point selection (toggleY): `y = <clicked value>`.
    PointY,
    /// A click on a shape (`toggle` on a plot holding a `geo` mark): the rows
    /// of the clicked shape. Which column those rows are named by is not a
    /// channel of the plot; the window reads it from the Protocol's model.
    Shape,
    /// The row nearest a resting pointer (`nearest`, `nearestX`, `nearestY`).
    Nearest(Along),
    /// The drawn elements a swept rectangle touches (`region`).
    Region,
}

/// The axis a nearest-point pick reads along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Along {
    /// Along x: y only chooses between rows at the same place on it.
    X,
    /// Along y: x only chooses between rows at the same place on it.
    Y,
    /// Both axes alike.
    Both,
}

impl BrushKind {
    /// Map an `InteractorKind` to the gesture that drives it. Returns `None` for
    /// Highlight, which reads a selection, and for Pan*.
    ///
    /// A `toggle` with no `channels` on a plot that draws shapes is
    /// [`Self::Shape`] instead, which [`build_brushable_bindings`] settles from
    /// the plot.
    #[must_use]
    pub fn from_interactor_kind(kind: InteractorKind) -> Option<Self> {
        match kind {
            InteractorKind::IntervalX => Some(Self::IntervalX),
            InteractorKind::IntervalY => Some(Self::IntervalY),
            InteractorKind::IntervalXY => Some(Self::IntervalXY),
            InteractorKind::ToggleX => Some(Self::PointX),
            InteractorKind::ToggleY => Some(Self::PointY),
            InteractorKind::Toggle | InteractorKind::ToggleZ | InteractorKind::ToggleColor => {
                Some(Self::Point)
            }
            InteractorKind::Nearest => Some(Self::Nearest(Along::Both)),
            InteractorKind::NearestX => Some(Self::Nearest(Along::X)),
            InteractorKind::NearestY => Some(Self::Nearest(Along::Y)),
            InteractorKind::Region => Some(Self::Region),
            _ => None,
        }
    }

    /// Whether the gesture reads the elements a mark drew, so its binding
    /// carries a [`PickSource`].
    #[must_use]
    pub fn picks_elements(self) -> bool {
        matches!(
            self,
            Self::Point | Self::PointX | Self::PointY | Self::Nearest(_) | Self::Region
        )
    }
}

/// What a click, a hover or a region reads from the elements a mark drew.
#[derive(Debug, Clone, PartialEq)]
pub struct PickSource {
    /// Component path of the mark it acts on: the nearest one before the
    /// interactor in the file that has every channel it names.
    pub mark: ComponentPath,
    /// The earlier marks of the plot that draw the same columns on the same
    /// channels, nearest first. A click on one of them, such as the whole bar
    /// drawn behind its filtered part, chooses the value that `mark` would give.
    pub behind: Vec<ComponentPath>,
    /// What is published, one for each channel.
    pub fields: Vec<PickField>,
    /// How many pixels from the pointer a nearest row may lie (`maxRadius`).
    pub max_radius: f64,
    /// The `as:` names a plain value, which is set to what is picked. A
    /// selection is given a clause instead.
    pub to_value: bool,
    /// A region's `brush:` style, as written.
    pub brush: Option<SpecValue>,
}

/// One value a pick publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickField {
    /// The column of the mark's own rows the value is read from.
    pub column: String,
    /// What the clause compares with it: that column, or the entry of `fields:`
    /// that takes its place.
    pub clause: ChannelField,
}

/// How far a nearest pick reaches when the file does not say, in pixels.
const NEAREST_REACH: f64 = 40.0;

/// The options a channel name is read from, in order: `color` is either of the
/// two channels that carry one, and an axis may be drawn as an interval.
fn channel_options(channel: &str) -> Vec<&str> {
    match channel {
        "color" => vec!["color", "fill", "stroke"],
        "x" => vec!["x", "x1", "x2"],
        "y" => vec!["y", "y1", "y2"],
        other => vec![other],
    }
}

/// What `mark` draws on `channel`, or `None` where the channel is not set or is
/// set to something a clause cannot compare. A computed channel is read from the
/// column it is returned in and compared by its own SQL, when each row of the
/// source has a value of it; a bin is a span and not a value, computed or not.
fn channel_field(mark: &Mark, channel: &str) -> Option<PickField> {
    let extra = match mark.options.get("channels") {
        Some(ValueOrParamRef::Value(SpecValue::Object(extra))) => Some(extra),
        _ => None,
    };
    channel_options(channel).into_iter().find_map(|option| {
        let value = match mark.options.get(option) {
            Some(ValueOrParamRef::Value(value)) => Some(value),
            Some(ValueOrParamRef::Param(_)) => None,
            None => extra.and_then(|extra| extra.get(option)),
        };
        match value? {
            SpecValue::String(name)
                if !(matches!(option, "color" | "fill" | "stroke")
                    && crate::vocab::is_colour_literal(name)) =>
            {
                Some(PickField {
                    column: name.clone(),
                    clause: ChannelField::Column(name.clone()),
                })
            }
            SpecValue::Transform(computed) if computed.as_bin().is_none() => {
                let clause = match &computed.expr {
                    ChannelExpr::Column(name) => ChannelField::Column(name.clone()),
                    expr if expr.is_row_level() => ChannelField::Expression(expr.to_sql()?),
                    _ => return None,
                };
                Some(PickField {
                    column: crate::transform::computed_column(option),
                    clause,
                })
            }
            _ => None,
        }
    })
}

/// Whether the rows `mark` is drawn from are grouped by `computed::grouped`,
/// as a mark with a computed channel and an aggregate is
/// (`a_pick_reads_the_channels_a_computed_mark_is_grouped_by`).
fn grouped_by_computed(mark: &Mark) -> bool {
    let holds = |found: fn(&SpecValue) -> bool| {
        mark.options
            .values()
            .any(|value| matches!(value, ValueOrParamRef::Value(value) if found(value)))
    };
    crate::transform::takes_aggregate(mark.kind, "y")
        && holds(|v| matches!(v, SpecValue::Transform(_)))
        && holds(|v| match v {
            SpecValue::Aggregate { .. } => true,
            SpecValue::Transform(computed) => computed.expr.aggregates(),
            _ => false,
        })
}

/// Whether `computed::grouped` returns `column` among the group keys of `mark`
/// (`a_pick_reads_no_column_a_computed_mark_leaves_out`).
fn computed_grouping_returns(
    mark: &Mark,
    column: &str,
    facets: &crate::layout::MarkFacets,
) -> bool {
    let kept_channel = mark.options.keys().any(|key| {
        key != "channels"
            && crate::transform::grouped_by_option(mark, key, facets)
            && channel_output(mark, key).is_some_and(|output| output.column == column)
    });
    if kept_channel {
        return true;
    }
    if !crate::transform::grouped_by_option(mark, "channels", facets) {
        return false;
    }
    matches!(
        mark.options.get("channels"),
        Some(ValueOrParamRef::Value(SpecValue::Object(extra)))
            if extra
                .values()
                .any(|value| matches!(value, SpecValue::String(name) if name == column))
    )
}

/// The channels whose columns the rows `mark` is drawn from are grouped by, or
/// `None` where the rows are not grouped. Grouped rows keep those columns and
/// drop the rest (`a_pick_reads_no_column_a_grouped_mark_leaves_out`).
///
/// A `geo` mark is taken to be ungrouped, because the one its shapes are
/// grouped by is found in the data and not in the file.
fn grouping_channels(mark: &Mark) -> Option<&'static [&'static str]> {
    let holds = |channel: &str, found: fn(&SpecValue) -> bool| matches!(mark.options.get(channel), Some(ValueOrParamRef::Value(value)) if found(value));
    let summed = |channel: &str| holds(channel, |v| matches!(v, SpecValue::Aggregate { .. }));
    let binned = |channel: &str| holds(channel, |v| matches!(v, SpecValue::Bin { .. }));
    match mark.kind {
        // A fitted line's rows are its coefficients, and a mesh or frame has none, so
        // none of them holds a row's place for a hover to find.
        MarkKind::RegressionX
        | MarkKind::RegressionY
        | MarkKind::Hexgrid
        | MarkKind::Frame
        | MarkKind::AxisX
        | MarkKind::AxisY
        | MarkKind::AxisFx
        | MarkKind::AxisFy
        | MarkKind::GridX
        | MarkKind::GridY
        | MarkKind::GridFx
        | MarkKind::GridFy => Some(&[]),
        MarkKind::ErrorbarX => Some(&["y"]),
        MarkKind::ErrorbarY => Some(&["x"]),
        kind if kind.draws_a_summary() => Some(&["x", "y"]),
        MarkKind::Rect | MarkKind::RectX | MarkKind::RectY => {
            (binned("x") || binned("y")).then_some(&["x", "y", "fill"])
        }
        MarkKind::Cell | MarkKind::CellX | MarkKind::CellY => summed("fill").then_some(&["x", "y"]),
        kind => kind
            .summary_axes()
            .iter()
            .any(|(value, _)| summed(value))
            .then_some(&["x", "y"]),
    }
}

/// What a click, hover or region reads for `channel` off a row of `mark`'s drawn
/// rows, or `None` where those rows do not hold it.
pub(crate) fn picked_field(
    mark: &Mark,
    channel: &str,
    facets: &crate::layout::MarkFacets,
) -> Option<PickField> {
    let field = channel_field(mark, channel)?;
    if grouped_by_computed(mark) {
        return computed_grouping_returns(mark, &field.column, facets).then_some(field);
    }
    let Some(channels) = grouping_channels(mark) else {
        return Some(field);
    };
    channels
        .iter()
        .any(|key| channel_output(mark, key).is_some_and(|output| output.column == field.column))
        .then_some(field)
}

/// The strings of a list option, or of one written as a single string.
fn names_option(interactor: &Interactor, key: &str) -> Option<Vec<String>> {
    match interactor.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::String(one)) => Some(vec![one.clone()]),
        ValueOrParamRef::Value(SpecValue::Array(all)) => all
            .iter()
            .map(|value| match value {
                SpecValue::String(name) => Some(name.clone()),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// The channels a pick publishes, or `None` when the file has to name them and
/// does not.
pub(crate) fn pick_channels(interactor: &Interactor) -> Option<Vec<String>> {
    let fixed = |names: &[&str]| Some(names.iter().map(ToString::to_string).collect());
    match interactor.kind {
        InteractorKind::ToggleX => fixed(&["x"]),
        InteractorKind::ToggleY => fixed(&["y"]),
        InteractorKind::ToggleZ => fixed(&["z"]),
        InteractorKind::ToggleColor => fixed(&["color"]),
        kind => names_option(interactor, "channels")
            .filter(|names| !names.is_empty())
            .or_else(|| match kind {
                InteractorKind::NearestX => fixed(&["x"]),
                InteractorKind::NearestY => fixed(&["y"]),
                InteractorKind::Nearest => fixed(&["x", "y"]),
                _ => None,
            }),
    }
}

/// What the interactor at `plot.items[at]`, in the plot at `path`, picks from.
/// `Err` names the channel that no mark it can pick from draws a column on.
fn pick_source(
    plot: &PlotNode,
    at: usize,
    interactor: &Interactor,
    path: &str,
    params: &IndexMap<String, ParamNode>,
) -> Result<PickSource, String> {
    let items = &plot.items;
    let channels = pick_channels(interactor).ok_or_else(|| "channels".to_string())?;
    // A nearest pick reads the rows' positions, and every other pick a drawn
    // element, which a mark that draws a summary has none of.
    let by_position = matches!(
        interactor.kind,
        InteractorKind::Nearest | InteractorKind::NearestX | InteractorKind::NearestY
    );
    let field = |mark: &Mark, channel: &String| {
        let facets = crate::layout::resolve_mark_facets(mark, plot);
        picked_field(mark, channel, &facets).filter(|_| by_position || !mark.kind.draws_a_summary())
    };
    let picked = |mark: &Mark| -> Option<Vec<PickField>> {
        channels.iter().map(|c| field(mark, c)).collect()
    };
    let (before, after) = items.split_at(at);
    let near_first = before.iter().enumerate().rev().chain(
        after
            .iter()
            .enumerate()
            .map(|(i, item)| (before.len() + i, item)),
    );
    let mut marks = near_first.filter_map(|(i, item)| match item {
        Component::Mark(mark) => Some((
            i,
            ComponentPath(format!("{path}/plot[{i}]/mark[{}]", mark.kind.wire_name())),
            picked(mark)?,
        )),
        _ => None,
    });
    let Some((mark_at, mark, mut picks)) = marks.next() else {
        let drawn = |channel: &String| {
            items
                .iter()
                .any(|item| matches!(item, Component::Mark(m) if field(m, channel).is_some()))
        };
        // Each may be drawn by some mark, and all of them by none.
        let missing = channels.iter().find(|c| !drawn(c)).unwrap_or(&channels[0]);
        return Err(missing.clone());
    };
    let behind = marks
        .filter(|(i, _, other)| *i < mark_at && *other == picks)
        .map(|(_, path, _)| path)
        .collect();
    // `fields:` takes the place of the channels' own columns in the clause.
    if let Some(fields) =
        names_option(interactor, "fields").filter(|fields| fields.len() == picks.len())
    {
        for (pick, name) in picks.iter_mut().zip(fields) {
            pick.clause = ChannelField::Column(name);
        }
    }
    Ok(PickSource {
        mark,
        behind,
        fields: picks,
        max_radius: match interactor.options.get("maxRadius") {
            Some(ValueOrParamRef::Value(SpecValue::Integer(n))) => *n as f64,
            Some(ValueOrParamRef::Value(SpecValue::Float(f))) => *f,
            _ => NEAREST_REACH,
        },
        to_value: matches!(
            interactor.options.get("as"),
            Some(ValueOrParamRef::Param(pr))
                if matches!(params.get(&pr.0), Some(ParamNode::Value(_)))
        ),
        brush: match interactor.options.get("brush") {
            Some(ValueOrParamRef::Value(style)) => Some(style.clone()),
            _ => None,
        },
    })
}

/// Whether the interactor is a click on a shape: a `toggle` that names no
/// channel, on a plot that draws a `geo` mark.
fn is_shape_toggle(items: &[Component], interactor: &Interactor) -> bool {
    interactor.kind == InteractorKind::Toggle
        && !interactor.options.contains_key("channels")
        && items
            .iter()
            .any(|item| matches!(item, Component::Mark(m) if m.kind == MarkKind::Geo))
}

/// A warning for each click, hover or region of `plot` that names a channel none
/// of its marks draws a column on, since it then has nothing to publish.
fn warn_missing_pick_channels(
    plot: &PlotNode,
    params: &IndexMap<String, ParamNode>,
    path: &str,
    warnings: &mut Vec<ParseWarning>,
) {
    if crate::layout::plot_is_split(plot) {
        return;
    }
    for (i, item) in plot.items.iter().enumerate() {
        let Component::Interactor(interactor) = item else {
            continue;
        };
        if is_shape_toggle(&plot.items, interactor)
            || !BrushKind::from_interactor_kind(interactor.kind)
                .is_some_and(BrushKind::picks_elements)
        {
            continue;
        }
        if let Err(channel) = pick_source(plot, i, interactor, path, params) {
            warnings.push(ParseWarning::InteractorChannelMissing {
                interactor: interactor.kind.wire_name().to_string(),
                channel,
            });
        }
    }
}

/// What a brush's coordinates on one axis compare against: a column of the
/// plot's source, or an expression over its columns.
///
/// Kept as two cases rather than one SQL string because each consumer spells a
/// column its own way — the shell's clauses quote it as an identifier, a
/// string adapter may write it bare — while an
/// expression is written the same way everywhere, and because matching a
/// committed clause back to the plot that drew it has to know which it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelField {
    /// A column, by name.
    Column(String),
    /// A SQL expression over the source's columns — a positional bin's
    /// `{sql: …}` operand, as written.
    Expression(String),
}

impl ChannelField {
    /// The column's name, or `None` for an expression.
    #[must_use]
    pub fn column(&self) -> Option<&str> {
        match self {
            Self::Column(name) => Some(name),
            Self::Expression(_) => None,
        }
    }

    /// The name the plot's rows carry this field under: the column's own, or
    /// the expression's text, which is the name a bin over it is aliased to
    /// (see [`BinOperand::name`]).
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Column(name) | Self::Expression(name) => name,
        }
    }

    /// The field as the operand of a clause: a column spelled by `column`, or
    /// the expression in parentheses, so a comparison written around it cannot
    /// rebind the expression's own operators.
    #[must_use]
    pub fn clause(&self, column: impl FnOnce(&str) -> String) -> String {
        match self {
            Self::Column(name) => column(name),
            Self::Expression(expr) => format!("({expr})"),
        }
    }
}

impl From<&BinOperand> for ChannelField {
    fn from(operand: &BinOperand) -> Self {
        match operand {
            BinOperand::Column(name) => Self::Column(name.clone()),
            BinOperand::Expression(expr) => Self::Expression(expr.clone()),
        }
    }
}

/// The plot-resolved x/y fields that a brush's coordinates compare against.
///
/// A channel bound to a column name gives that column; a channel carrying a
/// positional **bin** transform gives what is binned, a column or an
/// expression. The private `positional_column` in this module states why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelColumns {
    /// Field for the x channel, from the mark nearest before the interactor
    /// whose `x:` names one, or else from the marks after it.
    pub x: Option<ChannelField>,
    /// Field for the y channel, from the mark nearest before the interactor
    /// whose `y:` names one, or else from the marks after it.
    pub y: Option<ChannelField>,
}

/// A brushable interactor binding — one entry per `(plot, brushable interactor)`
/// pair, carrying the metadata a host needs to commit a brush gesture
/// (selection name, contributor path, kind, channel columns).
///
/// Built by [`build_brushable_bindings`] during [`analyse_spec`]. Leaves out the
/// kinds that publish nothing (Highlight) and Pan*.
/// `interactor_bindings` (the v1 surface) is untouched.
#[derive(Debug, Clone, PartialEq)]
pub struct BrushableBinding {
    /// Component path of the interactor (e.g. `root/plot[0]/interactor[intervalXY]`).
    pub interactor_path: ComponentPath,
    /// Component path of the parent plot (e.g. `root/plot[0]`).
    pub parent_plot: ComponentPath,
    /// The name the interactor's clause is held under. It is the interactor's
    /// own, so two in one plot do not replace each other. Under a crossfilter it
    /// spares the plot, or one mark for a nearest pick and for `peers: false`
    /// ([`crate::contributor`]).
    pub contributor: ComponentPath,
    /// Selection name the interactor writes to (`as: $brush` → `"brush"`).
    pub selection: String,
    /// Brush kind.
    pub kind: BrushKind,
    /// The x and y columns of the marks the interactor acts on: the nearest mark
    /// before it in the file that names one on that axis.
    pub channels: ChannelColumns,
    /// What a click, a hover or a region reads. `None` for a brush, which reads
    /// the axes, and for a click on a shape.
    pub pick: Option<PickSource>,
}

/// Walk the spec tree and build the list of brushable interactor bindings.
/// Each `(Plot, brushable Interactor)` pair produces one entry.
///
/// Read from the text alone, so no value is known to be a date. A session knows,
/// and calls [`build_brushable_bindings_over`].
pub fn build_brushable_bindings(spec: &Spec) -> Vec<BrushableBinding> {
    build_brushable_bindings_over(spec, &|_, _| false)
}

/// [`build_brushable_bindings`], where `is_date` says whether a value, its SQL,
/// is a date or a time in the table a mark's `from` names. A brush over a date
/// binned as a number compares the number the axis is drawn in.
pub fn build_brushable_bindings_over(
    spec: &Spec,
    is_date: &dyn Fn(&str, &str) -> bool,
) -> Vec<BrushableBinding> {
    let mut bindings = Vec::new();
    if let Some(root) = &spec.root {
        collect_brushable_bindings(root, &spec.params, is_date, "root", &mut bindings);
    }
    bindings
}

fn collect_brushable_bindings(
    component: &Component,
    params: &IndexMap<String, ParamNode>,
    is_date: &dyn Fn(&str, &str) -> bool,
    path: &str,
    bindings: &mut Vec<BrushableBinding>,
) {
    match component {
        Component::Plot(p) => {
            // A projection whose two axes do not invert separately gets no
            // interval brush. `axis_interval` (brightfield-shell) inverts each
            // axis's pixel independently to build `column BETWEEN lo AND hi`;
            // under a conic or an azimuthal the planar `u` depends on the
            // latitude and the planar `v` on the longitude, so there is no pair
            // of column bounds that means what the reader swept. The parser has
            // already said so — `ParseWarning::IntervalBrushUnderCurvedProjection`
            // — and this is what makes it true.
            let curved = crate::layout::resolve_projection(p)
                .is_some_and(|proj| !proj.axes_invert_separately());
            // A plot split into small multiples has one pixel for each value in
            // every panel and the scales of the first, so a sweep or a click
            // cannot be read back. The parser says so
            // (`ParseWarning::BrushOnSplitPlot`).
            let split = crate::layout::plot_is_split(p);
            // Mirror `collect_interactor_bindings`'s convention: each item
            // position contributes `/plot[i]` to the path, then the matched
            // Interactor branch appends `/interactor[kind]`.
            for (i, item) in p.items.iter().enumerate() {
                let item_path = format!("{path}/plot[{i}]");
                match item {
                    Component::Interactor(intc) => {
                        let kind = if is_shape_toggle(&p.items, intc) {
                            BrushKind::Shape
                        } else if let Some(kind) = BrushKind::from_interactor_kind(intc.kind) {
                            kind
                        } else {
                            continue;
                        };
                        if split {
                            continue;
                        }
                        if curved
                            && matches!(
                                kind,
                                BrushKind::IntervalX | BrushKind::IntervalY | BrushKind::IntervalXY
                            )
                        {
                            continue;
                        }
                        let Some(ValueOrParamRef::Param(pr)) = intc.options.get("as") else {
                            continue;
                        };
                        // A channel no mark draws is named to the author by
                        // `ParseWarning::InteractorChannelMissing`.
                        let pick = if kind.picks_elements() {
                            match pick_source(p, i, intc, path, params) {
                                Ok(pick) => Some(pick),
                                Err(_) => continue,
                            }
                        } else {
                            None
                        };
                        let alone = matches!(kind, BrushKind::Nearest(_))
                            || matches!(
                                intc.options.get("peers"),
                                Some(ValueOrParamRef::Value(SpecValue::Bool(false)))
                            );
                        let spares = match &pick {
                            Some(pick) if alone => Spares::Mark(pick.mark.clone()),
                            _ => Spares::Plot,
                        };
                        bindings.push(BrushableBinding {
                            interactor_path: ComponentPath(format!(
                                "{item_path}/interactor[{}]",
                                intc.kind.wire_name()
                            )),
                            parent_plot: ComponentPath(path.to_string()),
                            contributor: contributor(&item_path, &spares),
                            selection: pr.0.clone(),
                            kind,
                            channels: interactor_channels(&p.items, i, is_date),
                            pick,
                        });
                    }
                    Component::Plot(_) | Component::HConcat(_) | Component::VConcat(_) => {
                        collect_brushable_bindings(item, params, is_date, &item_path, bindings);
                    }
                    _ => {}
                }
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_brushable_bindings(
                    item,
                    params,
                    is_date,
                    &format!("{path}/hconcat[{i}]"),
                    bindings,
                );
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_brushable_bindings(
                    item,
                    params,
                    is_date,
                    &format!("{path}/vconcat[{i}]"),
                    bindings,
                );
            }
        }
        _ => {}
    }
}

/// The x and y fields an interactor at `items[at]` reads, each from the nearest
/// mark before it that names one. An interactor written before every mark reads
/// the marks after it, nearest first.
///
/// A `geo` mark's outlines carry no `x` or `y`, so the countries drawn behind a
/// map's points leave the brush the points' columns
/// (`a_brush_over_a_geo_backdrop_reads_the_points_columns`).
fn interactor_channels(
    items: &[Component],
    at: usize,
    is_date: &dyn Fn(&str, &str) -> bool,
) -> ChannelColumns {
    let field = |key| interactor_channel(items, at, key, is_date).map(|(_, field)| field);
    ChannelColumns {
        x: field("x"),
        y: field("y"),
    }
}

/// The mark whose `key` channel an interactor at `items[at]` reads, and the
/// field it reads there.
fn interactor_channel<'a>(
    items: &'a [Component],
    at: usize,
    key: &str,
    is_date: &dyn Fn(&str, &str) -> bool,
) -> Option<(&'a Mark, ChannelField)> {
    let (before, after) = items.split_at(at);
    before
        .iter()
        .rev()
        .chain(after)
        .filter_map(|item| match item {
            Component::Mark(m) if m.kind != MarkKind::Geo => Some(m),
            _ => None,
        })
        .find_map(|m| Some((m, positional_column(m, key, is_date)?)))
}

/// The column of its own rows a plot draws `key` from, for the interactor at
/// `items[at]`. A computed channel is drawn from the column it is returned in,
/// whatever it is worked out from.
fn drawn_column(
    items: &[Component],
    at: usize,
    key: &str,
    is_date: &dyn Fn(&str, &str) -> bool,
) -> Option<String> {
    let (mark, field) = interactor_channel(items, at, key, is_date)?;
    match mark.options.get(key) {
        Some(ValueOrParamRef::Value(SpecValue::Transform(_))) => {
            crate::transform::channel_output(mark, key).map(|output| output.column)
        }
        _ => field.column().map(str::to_string),
    }
}

/// The data field a **positional** channel's pixels invert to: the column
/// named on the channel, or — when the channel carries a positional bin
/// transform — what is binned, a column or an expression.
///
/// A bin over `"revenue" / 1e9` draws an axis in billions, so the clause a
/// sweep means is on the expression, not on `revenue`: `("revenue" / 1e9) >=
/// lo`.
///
/// The bin arm is what makes a histogram brushable. A `rectY` with
/// `x: {bin: power}` draws on an axis whose units are `power`'s own, because
/// bin edges are values of `power`; so a pixel interval on that axis inverts
/// to a `power` interval and `power >= lo AND power <= hi` is the clause the
/// sweep means. `brightfield_render::channel::ChannelMap::from_mark` binds the
/// bare positional channel to the same column for the same reason.
///
/// **`Aggregate` is deliberately not here.** `x: {sum: gold}` over a band `y:`
/// draws an axis in units of `SUM(gold)` *per group*, so inverting a pixel
/// there yields a group total and comparing it against the row-level `gold`
/// would filter rows against a number no row holds. A bin's axis carries
/// row-level values; an aggregate's does not.
///
/// An expression or a transform on the channel is swept by its own SQL when
/// each row has a value of it. One of a group of rows, or of the rows around a
/// row, is left out for the reason an aggregate is: another chart's `WHERE`
/// could not work it out. A literal or a `$param` is nothing to compare with.
fn positional_column(
    mark: &Mark,
    key: &str,
    is_date: &dyn Fn(&str, &str) -> bool,
) -> Option<ChannelField> {
    match mark.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::String(s)) => Some(ChannelField::Column(s.clone())),
        ValueOrParamRef::Value(SpecValue::Bin { operand, .. }) => Some(operand.into()),
        ValueOrParamRef::Value(SpecValue::Transform(computed)) => {
            if let (Some((operand, options)), Some(crate::ast::MarkData::From { source, .. })) =
                (computed.as_bin(), &mark.data)
            {
                let value = operand.to_sql().filter(|_| operand.is_row_level());
                if let Some(value) =
                    value.filter(|value| options.counts_time(|| is_date(source, value)))
                {
                    return Some(ChannelField::Expression(crate::transform::time_as_number(
                        &value,
                    )));
                }
            }
            let swept = computed
                .as_bin()
                .map_or(&computed.expr, |(operand, _)| operand);
            match swept {
                ChannelExpr::Column(name) => Some(ChannelField::Column(name.clone())),
                expr if expr.is_row_level() => expr.to_sql().map(ChannelField::Expression),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The column `mark` returns `field` in, when its `key` channel is computed from
/// that field. `None` for a plain column, which is returned under its own name,
/// and for a field the interactor names in place of the channel's.
///
/// A date cut as a number is swept as an expression no channel names here, so it
/// is `None` too, and its axis stays one of numbers.
#[must_use]
pub fn computed_axis_column(mark: &Mark, key: &str, field: &ChannelField) -> Option<String> {
    let Some(ValueOrParamRef::Value(SpecValue::Transform(_))) = mark.options.get(key) else {
        return None;
    };
    (positional_column(mark, key, &|_, _| false)? == *field)
        .then(|| crate::transform::computed_column(key))
}

/// The column named on a channel, for the channels where a name is the only
/// form that means one — the colour channels, which take either a column or a
/// literal colour.
fn option_string(mark: &Mark, key: &str) -> Option<String> {
    match mark.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::String(s)) => Some(s.clone()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Pan and zoom interactor bindings
// ---------------------------------------------------------------------------

/// Which axes a declared pan or pan-and-zoom interactor moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanAxes {
    /// Horizontal axis (`panX`, `panZoomX`).
    X,
    /// Vertical axis (`panY`, `panZoomY`).
    Y,
    /// Both axes (`pan`, `panZoom`).
    Both,
}

impl PanAxes {
    /// Map an `InteractorKind` to `(axes, allows_zoom)`, or `None` for any
    /// non-pan/zoom interactor.
    #[must_use]
    pub fn from_interactor_kind(kind: InteractorKind) -> Option<(Self, bool)> {
        match kind {
            InteractorKind::Pan => Some((Self::Both, false)),
            InteractorKind::PanX => Some((Self::X, false)),
            InteractorKind::PanY => Some((Self::Y, false)),
            InteractorKind::PanZoom => Some((Self::Both, true)),
            InteractorKind::PanZoomX => Some((Self::X, true)),
            InteractorKind::PanZoomY => Some((Self::Y, true)),
            _ => None,
        }
    }

    /// Whether this interactor moves the x axis.
    #[must_use]
    pub fn moves_x(self) -> bool {
        matches!(self, Self::X | Self::Both)
    }

    /// Whether this interactor moves the y axis.
    #[must_use]
    pub fn moves_y(self) -> bool {
        matches!(self, Self::Y | Self::Both)
    }
}

/// A declared pan or pan-and-zoom interactor binding — one entry per
/// `(plot, pan/panZoom interactor)` pair.
///
/// Built by [`build_pan_zoom_bindings`] during [`analyse_spec`]. Split plots
/// are excluded because their scales place only the first panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanZoomBinding {
    /// Component path of the interactor (e.g. `root/hconcat[0]/plot[2]/interactor[panZoom]`).
    pub interactor_path: ComponentPath,
    /// Component path of the parent plot (e.g. `root/hconcat[0]`).
    pub parent_plot: ComponentPath,
    /// The contributor name this interactor publishes clauses under, sparing
    /// its own plot under a crossfilter ([`crate::contributor`]).
    pub contributor: ComponentPath,
    /// Which axes this interactor moves.
    pub axes: PanAxes,
    /// Whether wheel zoom is enabled in addition to drag panning.
    pub zoom: bool,
    /// Selection name bound to `x:` (e.g. `x: $xs` → `Some("xs")`), or `None`
    /// when omitted, inactive for `axes`, or bound to a plain scalar param.
    pub x_selection: Option<String>,
    /// Selection name bound to `y:` (e.g. `y: $ys` → `Some("ys")`), or `None`
    /// when omitted, inactive for `axes`, or bound to a plain scalar param.
    pub y_selection: Option<String>,
    /// Field published in the `x` interval clause (`xfield:` if given, else
    /// the nearest prior mark's `x` channel field).
    pub x_field: Option<ChannelField>,
    /// Field published in the `y` interval clause (`yfield:` if given, else
    /// the nearest prior mark's `y` channel field).
    pub y_field: Option<ChannelField>,
    /// The plot's own drawn x column (from the nearest prior mark), for
    /// navigation extent pushdown on this plot even when `xfield:` names
    /// another column.
    pub plot_x_column: Option<String>,
    /// The plot's own drawn y column (from the nearest prior mark), for
    /// navigation extent pushdown on this plot even when `yfield:` names
    /// another column.
    pub plot_y_column: Option<String>,
}

/// Walk the spec tree and build the list of declared pan/zoom interactor
/// bindings.
#[must_use]
pub fn build_pan_zoom_bindings(spec: &Spec) -> Vec<PanZoomBinding> {
    build_pan_zoom_bindings_over(spec, &|_, _| false)
}

/// [`build_pan_zoom_bindings`], where `is_date` answers as it does for
/// [`build_brushable_bindings_over`].
pub fn build_pan_zoom_bindings_over(
    spec: &Spec,
    is_date: &dyn Fn(&str, &str) -> bool,
) -> Vec<PanZoomBinding> {
    let mut bindings = Vec::new();
    if let Some(root) = &spec.root {
        collect_pan_zoom_bindings(root, &spec.params, is_date, "root", &mut bindings);
    }
    bindings
}

fn collect_pan_zoom_bindings(
    component: &Component,
    params: &IndexMap<String, ParamNode>,
    is_date: &dyn Fn(&str, &str) -> bool,
    path: &str,
    bindings: &mut Vec<PanZoomBinding>,
) {
    match component {
        Component::Plot(p) => {
            let split = crate::layout::plot_is_split(p);
            for (i, item) in p.items.iter().enumerate() {
                let item_path = format!("{path}/plot[{i}]");
                match item {
                    Component::Interactor(intc) => {
                        let Some((axes, zoom)) = PanAxes::from_interactor_kind(intc.kind) else {
                            continue;
                        };
                        if split {
                            continue;
                        }
                        let channels = interactor_channels(&p.items, i, is_date);
                        let sel_for = |key: &str, active: bool| -> Option<String> {
                            if !active {
                                return None;
                            }
                            match intc.options.get(key) {
                                Some(ValueOrParamRef::Param(pr))
                                    if !matches!(params.get(&pr.0), Some(ParamNode::Value(_))) =>
                                {
                                    Some(pr.0.clone())
                                }
                                _ => None,
                            }
                        };
                        let field_for = |key: &str,
                                         fallback: Option<&ChannelField>,
                                         active: bool|
                         -> Option<ChannelField> {
                            if !active {
                                return None;
                            }
                            match intc.options.get(key) {
                                Some(ValueOrParamRef::Value(SpecValue::String(s))) => {
                                    Some(ChannelField::Column(s.clone()))
                                }
                                _ => fallback.cloned(),
                            }
                        };
                        let x_field = field_for("xfield", channels.x.as_ref(), axes.moves_x());
                        let y_field = field_for("yfield", channels.y.as_ref(), axes.moves_y());
                        bindings.push(PanZoomBinding {
                            interactor_path: ComponentPath(format!(
                                "{item_path}/interactor[{}]",
                                intc.kind.wire_name()
                            )),
                            parent_plot: ComponentPath(path.to_string()),
                            contributor: contributor(&item_path, &Spares::Plot),
                            axes,
                            zoom,
                            x_selection: sel_for("x", axes.moves_x()),
                            y_selection: sel_for("y", axes.moves_y()),
                            x_field,
                            y_field,
                            plot_x_column: drawn_column(&p.items, i, "x", is_date),
                            plot_y_column: drawn_column(&p.items, i, "y", is_date),
                        });
                    }
                    Component::Plot(_) | Component::HConcat(_) | Component::VConcat(_) => {
                        collect_pan_zoom_bindings(item, params, is_date, &item_path, bindings);
                    }
                    _ => {}
                }
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_pan_zoom_bindings(
                    item,
                    params,
                    is_date,
                    &format!("{path}/hconcat[{i}]"),
                    bindings,
                );
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_pan_zoom_bindings(
                    item,
                    params,
                    is_date,
                    &format!("{path}/vconcat[{i}]"),
                    bindings,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Legend producer bindings
// ---------------------------------------------------------------------------

/// A legend's producer binding to a selection: one entry per legend carrying
/// `as: $sel`, whether it stands alone in the layout or sits in a plot's own
/// list, on any of the three channels.
///
/// The legend is a selection PRODUCER (a click on an entry publishes
/// `column = 'category'`). Its clause is held under the legend's own path and
/// spares nothing, so under a crossfilter the legend's own plot is filtered
/// with every other view of the selection.
///
/// Built by [`build_legend_bindings`] during [`analyse_spec`]. The `as:` target
/// is a declared selection of any resolution, or a name `params:` does not
/// declare, which the legend makes by naming it as an interaction does. A
/// legend without `as:`, one whose target is a plain value, one whose plot
/// cannot be found, and one whose plot has marks and draws no plain column on
/// its channel yield no binding. One whose plot has no marks and sets the
/// domain the legend shows is bound to [`LEGEND_PLACEHOLDER_COLUMN`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegendBinding {
    /// Component path of the legend node: `root/hconcat[1]` for one that
    /// stands alone, `root/hconcat[0]/plot[3]` for one in a plot's list.
    pub legend_path: ComponentPath,
    /// Node path of the legend's plot (e.g. `root/hconcat[0]`): the `for:`
    /// plot of a legend that stands alone, the plot a legend sits in
    /// otherwise.
    pub plot_path: ComponentPath,
    /// The channel the legend shows.
    pub channel: crate::vocab::LegendChannel,
    /// Selection name the legend writes to (`as: $sel` → `"sel"`).
    pub selection: String,
    /// The column the legend's clause compares, read from the first mark of
    /// its plot that draws a plain column on the legend's channel, or
    /// [`LEGEND_PLACEHOLDER_COLUMN`] for a plot with no marks.
    pub column: String,
    /// The name the legend's clause is held under. It spares nothing, so the
    /// legend's own plot is filtered too.
    pub contributor: ComponentPath,
}

/// The name the clause of a legend over a plot with no marks compares. Such a
/// plot draws no column for the legend to read, and Mosaic publishes its
/// clause on a field of this name (`"value" IN ('foo')`), so the same file
/// publishes the same clause here.
pub const LEGEND_PLACEHOLDER_COLUMN: &str = "value";

impl LegendBinding {
    /// Whether the binding is over a plot with no marks, whose clause compares
    /// [`LEGEND_PLACEHOLDER_COLUMN`] and not a column a mark draws. `spec` is
    /// the file the binding was built from.
    #[must_use]
    pub fn is_placeholder(&self, spec: &Spec) -> bool {
        crate::edit::plot_at_path(spec, &self.plot_path.0).is_some_and(|plot| !plot_has_marks(plot))
    }
}

/// Whether `plot` holds a mark.
fn plot_has_marks(plot: &PlotNode) -> bool {
    plot.items
        .iter()
        .any(|item| matches!(item, Component::Mark(_)))
}

/// The plot attribute that sets the domain of the scale a legend on `channel`
/// shows.
fn legend_domain_key(channel: crate::vocab::LegendChannel) -> &'static str {
    use crate::vocab::LegendChannel;
    match channel {
        LegendChannel::Color => "colorDomain",
        LegendChannel::Opacity => "opacityDomain",
        LegendChannel::Symbol => "symbolDomain",
    }
}

/// The mark channels a legend channel reads, in the order they are tried on
/// each mark.
fn legend_mark_channels(channel: crate::vocab::LegendChannel) -> &'static [&'static str] {
    use crate::vocab::LegendChannel;
    match channel {
        LegendChannel::Color => &["fill", "stroke"],
        LegendChannel::Opacity => &["opacity", "fillOpacity", "strokeOpacity"],
        LegendChannel::Symbol => &["symbol"],
    }
}

/// The column a legend on `channel` filters by: that of the plot's first mark
/// that draws a plain column on one of the channel's mark channels. A value
/// written out (`stroke: '#ccc'`, `symbol: star`, a number), one bound to a
/// param and one worked out in SQL or by an aggregate are not columns, so a
/// mark with nothing else, such as a frame drawn first, is passed over.
#[must_use]
pub fn plot_legend_column(
    plot: &crate::ast::PlotNode,
    channel: crate::vocab::LegendChannel,
) -> Option<String> {
    use crate::vocab::LegendChannel;
    let written_out = |name: &str| match channel {
        LegendChannel::Color => crate::vocab::is_colour_literal(name),
        LegendChannel::Opacity => name.trim().parse::<f64>().is_ok(),
        LegendChannel::Symbol => crate::layout::Symbol::from_wire(name.trim()).is_some(),
    };
    plot.items.iter().find_map(|item| {
        let Component::Mark(m) = item else {
            return None;
        };
        legend_mark_channels(channel)
            .iter()
            .find_map(|key| option_string(m, key).filter(|name| !written_out(name)))
    })
}

/// A legend of the file, where it is, and the plot whose list it sits in when
/// it sits in one.
struct FoundLegend<'a> {
    /// The legend's component path. One in a plot has the item path an
    /// interaction there would have (`<plot>/plot[<index>]`).
    path: String,
    node: &'a crate::ast::LegendNode,
    /// The path and node of the plot the legend sits in.
    own_plot: Option<(String, &'a PlotNode)>,
}

/// Every legend of the file, in file order.
fn collect_legends<'a>(component: &'a Component, path: &str, out: &mut Vec<FoundLegend<'a>>) {
    match component {
        Component::Legend(node) => out.push(FoundLegend {
            path: path.to_string(),
            node,
            own_plot: None,
        }),
        Component::Plot(plot) => {
            for (i, item) in plot.items.iter().enumerate() {
                if let Component::Legend(node) = item {
                    out.push(FoundLegend {
                        path: format!("{path}/plot[{i}]"),
                        node,
                        own_plot: Some((path.to_string(), plot)),
                    });
                }
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_legends(item, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_legends(item, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// The plot a legend reads, with its path, and the column the legend filters
/// by when that plot draws one on the legend's channel. `own_plot` is the plot
/// whose list the legend sits in, and `plots` the file's plots by name.
fn legend_plot<'a>(
    plots: &'a [(String, &'a PlotNode)],
    node: &crate::ast::LegendNode,
    own_plot: Option<(&'a str, &'a PlotNode)>,
) -> (Option<(&'a str, &'a PlotNode)>, Option<String>) {
    let channel = node.channel;
    let has_marks = plot_has_marks;
    match own_plot {
        Some((path, plot)) => (Some((path, plot)), plot_legend_column(plot, channel)),
        None => match node.options.get("for") {
            Some(ValueOrParamRef::Value(SpecValue::String(name))) => {
                let named = || {
                    plots.iter().rev().filter(|(_, plot)| {
                        matches!(
                            plot.attributes.get("name"),
                            Some(SpecValue::String(n)) if n == name
                        )
                    })
                };
                // The last plot of that name that draws the channel, and
                // failing one, the last of that name.
                named()
                    .find_map(|(path, plot)| {
                        plot_legend_column(plot, channel)
                            .map(|column| (Some((path.as_str(), *plot)), Some(column)))
                    })
                    .unwrap_or_else(|| {
                        (
                            named().next().map(|(path, plot)| (path.as_str(), *plot)),
                            None,
                        )
                    })
            }
            None => {
                let mut drawn = plots.iter().filter_map(|(path, plot)| {
                    plot_legend_column(plot, channel).map(|column| (path.as_str(), *plot, column))
                });
                match (drawn.next(), drawn.next()) {
                    (Some((path, plot, column)), None) => (Some((path, plot)), Some(column)),
                    // No plot draws the channel. The window gives such a
                    // legend to the file's one plot whose scales call for
                    // it, so the one plot with marks is the plot it reads,
                    // and is told that a click selects nothing.
                    (None, _) => {
                        let mut marked = plots.iter().filter(|(_, plot)| has_marks(plot));
                        match (marked.next(), marked.next()) {
                            (Some((path, plot)), None) => (Some((path.as_str(), *plot)), None),
                            _ => (None, None),
                        }
                    }
                    _ => (None, None),
                }
            }
            Some(_) => (None, None),
        },
    }
}

/// Where one legend of a file is and which plot it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegendPlace {
    /// The legend's component path, as [`LegendBinding::legend_path`] spells it.
    pub legend_path: String,
    /// The path of the plot the legend reads, when it reads one.
    pub plot_path: Option<String>,
    /// The channel the legend shows.
    pub channel: crate::vocab::LegendChannel,
}

/// Every legend of `spec` with the plot it reads, whether or not it names a
/// selection: those in a plot's own list first, in file order, then those that
/// stand alone, in file order. It is the order Mosaic lists a plot's legends
/// in, so the legends of one plot are numbered here as they are there.
#[must_use]
pub fn legend_places(spec: &Spec) -> Vec<LegendPlace> {
    let plots = crate::layout::collect_plot_nodes(spec);
    let mut legends = Vec::new();
    if let Some(root) = &spec.root {
        collect_legends(root, "root", &mut legends);
    }
    let place = |found: &FoundLegend<'_>| {
        let own = found
            .own_plot
            .as_ref()
            .map(|(path, plot)| (path.as_str(), *plot));
        let (plot, _) = legend_plot(&plots, found.node, own);
        LegendPlace {
            legend_path: found.path.clone(),
            plot_path: plot.map(|(path, _)| path.to_string()),
            channel: found.node.channel,
        }
    };
    let (inside, apart): (Vec<_>, Vec<_>) = legends.iter().partition(|l| l.own_plot.is_some());
    inside.into_iter().chain(apart).map(place).collect()
}

/// Walk the spec and build the legend producer bindings.
///
/// A legend in a plot's own list belongs to that plot. For one that stands
/// alone, `for:`-resolution mirrors the app's legend resolver
/// (`resolve_legends`): an explicit `for: <name>` must match the `name`
/// attribute of a plot that draws a column on the legend's channel (last-wins
/// on a duplicate name, matching the resolver); an absent `for:` falls back to
/// the file's sole such plot, and with no such plot reads the file's sole plot
/// that has marks, which binds nothing; a non-literal `for:` (a param) never
/// binds.
///
/// The `as:` target is any selection: one `params:` declares, whatever its
/// resolution, or a name it does not declare. A target declared as a plain
/// value skips the legend with `LegendBindingNonSelection`. A legend whose
/// plot has marks but no plain column on its channel is skipped with
/// `LegendChannelMissing`. One whose plot has no marks, and sets the domain of
/// the legend's scale for it to show, is bound to [`LEGEND_PLACEHOLDER_COLUMN`]
/// with nothing said, and one whose plot has no marks and sets no such domain
/// is skipped with nothing said
/// (`a_legend_over_no_column_warns_only_when_its_plot_has_marks`).
pub fn build_legend_bindings(spec: &Spec, warnings: &mut Vec<ParseWarning>) -> Vec<LegendBinding> {
    use crate::contributor::{contributor, Spares};
    use crate::layout::collect_plot_nodes;

    let plots = collect_plot_nodes(spec);
    let has_marks = plot_has_marks;
    let mut legends = Vec::new();
    if let Some(root) = &spec.root {
        collect_legends(root, "root", &mut legends);
    }

    let mut bindings = Vec::new();
    for FoundLegend {
        path: legend_path,
        node,
        own_plot,
    } in legends
    {
        let Some(ValueOrParamRef::Param(selection)) = node.options.get("as") else {
            continue; // no `as:`: the legend only shows its scale
        };
        if matches!(spec.params.get(&selection.0), Some(ParamNode::Value(_))) {
            warnings.push(ParseWarning::LegendBindingNonSelection {
                name: selection.0.clone(),
            });
            continue;
        }
        let channel = node.channel;
        let own = own_plot.as_ref().map(|(path, plot)| (path.as_str(), *plot));
        let (plot, column) = legend_plot(&plots, node, own);
        match (plot, column) {
            (Some((plot_path, _)), Some(column)) => bindings.push(LegendBinding {
                contributor: contributor(&legend_path, &Spares::Nothing),
                legend_path: ComponentPath(legend_path),
                plot_path: ComponentPath(plot_path.to_string()),
                channel,
                selection: selection.0.clone(),
                column,
            }),
            (Some((_, plot)), None) if has_marks(plot) => {
                warnings.push(ParseWarning::LegendChannelMissing {
                    channel: channel.wire_name().to_string(),
                });
            }
            (Some((plot_path, plot)), None)
                if plot.attributes.contains_key(legend_domain_key(channel)) =>
            {
                bindings.push(LegendBinding {
                    contributor: contributor(&legend_path, &Spares::Nothing),
                    legend_path: ComponentPath(legend_path),
                    plot_path: ComponentPath(plot_path.to_string()),
                    channel,
                    selection: selection.0.clone(),
                    column: LEGEND_PLACEHOLDER_COLUMN.to_string(),
                });
            }
            _ => {}
        }
    }
    bindings
}

// ---------------------------------------------------------------------------
// Highlight interactor bindings (conditional encoding)
// ---------------------------------------------------------------------------

/// Reserved output column carrying a highlight mark's per-row membership in its
/// `by:` selection — the SQL emitter projects `(<pred>) AS __bf_selected` and the
/// renderer reads the boolean back to dim non-matching rows. The
/// `__bf_` prefix follows the density/hexbin geometry convention so it can't
/// collide with a user column. Defined here in the shared base crate because
/// both `brightfield-sql` (writer) and `brightfield-render` (reader) reference it.
pub const SELECTED_COLUMN: &str = "__bf_selected";

/// The `otherwise` override surface a `highlight` interactor applies to the
/// NON-matching (deemphasised) rows — the flat declarative fields from Mosaic's
/// `Highlight.ts`. Every field is optional; an all-`None` style
/// means "use the default deemphasis" (opacity 0.2). `stroke`/`stroke_opacity`
/// are MODELLED here for corpus fidelity but left unimplemented at the render
/// site (no fill-vs-stroke discriminator, no driving fixture — see the spec's
/// locked decisions).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HighlightStyle {
    /// Element opacity multiplier for deemphasised rows (Mosaic default 0.2).
    pub opacity: Option<f64>,
    /// Literal fill colour replacing the resolved colour (e.g. `#ccc`).
    pub fill: Option<String>,
    /// Fill alpha for deemphasised rows.
    pub fill_opacity: Option<f64>,
    /// Modelled, unimplemented in v1.
    pub stroke: Option<String>,
    /// Modelled, unimplemented in v1.
    pub stroke_opacity: Option<f64>,
}

/// A `highlight` interactor's binding to the selection it CONSUMES — one entry
/// per `(plot, highlight interactor)` pair carrying the selection name (from
/// `by:`, unlike the `as:` PRODUCER bindings), the parent-plot identity, and the
/// resolved `otherwise` style.
///
/// Built by [`build_highlight_bindings`] during [`analyse_spec`]. Unlike a
/// brush/legend producer, a highlight interactor writes nothing — it re-styles
/// its plot's marks per the live membership of `by:`. The membership is a
/// per-row boolean the mark's query PROJECTS (`… AS __bf_selected`) rather than
/// a WHERE that drops rows, so a highlight-bound mark keeps its FULL batch and
/// DIMS (the highlight-not-filter classification).
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightBinding {
    /// Component path of the highlight interactor
    /// (e.g. `root/hconcat[0]/plot[3]/interactor[highlight]`).
    pub interactor_path: ComponentPath,
    /// The parent plot's NODE path (e.g. `root/hconcat[0]`) — the stable plot
    /// identity `emit_query` uses as `self_source` for crossfilter
    /// self-exclusion, equal to `plot_node_path` of the plot's marks.
    pub parent_plot: ComponentPath,
    /// The selection name `by:` names (`by: $brush` → `"brush"`) — a CONSUMER
    /// reference, validated against declared + `as:`-bound selection names.
    pub selection: String,
    /// The `otherwise` deemphasis style applied to non-matching rows.
    pub style: HighlightStyle,
}

/// Honouring mark families — the ones whose renderer reads the highlight state
/// (`apply_highlight`) and draws a shape for each row, and therefore dims. They
/// lower via `SimpleLowerer` (row-level `SELECT * FROM table`), so the
/// `__bf_selected` membership projection over them evaluates against the full
/// source table and is safe in SQL (the correctness anchor). The other
/// families stay highlight no-ops.
pub fn mark_honours_highlight(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::Dot
            | MarkKind::DotX
            | MarkKind::DotY
            | MarkKind::Circle
            | MarkKind::BarX
            | MarkKind::BarY
            | MarkKind::Rect
            | MarkKind::RectX
            | MarkKind::RectY
            | MarkKind::Text
            | MarkKind::TextX
            | MarkKind::TextY
            | MarkKind::TickX
            | MarkKind::TickY
            | MarkKind::Link
            | MarkKind::Arrow
            | MarkKind::WaffleX
            | MarkKind::WaffleY
            | MarkKind::Hexagon
            | MarkKind::Vector
            | MarkKind::VectorX
            | MarkKind::VectorY
            | MarkKind::Spike
            | MarkKind::Image
            | MarkKind::Voronoi
            | MarkKind::DelaunayLink
    )
}

/// The non-additive positional aggregate (`avg`, `min`, `max`) carried by a
/// band-aggregating bar mark, if any.
///
/// Matches the `BarLowerer` condition (value axis holds a lifted
/// [`SpecValue::Aggregate`] and the band axis names a plain column). A
/// part-of-whole bar requires an additive measure (`count` or `sum`) so the
/// selected rows' aggregate is a fraction of the group's whole bar; `avg`,
/// `min` and `max` are not additive, so highlight is withheld on them.
#[must_use]
pub fn non_additive_bar_aggregate(mark: &Mark) -> Option<AggregateFunc> {
    let (value_key, band_key) = mark.kind.band_aggregate_axes()?;
    let band_is_column = match mark.options.get(band_key) {
        Some(ValueOrParamRef::Value(SpecValue::String(_))) => true,
        Some(ValueOrParamRef::Value(SpecValue::Transform(c))) => c.as_struct_field().is_some(),
        _ => false,
    };
    if !band_is_column {
        return None;
    }
    let func = match mark.options.get(value_key)? {
        ValueOrParamRef::Value(SpecValue::Aggregate { func, .. }) => *func,
        ValueOrParamRef::Value(SpecValue::Transform(c))
            if mark_could_summarise(mark, value_key) =>
        {
            c.as_simple_aggregate()?.0
        }
        _ => return None,
    };
    matches!(
        func,
        AggregateFunc::Avg | AggregateFunc::Min | AggregateFunc::Max
    )
    .then_some(func)
}

/// The columns of a mark that stacks its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackedRows {
    /// The column whose values each have a stack: a bar's categories, or the
    /// places along an area.
    pub band: String,
    /// The column whose values are stacked.
    pub value: String,
    /// The channel `value` is on, `x` or `y`.
    pub value_key: &'static str,
}

/// The column `mark` reads a value of each row from under `key`: the one it
/// names, or the one its expression is returned in. `None` for a summary, whose
/// rows are groups.
fn row_column(mark: &Mark, key: &str) -> Option<String> {
    let summed = matches!(
        mark.options.get(key),
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) if computed.expr.aggregates()
    );
    channel_output(mark, key)
        .filter(|_| !summed)
        .map(|output| output.column)
}

/// The columns of a mark that stacks its rows: [`stacked_bar`],
/// [`stacked_area`], or [`stacked_rect`].
#[must_use]
pub fn stacked_rows(
    mark: &Mark,
    params: Option<&IndexMap<String, SpecValue>>,
    plot_offset: crate::layout::StackOffset,
) -> Option<StackedRows> {
    stacked_bar(mark)
        .or_else(|| stacked_area(mark, params))
        .or_else(|| stacked_rect(mark, params, plot_offset))
}

/// Whether `mark` writes either end of its `value` channel (`x` or `y`).
fn writes_an_end(mark: &Mark, value: &str) -> bool {
    ["1", "2"]
        .iter()
        .any(|end| mark.options.contains_key(&format!("{value}{end}")))
}

fn option_value<'a>(
    mark: &'a Mark,
    key: &str,
    params: Option<&'a IndexMap<String, SpecValue>>,
) -> Option<&'a SpecValue> {
    match mark.options.get(key) {
        Some(ValueOrParamRef::Value(value)) => Some(value),
        Some(ValueOrParamRef::Param(param)) => params.and_then(|held| held.get(&param.0)),
        None => None,
    }
}

/// Whether `z`, `fill`, or `stroke` splits `mark` into stacked series.
/// `z: null` keeps all rows in one series (`false`).
fn splits_into_series(mark: &Mark, params: Option<&IndexMap<String, SpecValue>>) -> bool {
    let z = option_value(mark, "z", params);
    let computed_z = matches!(z, Some(SpecValue::Transform(_)));
    match Series::read(z) {
        Series::One => false,
        Series::Column(_) => true,
        Series::ByColour if computed_z => true,
        Series::ByColour => ["fill", "stroke"]
            .into_iter()
            .any(|key| row_column(mark, key).is_some_and(|c| !crate::vocab::is_colour_literal(&c))),
    }
}

/// The channel (`x` or `y`) along which `mark` stacks its rows: that of
/// [`stacked_rows`], or of a waffle with no categories, whose rows are one
/// stack. A bar with none draws nothing.
#[must_use]
pub fn stacked_axis(
    mark: &Mark,
    params: Option<&IndexMap<String, SpecValue>>,
    plot_offset: crate::layout::StackOffset,
) -> Option<&'static str> {
    if let Some(stacked) = stacked_rows(mark, params, plot_offset) {
        return Some(stacked.value_key);
    }
    let (value, band) = match mark.kind {
        MarkKind::WaffleY => ("y", "x"),
        MarkKind::WaffleX => ("x", "y"),
        _ => return None,
    };
    let one_stack = !mark.options.contains_key(band) && !writes_an_end(mark, value);
    (one_stack && row_column(mark, value).is_some()).then_some(value)
}

/// The columns of an `area`, `areaY`, or `areaX` that stacks at render time
/// (either split into series by `z`/`fill`/`stroke`, or carrying an active
/// mark-level `offset` such as `normalize`, `center`, or `wiggle`), or `None`
/// for any other mark.
///
/// Matches `area_spans` in the renderer: explicit value bounds decline
/// stacking; an active mark-level `offset` stacks even without a series column
/// or under `z: null`; `params` are the values the params hold now, which
/// `z: $param` and `offset: $param` are read through.
#[must_use]
pub fn stacked_area(
    mark: &Mark,
    params: Option<&IndexMap<String, SpecValue>>,
) -> Option<StackedRows> {
    let (value_key, band_key) = match mark.kind {
        MarkKind::Area
            if !["x1", "x2", "y1", "y2"]
                .iter()
                .any(|k| mark.options.contains_key(*k)) =>
        {
            ("y", "x")
        }
        MarkKind::AreaY
            if !(mark.options.contains_key("y1") || mark.options.contains_key("y2")) =>
        {
            ("y", "x")
        }
        MarkKind::AreaX
            if !(mark.options.contains_key("x1") || mark.options.contains_key("x2")) =>
        {
            ("x", "y")
        }
        _ => return None,
    };
    let has_active_offset = option_value(mark, "offset", params)
        .and_then(crate::layout::read_stack_offset)
        .is_some_and(|offset| !matches!(offset, crate::layout::MarkStackOffset::None));
    if !(splits_into_series(mark, params) || has_active_offset) {
        return None;
    }
    Some(StackedRows {
        band: row_column(mark, band_key)?,
        value: row_column(mark, value_key)?,
        value_key,
    })
}

/// The columns of an unbinned `rect`, `rectY`, or `rectX` that stacks its rows
/// at render time, or `None` for any other mark.
///
/// Matches the renderer's unbinned rect stacking rules: explicit value bounds
/// (`y1`/`y2` on `rect`/`rectY`, `x1`/`x2` on `rectX`), binned band channels,
/// `z: null`, and an `interval` consuming the value axis decline stacking; a
/// series column, active effective `offset` (mark `offset` when written,
/// otherwise the enclosing plot's `stackOffset`), `order`, or `reverse`
/// activates it (`stacked_area_rect_and_bar_interval_classification`).
#[must_use]
pub fn stacked_rect(
    mark: &Mark,
    params: Option<&IndexMap<String, SpecValue>>,
    plot_offset: crate::layout::StackOffset,
) -> Option<StackedRows> {
    let (value_key, band_key, lo_key, hi_key) = match mark.kind {
        MarkKind::RectY => ("y", "x", "x1", "x2"),
        MarkKind::RectX => ("x", "y", "y1", "y2"),
        MarkKind::Rect if mark.options.contains_key("x1") && mark.options.contains_key("x2") => {
            ("y", "x", "x1", "x2")
        }
        _ => return None,
    };
    if writes_an_end(mark, value_key) {
        return None;
    }
    let is_binned = matches!(
        mark.options.get(band_key),
        Some(ValueOrParamRef::Value(SpecValue::Bin { .. }))
    ) || matches!(
        mark.options.get(band_key),
        Some(ValueOrParamRef::Value(SpecValue::Transform(t))) if t.as_bin().is_some()
    );
    if is_binned {
        return None;
    }
    let has_interval = option_value(mark, "interval", params)
        .is_some_and(|v| crate::layout::paint_option_reads("interval", v) == Some(true));
    if has_interval
        && (mark.kind == MarkKind::Rect
            || (mark.options.contains_key(lo_key) && mark.options.contains_key(hi_key)))
    {
        return None;
    }
    if matches!(Series::read(option_value(mark, "z", params)), Series::One) {
        return None;
    }
    let has_active_offset =
        match option_value(mark, "offset", params).and_then(crate::layout::read_stack_offset) {
            Some(offset) => !matches!(offset, crate::layout::MarkStackOffset::None),
            None => plot_offset == crate::layout::StackOffset::Normalize,
        };
    let has_order = option_value(mark, "order", params)
        .and_then(crate::layout::read_stack_order)
        .is_some();
    let has_reverse = matches!(
        option_value(mark, "reverse", params),
        Some(SpecValue::Bool(true))
    );
    if !(splits_into_series(mark, params) || has_active_offset || has_order || has_reverse) {
        return None;
    }
    let value = row_column(mark, value_key)?;
    let band = if mark.options.contains_key(lo_key) || mark.options.contains_key(hi_key) {
        row_column(mark, lo_key)
            .or_else(|| row_column(mark, hi_key))
            .or_else(|| row_column(mark, band_key))?
    } else {
        row_column(mark, band_key)?
    };
    Some(StackedRows {
        band,
        value,
        value_key,
    })
}

/// The columns of a `barY` or `barX` that draws its rows as they come, one
/// segment on another, or `None` for any other mark.
///
/// Stacks a bar's rows when the bar names its value and neither end of it, so
/// the rows that share a category end at their total. A bar that aggregates has
/// one row a category rather than a stack, one that writes an end (`y1`, `y2`)
/// has said where each row goes, and a `barX`/`barY` with `interval` draws
/// unstacked spans (`stacked_area_rect_and_bar_interval_classification`).
#[must_use]
pub fn stacked_bar(mark: &Mark) -> Option<StackedRows> {
    let (value_key, band_key) = mark.kind.band_aggregate_axes()?;
    if writes_an_end(mark, value_key)
        || (matches!(mark.kind, MarkKind::BarX | MarkKind::BarY)
            && mark.options.contains_key("interval"))
    {
        return None;
    }
    Some(StackedRows {
        band: row_column(mark, band_key)?,
        value: row_column(mark, value_key)?,
        value_key,
    })
}

/// Whether `mark` could draw a summary on its `value` channel (`x` or `y`) as
/// its options stand.
///
/// The conditions are the parser's for lifting `value: {avg: col}`
/// (`parse::transforms::banded_aggregate`), asked of a parsed mark, so an
/// editor can tell before it writes one that the file will read back as a
/// summary (`a_mark_that_could_summarise_is_one_the_parser_lifts`). A non-count
/// aggregate (or plain column) on `value` naming the group column or a mark
/// facet (`fx`/`fy`) is refused because its output alias would collide with the
/// group key.
#[must_use]
pub fn mark_could_summarise(mark: &Mark, value: &str) -> bool {
    let Some(&(_, group)) = mark.kind.summary_axes().iter().find(|(v, _)| *v == value) else {
        return false;
    };
    enum GroupKey<'a> {
        Column(&'a str),
        Struct(Vec<String>),
    }
    let group_key = match mark.options.get(group) {
        Some(ValueOrParamRef::Value(SpecValue::String(col))) => GroupKey::Column(col.as_str()),
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => {
            let Some((path, _)) = computed.as_struct_field() else {
                return false;
            };
            GroupKey::Struct(path)
        }
        _ => return false,
    };
    let struct_path_of_map = |map: &IndexMap<String, SpecValue>| -> Option<Vec<String>> {
        let mut sql_text = None;
        for (k, v) in map {
            match (k.as_str(), v) {
                ("sql", SpecValue::String(s)) => sql_text = Some(s.as_str()),
                ("label", SpecValue::String(_)) => {}
                _ => return None,
            }
        }
        crate::transform::parse_struct_sql_path(sql_text?)
    };
    let facets = crate::layout::named_mark_facets(mark);
    let matches_group = |val: &SpecValue| match (&group_key, val) {
        (GroupKey::Column(g), SpecValue::String(col)) => col == g,
        (GroupKey::Struct(g), SpecValue::Transform(other)) => {
            other.as_struct_field().is_some_and(|(path, _)| path == *g)
        }
        (GroupKey::Struct(g), SpecValue::Object(map)) => {
            struct_path_of_map(map).is_some_and(|path| path == *g)
        }
        _ => false,
    };
    let matches_group_or_facet = |val: &SpecValue| {
        matches_group(val)
            || matches!(val, SpecValue::String(col) if facets.columns().contains(&col.as_str()))
    };
    // `{sum: wind}` over the group `wind` is computed under a name of its own, so
    // it is read here as the map the spec wrote.
    let written = match mark.options.get(value) {
        Some(ValueOrParamRef::Value(SpecValue::Transform(computed))) => Some(&computed.written),
        Some(ValueOrParamRef::Value(value)) => Some(value),
        _ => None,
    };
    let names_group = match (mark.options.get(value), written) {
        (Some(ValueOrParamRef::Value(val)), _) if matches_group_or_facet(val) => true,
        (_, Some(SpecValue::Aggregate { func, column })) => {
            *func != AggregateFunc::Count
                && column
                    .as_deref()
                    .is_some_and(|col| matches_group_or_facet(&SpecValue::String(col.to_string())))
        }
        (_, Some(SpecValue::Object(map))) if map.len() == 1 => {
            map.iter().next().is_some_and(|(k, v)| {
                AggregateFunc::from_wire(k)
                    .is_some_and(|func| func != AggregateFunc::Count && matches_group_or_facet(v))
            })
        }
        _ => false,
    };
    if names_group {
        return false;
    }
    if ["x1", "x2", "y1", "y2"]
        .iter()
        .any(|end| mark.options.contains_key(*end))
    {
        return false;
    }
    let splits = ["z", "fill", "stroke"]
        .iter()
        .any(|key| match mark.options.get(*key) {
            None => false,
            Some(ValueOrParamRef::Value(val)) if matches_group(val) => false,
            Some(ValueOrParamRef::Value(SpecValue::String(s))) => {
                *key == "z" || !crate::vocab::is_colour_literal(s)
            }
            Some(_) => true,
        });
    let per_row = mark.kind.band_aggregate_axes().is_none()
        && crate::parse::PER_ROW_FIELDS
            .iter()
            .any(|key| match mark.options.get(*key) {
                // A `text` mark's label has one value a group where it is the
                // group's own name or an aggregate.
                Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. }))
                    if matches!(
                        mark.kind,
                        MarkKind::Text | MarkKind::TextX | MarkKind::TextY
                    ) && *key == "text" =>
                {
                    false
                }
                Some(ValueOrParamRef::Value(SpecValue::Transform(computed)))
                    if matches!(
                        mark.kind,
                        MarkKind::Text | MarkKind::TextX | MarkKind::TextY
                    ) && *key == "text"
                        && computed.expr.aggregates() =>
                {
                    false
                }
                Some(ValueOrParamRef::Value(val))
                    if matches!(
                        mark.kind,
                        MarkKind::Text | MarkKind::TextX | MarkKind::TextY
                    ) && *key == "text"
                        && matches_group(val) =>
                {
                    false
                }
                Some(ValueOrParamRef::Value(SpecValue::String(s))) if *key == "symbol" => {
                    crate::transform::names_a_column(key, s)
                }
                Some(ValueOrParamRef::Value(SpecValue::String(s))) => {
                    s.trim().parse::<f64>().is_err()
                }
                Some(ValueOrParamRef::Value(SpecValue::Transform(computed)))
                    if computed.expr.aggregates() =>
                {
                    false
                }
                Some(ValueOrParamRef::Value(
                    SpecValue::Null
                    | SpecValue::Bool(_)
                    | SpecValue::Integer(_)
                    | SpecValue::Float(_)
                    | SpecValue::Array(_),
                ))
                | None => false,
                Some(_) => true,
            });
    !splits && !per_row
}

/// Whether `mark` is a summary drawn by a mark other than a bar: a `dot`,
/// `line`, `area` or `text` with an aggregate on one axis; or any mark with a transform
/// that groups its rows (except a bar whose value axis carries a plain
/// aggregate over a column or struct field beside a column or struct band
/// axis, where additive `count`/`sum` can highlight and non-additive
/// `avg`/`min`/`max` are handled by [`non_additive_bar_aggregate`]). Its rows
/// are groups, so it has no row to dim under a highlight and, unlike a bar, no
/// part to overdraw.
fn summarises_without_a_part(mark: &Mark) -> bool {
    let bar_value_key = mark
        .kind
        .band_aggregate_axes()
        .and_then(|(value_key, band_key)| {
            let band_ok = match mark.options.get(band_key) {
                Some(ValueOrParamRef::Value(SpecValue::String(_))) => true,
                Some(ValueOrParamRef::Value(SpecValue::Transform(c))) => {
                    c.as_struct_field().is_some()
                }
                _ => false,
            };
            (band_ok && mark_could_summarise(mark, value_key)).then_some(value_key)
        });
    let groups = mark.options.iter().any(|(key, value)| {
        let ValueOrParamRef::Value(SpecValue::Transform(computed)) = value else {
            return false;
        };
        if !computed.expr.aggregates() {
            return false;
        }
        // A bar's own simple aggregate on its value axis (`{ count: }`,
        // `{ sum: ... }`, `{ avg: ... }`, ...) is either additive (allowed to
        // highlight) or non-additive (handled by `non_additive_bar_aggregate`).
        !(bar_value_key == Some(key.as_str()) && computed.as_simple_aggregate().is_some())
    });
    groups
        || mark.kind.band_aggregate_axes().is_none()
            && mark.kind.summary_axes().iter().any(|(value, _)| {
                matches!(
                    mark.options.get(*value),
                    Some(ValueOrParamRef::Value(SpecValue::Aggregate { .. }))
                )
            })
}

/// Whether `mark` can honour a plot's `select: highlight`.
///
/// True when the mark's kind is in [`mark_honours_highlight`] and the mark is
/// neither a bar that aggregates by a non-additive function
/// ([`non_additive_bar_aggregate`]) nor another mark drawing a summary.
#[must_use]
pub fn mark_can_honour_highlight(mark: &Mark) -> bool {
    mark_honours_highlight(mark.kind)
        && non_additive_bar_aggregate(mark).is_none()
        && !summarises_without_a_part(mark)
}

/// Mark kinds whose lowering AGGREGATES in SQL (GROUP BY / scalar aggregate),
/// so a `SELECT *, (<pred>) AS __bf_selected` wrapper would evaluate the
/// predicate against the grouped output — a non-group-key column reference would
/// SQL-error. None of these is a honouring family, so guarding them out costs no
/// visible dimming; it only prevents a runtime crash. Kept
/// deliberately conservative (Cell aggregates only under a self-aggregating
/// fill, but is guarded unconditionally — it never dims regardless).
fn mark_kind_aggregates(kind: MarkKind) -> bool {
    matches!(
        kind,
        MarkKind::Density
            | MarkKind::DensityX
            | MarkKind::DensityY
            | MarkKind::Heatmap
            | MarkKind::Contour
            | MarkKind::Raster
            | MarkKind::Cell
            | MarkKind::CellX
            | MarkKind::CellY
            | MarkKind::Hexbin
            | MarkKind::DenseLine
            | MarkKind::RasterTile
            | MarkKind::RegressionX
            | MarkKind::RegressionY
            | MarkKind::ErrorbarX
            | MarkKind::ErrorbarY
    )
}

/// The selection a plot's `highlight` interactor CONSUMES (`by: $sel`), if the
/// plot carries one and `by:` lifted to a `Param` ref. Pure structural scan of a
/// plot's items — no validation (that happens in [`build_highlight_bindings`]).
fn plot_highlight_by(items: &[Component]) -> Option<&ParamRef> {
    for item in items {
        if let Component::Interactor(i) = item {
            if i.kind == InteractorKind::Highlight {
                if let Some(ValueOrParamRef::Param(pr)) = i.options.get("by") {
                    return Some(pr);
                }
            }
        }
    }
    None
}

/// Extract a literal numeric option from an interactor's option bag.
fn interactor_opt_f64(interactor: &Interactor, key: &str) -> Option<f64> {
    match interactor.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::Float(f)) => Some(*f),
        ValueOrParamRef::Value(SpecValue::Integer(i)) => Some(*i as f64),
        _ => None,
    }
}

/// Extract a literal string option from an interactor's option bag.
fn interactor_opt_string(interactor: &Interactor, key: &str) -> Option<String> {
    match interactor.options.get(key)? {
        ValueOrParamRef::Value(SpecValue::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// Resolve a `highlight` interactor's `otherwise` override style from its option
/// bag: `opacity` / `fillOpacity` (numeric), `fill` / `stroke` (literal
/// colour), `strokeOpacity` (numeric). Absent fields stay `None`; the render
/// site applies the Mosaic default (opacity 0.2) when every field is `None`.
#[must_use]
pub fn resolve_highlight_style(interactor: &Interactor) -> HighlightStyle {
    HighlightStyle {
        opacity: interactor_opt_f64(interactor, "opacity"),
        fill: interactor_opt_string(interactor, "fill"),
        fill_opacity: interactor_opt_f64(interactor, "fillOpacity"),
        stroke: interactor_opt_string(interactor, "stroke"),
        stroke_opacity: interactor_opt_f64(interactor, "strokeOpacity"),
    }
}

/// Walk the spec and build the highlight consumer bindings.
///
/// One entry per `(Plot, highlight Interactor)` pair whose `by:` resolves to a
/// known selection (declared in `params:` OR created by an `as:` binding),
/// mirroring [`validate_filter_by_refs`]'s known-selection set. An unknown or
/// value-param `by:` pushes a `HighlightBinding*` warning and forms no binding.
/// A highlight on a plot whose data mark AGGREGATES in SQL pushes
/// `HighlightOnAggregate` and forms no binding — the row-level
/// honouring families (dot/bar/rect/text) are unaffected.
pub fn build_highlight_bindings(
    spec: &Spec,
    warnings: &mut Vec<ParseWarning>,
) -> Vec<HighlightBinding> {
    // Known selections: declared Selection params + `as:`-bound names — the same
    // set filterBy validation trusts.
    let mut known_selections: HashSet<String> = HashSet::new();
    for (name, node) in &spec.params {
        if matches!(node, ParamNode::Selection(_)) {
            known_selections.insert(name.clone());
        }
    }
    known_selections.extend(collect_as_bound_names(spec));

    let mut bindings = Vec::new();
    if let Some(root) = &spec.root {
        collect_highlight_bindings(
            root,
            "root",
            spec,
            &known_selections,
            &mut bindings,
            warnings,
        );
    }
    bindings
}

fn collect_highlight_bindings(
    component: &Component,
    path: &str,
    spec: &Spec,
    known_selections: &HashSet<String>,
    bindings: &mut Vec<HighlightBinding>,
    warnings: &mut Vec<ParseWarning>,
) {
    match component {
        Component::Plot(p) => {
            // The plot's node path is `path`; its items are `path/plot[i]`.
            for (i, item) in p.items.iter().enumerate() {
                let item_path = format!("{path}/plot[{i}]");
                match item {
                    Component::Interactor(intc) if intc.kind == InteractorKind::Highlight => {
                        let Some(ValueOrParamRef::Param(pr)) = intc.options.get("by") else {
                            // A highlight with no `by:` selection has nothing to
                            // dim against — inert, no binding (no warning: an
                            // author may be mid-edit).
                            continue;
                        };
                        // Validate the CONSUMER ref like filterBy: declared
                        // selection or `as:`-bound, else warn + skip.
                        if !known_selections.contains(&pr.0) {
                            match spec.params.get(&pr.0) {
                                Some(ParamNode::Value(_)) => {
                                    warnings.push(ParseWarning::HighlightBindingNonSelection {
                                        name: pr.0.clone(),
                                    });
                                }
                                _ => {
                                    warnings.push(ParseWarning::HighlightBindingMissing {
                                        name: pr.0.clone(),
                                    });
                                }
                            }
                            continue;
                        }
                        // Aggregate guard — PER MARK, matching emit's
                        // per-plan `plan_aggregates` guard. An aggregating mark
                        // (density/cell/hexbin/…) can't carry the membership
                        // projection (it evaluates against grouped output), so it
                        // is warned about and never dims. A band-aggregating bar
                        // with a non-additive aggregate (`avg`/`min`/`max`) has no
                        // part-of-whole reading, so it is warned about and
                        // withheld too. Neither vetoes a sibling honouring mark's
                        // highlight: warn per rejected mark, then form the binding
                        // IFF the plot has at least one mark that can honour it.
                        for it in &p.items {
                            if let Component::Mark(m) = it {
                                if mark_kind_aggregates(m.kind) || summarises_without_a_part(m) {
                                    warnings.push(ParseWarning::HighlightOnAggregate {
                                        selection: pr.0.clone(),
                                        mark: m.kind.wire_name().to_string(),
                                    });
                                } else if let Some(agg) = non_additive_bar_aggregate(m) {
                                    warnings.push(ParseWarning::HighlightOnNonAdditiveAggregate {
                                        selection: pr.0.clone(),
                                        mark: m.kind.wire_name().to_string(),
                                        aggregate: agg.wire_name().to_string(),
                                    });
                                }
                            }
                        }
                        let has_honouring = p.items.iter().any(
                            |it| matches!(it, Component::Mark(m) if mark_can_honour_highlight(m)),
                        );
                        if !has_honouring {
                            // Nothing in this plot can dim → no binding (a bare
                            // aggregate-only highlight is inert, already warned).
                            continue;
                        }
                        bindings.push(HighlightBinding {
                            interactor_path: ComponentPath(format!(
                                "{item_path}/interactor[{}]",
                                intc.kind.wire_name()
                            )),
                            parent_plot: ComponentPath(path.to_string()),
                            selection: pr.0.clone(),
                            style: resolve_highlight_style(intc),
                        });
                    }
                    Component::Plot(_) | Component::HConcat(_) | Component::VConcat(_) => {
                        collect_highlight_bindings(
                            item,
                            &item_path,
                            spec,
                            known_selections,
                            bindings,
                            warnings,
                        );
                    }
                    _ => {}
                }
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_highlight_bindings(
                    item,
                    &format!("{path}/hconcat[{i}]"),
                    spec,
                    known_selections,
                    bindings,
                    warnings,
                );
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_highlight_bindings(
                    item,
                    &format!("{path}/vconcat[{i}]"),
                    spec,
                    known_selections,
                    bindings,
                    warnings,
                );
            }
        }
        _ => {}
    }
}

/// Register each highlight-bound plot's honouring marks as SUBSCRIBERS to the
/// `by:` selection, so a change to that selection re-queries them (with the
/// `__bf_selected` projection, via `emit_query`) — the same
/// `propagate_selection` spine `filterBy` rides. Called by
/// [`build_selection_subscriber_graph`] after the filterBy walk, so a mark that
/// both `filterBy`-s one selection and highlights on another lands in both
/// subscriber sets (each binding resolved independently).
///
/// Only the honouring, row-level families are registered. A honouring family
/// never aggregates (the two kind sets are disjoint), so an aggregate mark is
/// never registered here — it can share a plot with a honouring mark (which is
/// registered), but is itself guarded out per-mark at emit. Mark paths match the
/// engine's `mark_index_map` keys (`…/plot[i]/mark[kind]`).
fn collect_highlight_subscribers(
    component: &Component,
    path: &str,
    known_selections: &HashSet<String>,
    graph: &mut SelectionSubscriberGraph,
) {
    match component {
        Component::Plot(p) => {
            let by = plot_highlight_by(&p.items)
                .map(|pr| pr.0.clone())
                .filter(|name| known_selections.contains(name));
            for (i, item) in p.items.iter().enumerate() {
                let item_path = format!("{path}/plot[{i}]");
                match item {
                    Component::Mark(m) if by.is_some() && mark_can_honour_highlight(m) => {
                        let sel = by.clone().expect("guarded by is_some");
                        graph.entry(sel).or_default().push(ComponentPath(format!(
                            "{item_path}/mark[{}]",
                            m.kind.wire_name()
                        )));
                    }
                    Component::Plot(_) | Component::HConcat(_) | Component::VConcat(_) => {
                        collect_highlight_subscribers(item, &item_path, known_selections, graph);
                    }
                    _ => {}
                }
            }
        }
        Component::HConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_highlight_subscribers(
                    item,
                    &format!("{path}/hconcat[{i}]"),
                    known_selections,
                    graph,
                );
            }
        }
        Component::VConcat(c) => {
            for (i, item) in c.items.iter().enumerate() {
                collect_highlight_subscribers(
                    item,
                    &format!("{path}/vconcat[{i}]"),
                    known_selections,
                    graph,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// SpecAnalysis (extended with cfs fields)
// ---------------------------------------------------------------------------

/// Result of static analysis on a parsed Spec.
#[derive(Debug, Clone)]
pub struct SpecAnalysis {
    /// Map from param name to subscriber component paths.
    pub subscriber_graph: SubscriberGraph,
    /// Directed dependency edges between params.
    pub dependency_edges: Vec<ParamEdge>,
    /// Params in topological order (upstream before downstream).
    pub topological_order: Vec<String>,
    /// Map from selection name to components that subscribe via filterBy.
    pub selection_subscribers: SelectionSubscriberGraph,
    /// Interactor-to-selection write bindings.
    pub interactor_bindings: Vec<InteractorBinding>,
    /// Brushable interactor bindings — derived view filtering
    /// `interactor_bindings` to brush-compatible kinds and pairing each with
    /// resolved channel columns.
    pub brushable_bindings: Vec<BrushableBinding>,
    /// Declared pan and pan-and-zoom interactor bindings.
    pub pan_zoom_bindings: Vec<PanZoomBinding>,
    /// Legend producer bindings: one per legend bound `as:` a selection whose
    /// plot draws a column on the legend's channel.
    pub legend_bindings: Vec<LegendBinding>,
    /// Highlight consumer bindings — one per `highlight, by: $sel` interactor,
    /// carrying its parent plot, the consumed selection, and the `otherwise`
    /// deemphasis style (conditional encoding).
    pub highlight_bindings: Vec<HighlightBinding>,
    /// Diagnostics discovered during analysis.
    pub warnings: Vec<ParseWarning>,
}

/// Param names PRODUCED somewhere in the component tree — the raw `as:`
/// option refs of BOTH producer forms: interactors (which also push a
/// pseudo-subscriber into the graph) and legends (which deliberately do
/// not — see the legend arm of [`collect_subscribers`]). Collected from the
/// raw option bag, any channel, unconditionally (no binding validation):
/// a param someone writes to is not "dead" even if the producer is
/// otherwise mis-configured.
fn collect_produced_params(spec: &Spec) -> HashSet<String> {
    fn walk(component: &Component, produced: &mut HashSet<String>) {
        match component {
            Component::Interactor(i) => {
                if let Some(ValueOrParamRef::Param(pr)) = i.options.get("as") {
                    produced.insert(pr.0.clone());
                }
                if let Some((axes, _)) = PanAxes::from_interactor_kind(i.kind) {
                    for (key, active) in [("x", axes.moves_x()), ("y", axes.moves_y())] {
                        if active {
                            if let Some(ValueOrParamRef::Param(pr)) = i.options.get(key) {
                                produced.insert(pr.0.clone());
                            }
                        }
                    }
                }
            }
            Component::Legend(l) => {
                if let Some(ValueOrParamRef::Param(pr)) = l.options.get("as") {
                    produced.insert(pr.0.clone());
                }
            }
            Component::Plot(p) => {
                for item in &p.items {
                    walk(item, produced);
                }
            }
            Component::HConcat(c) | Component::VConcat(c) => {
                for item in &c.items {
                    walk(item, produced);
                }
            }
            _ => {}
        }
    }
    let mut produced = HashSet::new();
    if let Some(root) = &spec.root {
        walk(root, &mut produced);
    }
    produced
}

/// The rows an empty page stands for: see [`rows_page`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowsPage<'a> {
    /// The data source the rows are read from.
    pub source: &'a str,
    /// The first selection the page declares, which filters those rows.
    pub filter_by: Option<&'a str>,
}

/// **The rows of a page with nothing laid out on it**: an empty `vconcat` or
/// `hconcat` over one table, which is how a table with no column to chart is
/// written. Its rows are filtered by the first selection the page declares.
///
/// A source another source selects from is a step towards that one and not a
/// table of its own: a file whose text columns are cast is declared as the file
/// and a query over it, and the rows are the query's. `None` for a page with a
/// component on it, and for an empty one that leaves no source or several,
/// which does not say whose rows it is.
#[must_use]
pub fn rows_page(spec: &Spec) -> Option<RowsPage<'_>> {
    match spec.root.as_ref()? {
        Component::VConcat(page) | Component::HConcat(page) if page.items.is_empty() => {}
        _ => return None,
    }
    let mut sources = spec.data.keys().filter(|name| {
        !spec
            .data
            .iter()
            .any(|(other, from)| other != *name && selects_from(from, name))
    });
    let source = sources.next()?;
    if sources.next().is_some() {
        return None;
    }
    let filter_by = spec
        .params
        .iter()
        .find(|(_, node)| matches!(node, ParamNode::Selection(_)))
        .map(|(name, _)| name.as_str());
    Some(RowsPage { source, filter_by })
}

/// Whether `source` is a query with `name` straight after a `FROM` or `JOIN`,
/// bare or quoted. It reads words and not SQL, so it misses a table named any
/// other way, such as second in a comma list.
fn selects_from(source: &DataSource, name: &str) -> bool {
    let (DataSourceKind::Query(sql) | DataSourceKind::Shorthand(sql)) = &source.kind else {
        return false;
    };
    let quoted = format!("\"{}\"", name.replace('"', "\"\""));
    let words: Vec<&str> = sql.split_whitespace().collect();
    words.windows(2).any(|pair| {
        let table = pair[1].trim_end_matches([')', ';', ',']);
        (pair[0].eq_ignore_ascii_case("from") || pair[0].eq_ignore_ascii_case("join"))
            && (table == name || table == quoted)
    })
}

/// Run all static analyses on a parsed Spec.
///
/// Returns `Err` if a cycle is detected in the param dependency graph
/// or if a filterBy reference is invalid (missing or non-selection param).
pub fn analyse_spec(spec: &Spec) -> Result<SpecAnalysis, ParseError> {
    let subscriber_graph = build_subscriber_graph(spec);

    // Dead param warnings. A param PRODUCED by an interactor or
    // legend `as:` is not dead even with zero subscribers: interactors
    // suppress the warning via their pseudo-subscriber push in
    // collect_subscribers, and legends (whose `as:` is deliberately NOT a
    // subscription) are covered by the produced set, keeping the
    // two producer forms symmetric.
    let mut produced = collect_produced_params(spec);
    // The selection that filters a page of rows alone has no component to
    // subscribe it, and is used all the same.
    if let Some(by) = rows_page(spec).and_then(|page| page.filter_by) {
        produced.insert(by.to_string());
    }
    let mut warnings: Vec<ParseWarning> = Vec::new();
    for (name, subscribers) in &subscriber_graph {
        if subscribers.is_empty() && spec.params.contains_key(name) && !produced.contains(name) {
            warnings.push(ParseWarning::DeadParam { name: name.clone() });
        }
    }

    // DAG and topological order.
    let (dependency_edges, topological_order) = build_dependency_dag(spec)?;

    // Type mismatch warnings.
    warnings.extend(check_param_type_mismatches(spec));

    // A loading option under `data:` that the source's reader does not use.
    warnings.extend(crate::source_options::unused_source_options(spec));

    // A plot whose file asks for a scale this build does not draw.
    warnings.extend(check_undrawn_scales(spec));
    warnings.extend(check_unread_axis_ends(spec));

    // filterBy validation — hard error on missing or non-selection refs.
    validate_filter_by_refs(spec)?;

    // Cross-filter column reachability — hard error when a cross-filter
    // provably targets a column a subscriber mark's (inline) source cannot
    // bind, so the raw DuckDB binder error never surfaces at interaction time.
    validate_crossfilter_columns(spec)?;

    // Interactor binding warnings.
    warnings.extend(validate_interactor_bindings(spec));

    // Interval sliders — the sliders themselves are collected by whoever
    // draws them; what analysis owes is the warning for every node that asked
    // for one and will not get one, so a control that never appears says why.
    let _ = build_interval_sliders(spec, &mut warnings);

    // Selection subscriber graph.
    let selection_subscribers = build_selection_subscriber_graph(spec);

    // Interactor bindings.
    let interactor_bindings = build_interactor_bindings(spec);

    // Brushable bindings: derived from interactor_bindings,
    // filtered to brush-compatible kinds, paired with parent plot channels.
    let brushable_bindings = build_brushable_bindings(spec);

    // Declared pan and pan-and-zoom bindings.
    let pan_zoom_bindings = build_pan_zoom_bindings(spec);

    // Legend producer bindings. Pushes a warning for an `as:` target that is
    // a plain value, and for a legend whose plot draws no column on its
    // channel.
    let legend_bindings = build_legend_bindings(spec, &mut warnings);

    // Highlight consumer bindings — pushes
    // HighlightBinding* / HighlightOnAggregate warnings for invalid `by:` refs
    // and aggregate-mark guards.
    let highlight_bindings = build_highlight_bindings(spec, &mut warnings);

    Ok(SpecAnalysis {
        subscriber_graph,
        dependency_edges,
        topological_order,
        selection_subscribers,
        interactor_bindings,
        brushable_bindings,
        pan_zoom_bindings,
        legend_bindings,
        highlight_bindings,
        warnings,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{parse_spec, Format};

    // Helper: build a SpecAnalysis with the given dependency edges, no
    // subscribers, no warnings — for topological_descendants tests.
    fn analysis_with_edges(edges: Vec<(&str, &str)>) -> SpecAnalysis {
        SpecAnalysis {
            subscriber_graph: SubscriberGraph::new(),
            dependency_edges: edges
                .into_iter()
                .map(|(f, t)| ParamEdge {
                    from: f.to_string(),
                    to: t.to_string(),
                })
                .collect(),
            topological_order: Vec::new(),
            selection_subscribers: SelectionSubscriberGraph::new(),
            interactor_bindings: Vec::new(),
            brushable_bindings: Vec::new(),
            pan_zoom_bindings: Vec::new(),
            legend_bindings: Vec::new(),
            highlight_bindings: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// topological_descendants on a simple linear chain
    /// A → B → C returns [A, B, C].
    #[test]
    fn topological_descendants_simple_chain() {
        let analysis = analysis_with_edges(vec![("A", "B"), ("B", "C")]);
        let order = topological_descendants(&analysis, "A");
        assert_eq!(
            order,
            vec!["A".to_string(), "B".to_string(), "C".to_string()]
        );
    }

    /// topological_descendants on the athletes.yaml corpus
    /// chain returns the expected descendant ordering.
    ///
    /// athletes.yaml DAG: category → query → hover (search input writes
    /// $query and reads $category; table input writes $hover and reads
    /// $query).
    #[test]
    fn topological_descendants_athletes_yaml() {
        let yaml = std::fs::read_to_string("vendor/mosaic-specs/yaml/athletes.yaml")
            .expect("athletes.yaml fixture must be readable");
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parse athletes.yaml");
        let analysis = analyse_spec(&parsed.spec).expect("analyse athletes.yaml");

        // Walk descendants from `category`.
        let order = topological_descendants(&analysis, "category");
        assert_eq!(order[0], "category", "root must be first");
        // hover depends on query (transitively on category) — must come after query.
        let pos_query = order
            .iter()
            .position(|n| n == "query")
            .expect("query in descendants");
        let pos_hover = order
            .iter()
            .position(|n| n == "hover")
            .expect("hover in descendants");
        assert!(
            pos_query < pos_hover,
            "query must precede hover; got order: {:?}",
            order
        );
        // Cross-check against analysis.topological_order projection over
        // the descendant set: positions must be consistent.
        let descendant_set: HashSet<&str> = order.iter().map(String::as_str).collect();
        let projected: Vec<&String> = analysis
            .topological_order
            .iter()
            .filter(|n| descendant_set.contains(n.as_str()))
            .collect();
        let projected_strs: Vec<String> = projected.into_iter().cloned().collect();
        assert_eq!(
            order, projected_strs,
            "topological_descendants must agree with analysis.topological_order projection"
        );
    }

    /// topological_descendants on a leaf root (no DAG edges
    /// out, possibly not in DAG at all) returns [root].
    #[test]
    fn topological_descendants_leaf_root() {
        // Root with zero outgoing edges, but present as a target of
        // another edge — its descendants are just [itself].
        let analysis = analysis_with_edges(vec![("upstream", "root")]);
        let order = topological_descendants(&analysis, "root");
        assert_eq!(order, vec!["root".to_string()]);

        // Root not present in the DAG at all (no edges): still returns
        // [root] (the coordinator must still update param_state).
        let empty_analysis = analysis_with_edges(vec![]);
        let order = topological_descendants(&empty_analysis, "isolated");
        assert_eq!(order, vec!["isolated".to_string()]);
    }

    // ----- v2 parent_plot helper -----
    #[test]
    fn parent_plot_helper() {
        // mark inside vconcat → plot
        assert_eq!(
            parent_plot("root/vconcat[0]/plot[1]/mark[dot]"),
            "root/vconcat[0]/plot[1]"
        );
        // mark inside plot at root level
        assert_eq!(parent_plot("root/plot[0]/mark[bar]"), "root/plot[0]");
        // interactor under a plot — same parent prefix as the mark
        assert_eq!(
            parent_plot("root/plot[0]/interactor[intervalX]"),
            "root/plot[0]"
        );
        // mark not inside any plot — degenerate fallback returns input unchanged
        assert_eq!(parent_plot("root/mark[dot]"), "root/mark[dot]");
        // root only — no plot in path
        assert_eq!(parent_plot("root"), "root");
        // multi-digit plot index
        assert_eq!(parent_plot("root/plot[12]/mark[line]"), "root/plot[12]");
        // no /plot[ but contains substring "plot" — must not match
        assert_eq!(parent_plot("root/plotter[0]"), "root/plotter[0]");
        // nested concat hierarchy
        assert_eq!(
            parent_plot("root/hconcat[2]/vconcat[0]/plot[3]/mark[dot]"),
            "root/hconcat[2]/vconcat[0]/plot[3]"
        );
    }

    // ----- plot_node_path stable plot identity -----
    #[test]
    fn crossfilter_plot_node_path_is_item_index_stable() {
        // A plot's mark and its brushing interactor have different item
        // indices, but must resolve to the SAME plot identity.
        assert_eq!(
            plot_node_path("root/hconcat[0]/plot[0]/mark[dot]"),
            "root/hconcat[0]"
        );
        assert_eq!(
            plot_node_path("root/hconcat[0]/plot[1]/interactor[intervalX]"),
            "root/hconcat[0]",
            "interactor (item 1) collapses to the same plot node as the mark (item 0)"
        );
        // Root-level plot → the plot node is `root`.
        assert_eq!(plot_node_path("root/plot[2]/mark[bar]"), "root");
        // Distinct plots in a concat stay distinct.
        assert_eq!(
            plot_node_path("root/vconcat[0]/plot[0]/mark[dot]"),
            "root/vconcat[0]"
        );
        assert_eq!(
            plot_node_path("root/vconcat[1]/plot[0]/mark[line]"),
            "root/vconcat[1]"
        );
        // No /plot[ segment → unchanged. "plotter" must not match.
        assert_eq!(plot_node_path("root/mark[dot]"), "root/mark[dot]");
        assert_eq!(plot_node_path("root/plotter[0]"), "root/plotter[0]");
        // Nested plot-in-plot: strip only the deepest /plot[ segment, so the
        // nested plot's mark and a nested interactor still agree.
        assert_eq!(
            plot_node_path("root/plot[0]/plot[1]/mark[dot]"),
            "root/plot[0]"
        );
    }

    // typed fields on Input
    #[test]
    fn input_typed_fields_extracted() {
        let yaml = r#"
data:
  athletes: { file: athletes.csv }
params:
  category: Athlete
input: menu
as: $category
from: athletes
column: athlete
filterBy: $category
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let root = out.spec.root.as_ref().expect("has root");
        if let Component::Input(inp) = root {
            assert_eq!(
                inp.as_param.as_ref().map(|p| p.0.as_str()),
                Some("category")
            );
            assert_eq!(inp.from_source.as_deref(), Some("athletes"));
            assert_eq!(
                inp.filter_by.as_ref().map(|p| p.0.as_str()),
                Some("category")
            );
            // `as`, `from`, `filterBy` should NOT be in options
            assert!(!inp.options.contains_key("as"));
            assert!(!inp.options.contains_key("from"));
            assert!(!inp.options.contains_key("filterBy"));
            // `column` should still be in options
            assert!(inp.options.contains_key("column"));
        } else {
            panic!("expected Component::Input, got {root:?}");
        }
    }

    #[test]
    fn input_no_typed_fields() {
        let yaml = r#"
input: slider
min: 0
max: 100
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let root = out.spec.root.as_ref().expect("has root");
        if let Component::Input(inp) = root {
            assert!(inp.as_param.is_none());
            assert!(inp.from_source.is_none());
            assert!(inp.filter_by.is_none());
        } else {
            panic!("expected Component::Input");
        }
    }

    // subscriber graph
    #[test]
    fn subscriber_graph_basic() {
        let yaml = r#"
params:
  threshold: 42
plot:
  - mark: dot
    x: { channel: "delay" }
    filterBy: $threshold
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let graph = build_subscriber_graph(&out.spec);
        let subs = graph.get("threshold").expect("has threshold");
        assert!(!subs.is_empty(), "threshold should have subscribers");
    }

    /// a param embedded in a `data.filter` SQL
    /// expression subscribes the mark, so propagate_param re-executes it.
    /// Previously, collect_spec_value_subscribers ignored Expressions.
    #[test]
    fn expression_param_subscribes() {
        let yaml = r#"
params:
  k: 0
data:
  t: [{ x: 1 }, { x: 5 }]
plot:
  - mark: dot
    data: { from: t, filter: "x > $k" }
    x: x
    y: x
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let graph = build_subscriber_graph(&out.spec);
        let subs = graph
            .get("k")
            .expect("filter param k should have subscribers");
        assert!(
            subs.iter().any(|p| p.0.contains("mark[dot]")),
            "the data.filter param k should subscribe the dot mark; got {:?}",
            subs
        );
    }

    #[test]
    fn subscriber_graph_multiple_subscribers() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
vconcat:
  - plot:
    - mark: dot
      data: { from: t1, filterBy: $brush }
  - plot:
    - mark: line
      data: { from: t2, filterBy: $brush }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let graph = build_subscriber_graph(&out.spec);
        let subs = graph.get("brush").expect("has brush");
        assert!(
            subs.len() >= 2,
            "brush should have at least 2 subscribers, got {}",
            subs.len()
        );
    }

    // dead param warning
    #[test]
    fn dead_param_warning() {
        let yaml = r#"
params:
  unused: 42
plot:
  - mark: dot
    x: delay
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::DeadParam { name } if name == "unused")),
            "should warn about dead param 'unused'"
        );
    }

    #[test]
    fn a_page_of_rows_alone_reads_its_one_source_and_uses_its_selection() {
        let page = |data: &str, root: &str| {
            let yaml =
                format!("params:\n  k: 1\n  sel: {{ select: crossfilter }}\ndata:\n{data}{root}");
            parse_spec(&yaml, Format::Yaml).expect("parses").spec
        };
        let one = "  t: { file: t.parquet }\n";
        let spec = page(one, "vconcat: []\n");
        assert_eq!(
            rows_page(&spec),
            Some(RowsPage {
                source: "t",
                filter_by: Some("sel")
            })
        );
        let dead: Vec<String> = analyse_spec(&spec)
            .expect("analysis succeeds")
            .warnings
            .into_iter()
            .filter_map(|w| match w {
                ParseWarning::DeadParam { name } => Some(name),
                _ => None,
            })
            .collect();
        assert_eq!(dead, ["k"], "only the parameter nothing reads is unused");

        // A file read through a query over it is one table, the query's,
        // whether or not a second select wraps the first.
        for sql in [
            r#"SELECT * REPLACE (x AS "a") FROM "t""#,
            r#"SELECT *, b FROM (SELECT * FROM "t")"#,
            "select * from t",
        ] {
            let cast = format!("  t: {{ file: t.csv }}\n  u: '{sql}'\n");
            assert_eq!(
                rows_page(&page(&cast, "vconcat: []\n")).map(|p| p.source.to_string()),
                Some("u".to_string()),
                "{sql}"
            );
        }

        // Two tables do not say whose rows, and a page with a plot has marks.
        // A name that only starts with another's is a different table.
        let apart = "  t: { file: t.csv }\n  u: 'SELECT * FROM t_old'\n";
        assert_eq!(rows_page(&page(apart, "vconcat: []\n")), None);
        let two = "  t: { file: t.parquet }\n  u: { file: u.parquet }\n";
        assert_eq!(rows_page(&page(two, "vconcat: []\n")), None);
        let plot = "vconcat:\n  - plot:\n    - { mark: dot, data: { from: t }, x: a, y: b }\n";
        assert_eq!(rows_page(&page(one, plot)), None);
    }

    #[test]
    fn no_dead_param_when_referenced() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
plot:
  - mark: dot
    data: { from: t1, filterBy: $brush }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            !analysis
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::DeadParam { .. })),
            "should not warn about referenced param"
        );
    }

    // topological ordering
    #[test]
    fn topological_order_chain() {
        let yaml = r#"
params:
  category: All
  query: ""
vconcat:
  - input: menu
    as: $category
    from: athletes
    column: sport
  - input: search
    filterBy: $category
    as: $query
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let (_, order) = build_dependency_dag(&out.spec).expect("no cycle");
        let cat_pos = order.iter().position(|n| n == "category");
        let query_pos = order.iter().position(|n| n == "query");
        assert!(
            cat_pos.is_some() && query_pos.is_some(),
            "both params should be in topological order"
        );
        assert!(
            cat_pos.unwrap() < query_pos.unwrap(),
            "category should come before query in topological order"
        );
    }

    // cycle detection
    #[test]
    fn cycle_detected() {
        let yaml = r#"
params:
  a: 1
  b: 2
vconcat:
  - input: menu
    filterBy: $a
    as: $b
  - input: menu
    filterBy: $b
    as: $a
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let result = build_dependency_dag(&out.spec);
        assert!(result.is_err(), "should detect cycle");
        if let Err(ParseError::SchemaViolation { detail, .. }) = result {
            assert!(
                detail.contains("circular"),
                "error should mention circular: {detail}"
            );
        }
    }

    /// Whether the spec's inputs raise a `ParamTypeMismatch` on `param`.
    fn warns_on(source: &str, param: &str) -> bool {
        let out = parse_spec(source, Format::Yaml).expect("parses");
        check_param_type_mismatches(&out.spec)
            .iter()
            .any(|w| matches!(w, ParseWarning::ParamTypeMismatch { param: p, .. } if p == param))
    }

    /// **A slider bound to a selection param warns iff it declares no
    /// `select:`** — the pair, and the negative arm is the one that matters.
    ///
    /// Dropping `select:` must bring the warning back. Without that assertion
    /// a test cannot tell a rule that reads `select:` from a rule that has
    /// been deleted: both keep the legal arm quiet, and only one still catches
    /// a bare number published into a clause list. Deleting it is what
    /// happened, and nothing here failed.
    #[test]
    fn a_slider_bound_to_a_selection_warns_only_without_select() {
        // Arm 1: WITH `select:` — the vendored athlete-height.yaml shape. The
        // slider parses as an `Input` and publishes an interval clause into the
        // selection it names, which is upstream-legal, so no mismatch may be
        // raised.
        let legal = r#"
params:
  brush: { select: crossfilter }
input: slider
select: interval
as: $brush
column: batch
from: t
"#;
        assert!(
            !warns_on(legal, "brush"),
            "a slider carrying `select:` publishes a clause — upstream-legal"
        );

        // Arm 2: a bare slider with neither `select:` nor a column/field to
        // predicate over publishes a bare number into a clause list — the
        // genuine mismatch.
        let bare = r#"
params:
  brush: { select: crossfilter }
input: slider
as: $brush
min: 0
max: 10
"#;
        assert!(
            warns_on(bare, "brush"),
            "a bare slider with no `select:` or `column:`/`field:` publishes a \
             number, and a number is not a clause — must warn"
        );

        // Arm 2b: per Mosaic 0.36.0, a slider targeting a selection with a
        // `column:` and omitted `select:` defaults to `select: point`.
        let implicit_point = r#"
params:
  brush: { select: single }
input: slider
as: $brush
column: batch
from: t
"#;
        assert!(
            !warns_on(implicit_point, "brush"),
            "a selection-bound slider with `column:` defaults `select:` to point"
        );
        let parsed = parse_spec(implicit_point, Format::Yaml).expect("parses");
        let mut slider_warnings = Vec::new();
        let sliders = build_interval_sliders(&parsed.spec, &mut slider_warnings);
        assert!(slider_warnings.is_empty(), "{slider_warnings:?}");
        assert_eq!(sliders.len(), 1);
        assert!(sliders[0].is_point, "omitted select defaults to point");

        // Arm 3: the other direction, unchanged — a selection-producing
        // widget cannot write into a scalar param.
        let genuine = r#"
params:
  count: 42
input: table
as: $count
"#;
        assert!(
            warns_on(genuine, "count"),
            "a selection widget writing a scalar param is still a mismatch"
        );
    }

    /// **A node carrying both `input:` and `select:` is an input, not an
    /// interactor** — `walk_component` tests `input` first, giving a slider
    /// carrying `select: interval` or `select: point` a place on the page.
    #[test]
    fn input_carrying_select_parses_as_an_input() {
        let src = r#"
params:
  brush: { select: crossfilter }
input: slider
select: interval
as: $brush
column: batch
from: t
"#;
        let out = parse_spec(src, Format::Yaml).expect("parses");
        assert!(
            matches!(out.spec.root, Some(Component::Input(_))),
            "`input` wins the discriminator: {:?}",
            out.spec.root
        );

        let point_src = r#"
params:
  brush: { select: single }
input: slider
select: point
as: $brush
column: batch
from: t
"#;
        let out = parse_spec(point_src, Format::Yaml).expect("select: point parses");
        assert!(
            matches!(out.spec.root, Some(Component::Input(_))),
            "`select: point` parses as an input: {:?}",
            out.spec.root
        );
    }

    /// `select:` reclassifies the widget itself, whatever its kind — the unit
    /// the rule above rests on.
    #[test]
    fn select_makes_a_widget_publish_a_selection_whatever_its_kind() {
        let mut options = IndexMap::new();
        options.insert(
            "select".to_string(),
            ValueOrParamRef::Value(SpecValue::String("interval".to_string())),
        );
        let input = Input {
            kind: InputKind::Slider,
            status: crate::vocab::ImplStatus::Implemented,
            as_param: Some(ParamRef("brush".to_string())),
            from_source: None,
            filter_by: None,
            options,
        };
        assert_eq!(
            WidgetOutputType::from_input(&input),
            WidgetOutputType::Selection,
            "a widget carrying `select:` publishes a clause"
        );
        assert_eq!(
            WidgetOutputType::from_input_kind(input.kind),
            WidgetOutputType::ScalarNumeric,
            "…and its KIND alone says otherwise, which is why the type checker \
             cannot classify by kind"
        );
        assert!(
            !ParamDeclaredType::Selection
                .is_incompatible_with(WidgetOutputType::from_input(&input)),
            "so binding it to a selection param is legal"
        );
        assert!(
            ParamDeclaredType::Selection
                .is_incompatible_with(WidgetOutputType::from_input_kind(input.kind)),
            "…while classifying by kind would call the same widget an error"
        );
    }

    /// The vendored, byte-for-byte unmodified upstream spec analyses clean of
    /// `ParamTypeMismatch`.
    #[test]
    fn vendored_athlete_height_raises_no_param_type_mismatch() {
        let source = include_str!("../vendor/mosaic-specs/yaml/athlete-height.yaml");
        let out = parse_spec(source, Format::Yaml).expect("vendored spec parses");
        let warnings = check_param_type_mismatches(&out.spec);
        assert!(
            warnings.is_empty(),
            "unmodified upstream athlete-height.yaml must raise no param type \
             mismatch; got {warnings:?}"
        );
    }

    #[test]
    fn table_to_scalar_mismatch() {
        let yaml = r#"
params:
  count: 42
input: table
as: $count
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let warnings = check_param_type_mismatches(&out.spec);
        assert!(
            warnings.iter().any(
                |w| matches!(w, ParseWarning::ParamTypeMismatch { param, .. } if param == "count")
            ),
            "table writing to scalar param should produce mismatch"
        );
    }

    #[test]
    fn slider_to_numeric_no_mismatch() {
        let yaml = r#"
params:
  threshold: 42
input: slider
as: $threshold
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let warnings = check_param_type_mismatches(&out.spec);
        assert!(
            !warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::ParamTypeMismatch { .. })),
            "slider writing to numeric param should not produce mismatch"
        );
    }

    // type enum constructors
    #[test]
    fn widget_output_type_mapping() {
        assert_eq!(
            WidgetOutputType::from_input_kind(InputKind::Slider),
            WidgetOutputType::ScalarNumeric
        );
        assert_eq!(
            WidgetOutputType::from_input_kind(InputKind::Menu),
            WidgetOutputType::ScalarString
        );
        assert_eq!(
            WidgetOutputType::from_input_kind(InputKind::Search),
            WidgetOutputType::ScalarString
        );
        assert_eq!(
            WidgetOutputType::from_input_kind(InputKind::Table),
            WidgetOutputType::Selection
        );
    }

    #[test]
    fn param_declared_type_mapping() {
        assert_eq!(
            ParamDeclaredType::from_param_node(&ParamNode::Value(SpecValue::Integer(42))),
            ParamDeclaredType::ScalarNumeric
        );
        assert_eq!(
            ParamDeclaredType::from_param_node(&ParamNode::Value(SpecValue::Float(2.5))),
            ParamDeclaredType::ScalarNumeric
        );
        assert_eq!(
            ParamDeclaredType::from_param_node(&ParamNode::Value(SpecValue::String("hi".into()))),
            ParamDeclaredType::ScalarString
        );
        assert_eq!(
            ParamDeclaredType::from_param_node(&ParamNode::Value(SpecValue::Bool(true))),
            ParamDeclaredType::ScalarBool
        );
        assert_eq!(
            ParamDeclaredType::from_param_node(&ParamNode::Value(SpecValue::Array(vec![]))),
            ParamDeclaredType::Array
        );
        // Test selection param type via parsing
        let yaml = "params:\n  brush: { select: crossfilter }\n";
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let brush = out.spec.params.get("brush").expect("has brush");
        assert_eq!(
            ParamDeclaredType::from_param_node(brush),
            ParamDeclaredType::Selection
        );
    }

    // integrated analysis
    #[test]
    fn analyse_spec_integration_subscriber_graph_and_dead_params() {
        let yaml = r#"
params:
  category: { select: intersect }
  unused: 99
vconcat:
  - input: menu
    as: $category
    from: athletes
    column: sport
  - plot:
    - mark: dot
      data: { from: t1, filterBy: $category }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        // subscriber graph present
        assert!(analysis.subscriber_graph.contains_key("category"));
        assert!(analysis.subscriber_graph.contains_key("unused"));
        // topological order present
        assert!(!analysis.topological_order.is_empty());
        // dead param warning for 'unused'
        assert!(analysis
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::DeadParam { name } if name == "unused")));
    }

    // empty spec produces empty analysis
    #[test]
    fn empty_spec_no_warnings() {
        let yaml = r#"
data:
  flights: { file: flights.parquet }
plot:
  - mark: dot
    x: delay
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(analysis.subscriber_graph.is_empty());
        assert!(analysis.dependency_edges.is_empty());
        assert!(analysis.topological_order.is_empty());
        assert!(analysis.warnings.is_empty());
    }

    // vendored specs with inputs parse correctly
    #[test]
    fn vendored_specs_parse_with_typed_fields() {
        use std::path::PathBuf;
        let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("vendor")
            .join("mosaic-specs")
            .join("yaml");
        let mut tested = 0;
        for entry in std::fs::read_dir(&corpus)
            .expect("corpus dir exists")
            .flatten()
        {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read");
            let out = parse_spec(&source, Format::Yaml)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));

            // Walk the component tree looking for Input nodes
            fn check_inputs(c: &Component, path: &str) {
                match c {
                    Component::Input(inp) => {
                        // If the original spec had `as:`, it should be in as_param, not options
                        assert!(
                            !inp.options.contains_key("as"),
                            "{path}: 'as' should be extracted to as_param, not in options"
                        );
                        assert!(
                            !inp.options.contains_key("from"),
                            "{path}: 'from' should be extracted to from_source, not in options"
                        );
                        assert!(
                            !inp.options.contains_key("filterBy"),
                            "{path}: 'filterBy' should be extracted to filter_by, not in options"
                        );
                    }
                    Component::Plot(p) => {
                        for item in &p.items {
                            check_inputs(item, path);
                        }
                    }
                    Component::HConcat(c) | Component::VConcat(c) => {
                        for item in &c.items {
                            check_inputs(item, path);
                        }
                    }
                    _ => {}
                }
            }

            if let Some(root) = &out.spec.root {
                check_inputs(root, &path.display().to_string());
            }
            tested += 1;
        }
        assert!(tested > 0, "no vendored specs found");
    }

    // -----------------------------------------------------------------------
    // cfs (cross-filtered selections) tests
    // -----------------------------------------------------------------------

    // filterBy on mark data naming an undeclared selection
    #[test]
    fn a_mark_may_be_filtered_by_an_undeclared_selection() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
plot:
  - mark: dot
    data: { from: t1, filterBy: $missing }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        analyse_spec(&out.spec).expect("naming a selection creates it");
    }

    // filterBy on mark data referencing a value param → error
    #[test]
    fn filterby_mark_value_param() {
        let yaml = r#"
params:
  threshold: 42
plot:
  - mark: dot
    data: { from: t1, filterBy: $threshold }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let err = analyse_spec(&out.spec).unwrap_err();
        match err {
            ParseError::SchemaViolation { detail, .. } => {
                assert!(
                    detail.contains("threshold"),
                    "error should name the param: {detail}"
                );
                assert!(
                    detail.contains("selection"),
                    "error should mention selection: {detail}"
                );
            }
            other => panic!("expected SchemaViolation, got {other:?}"),
        }
    }

    // filterBy on an input naming an undeclared selection
    #[test]
    fn an_input_may_be_filtered_by_an_undeclared_selection() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
input: menu
filterBy: $ghost
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        analyse_spec(&out.spec).expect("naming a selection creates it");
    }

    // filterBy on input referencing a value param → error
    #[test]
    fn filterby_input_value_param() {
        let yaml = r#"
params:
  x: 1
input: menu
filterBy: $x
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let err = analyse_spec(&out.spec).unwrap_err();
        match err {
            ParseError::SchemaViolation { detail, .. } => {
                assert!(
                    detail.contains("x"),
                    "error should name the param: {detail}"
                );
                assert!(
                    detail.contains("selection"),
                    "error should mention selection: {detail}"
                );
            }
            other => panic!("expected SchemaViolation, got {other:?}"),
        }
    }

    // interactor as: missing param → warning
    #[test]
    fn interactor_binding_missing() {
        let yaml = r#"
plot:
  - select: intervalX
    as: $ghost
  - mark: dot
    x: delay
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w, ParseWarning::InteractorBindingMissing { name } if name == "ghost"
            )),
            "should warn about missing interactor binding target"
        );
    }

    /// An undeclared selection a mark filters by or highlights on is a working
    /// one, so nothing is said about it.
    #[test]
    fn an_undeclared_selection_something_reads_raises_nothing() {
        for reader in [
            "  - mark: dot\n    data: { from: t, filterBy: $brush }\n    x: delay\n",
            "  - mark: dot\n    data: { from: t }\n    x: delay\n  - select: highlight\n    by: $brush\n",
        ] {
            let yaml = format!("plot:\n{reader}  - select: intervalX\n    as: $brush\n");
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
            assert!(analysis.warnings.is_empty(), "{:?}", analysis.warnings);
        }
    }

    #[test]
    fn an_undeclared_selection_a_heatmap_highlight_reads_is_not_missing() {
        let yaml = "plot:\n  - mark: heatmap\n    data: { from: t }\n    x: delay\n    y: dist\n  - select: intervalX\n    as: $brush\n  - select: highlight\n    by: $brush\n";
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let warnings = analyse_spec(&out.spec).expect("analysis succeeds").warnings;
        assert!(
            warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::HighlightOnAggregate { .. })),
            "{warnings:?}"
        );
        assert!(
            !warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InteractorBindingMissing { .. })),
            "{warnings:?}"
        );
    }

    // interactor as: value param → warning
    #[test]
    fn interactor_binding_non_selection() {
        let yaml = r#"
params:
  count: 42
plot:
  - select: intervalX
    as: $count
  - mark: dot
    x: delay
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w, ParseWarning::InteractorBindingNonSelection { name } if name == "count"
            )),
            "should warn about interactor binding to non-selection param"
        );
    }

    // selection subscriber graph
    #[test]
    fn selection_subscriber_graph() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
vconcat:
  - plot:
    - mark: dot
      data: { from: t1, filterBy: $brush }
  - plot:
    - mark: line
      data: { from: t2, filterBy: $brush }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let graph = build_selection_subscriber_graph(&out.spec);
        let subs = graph.get("brush").expect("has brush");
        assert!(
            subs.len() >= 2,
            "brush should have at least 2 subscribers, got {}",
            subs.len()
        );
    }

    #[test]
    fn selection_subscriber_graph_excludes_value_params() {
        let yaml = r#"
params:
  threshold: 42
  brush: { select: crossfilter }
plot:
  - mark: dot
    data: { from: t1, filterBy: $brush }
    x: $threshold
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let graph = build_selection_subscriber_graph(&out.spec);
        // threshold is a value param, should NOT appear in selection subscriber graph
        assert!(
            !graph.contains_key("threshold"),
            "value param should not be in selection subscriber graph"
        );
        // brush is a selection, should appear
        assert!(graph.contains_key("brush"));
    }

    // interactor bindings
    #[test]
    fn interactor_bindings() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
vconcat:
  - plot:
    - select: intervalX
      as: $brush
    - mark: dot
      data: { from: t1, filterBy: $brush }
  - plot:
    - select: intervalX
      as: $brush
    - mark: line
      data: { from: t2, filterBy: $brush }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let bindings = build_interactor_bindings(&out.spec);
        assert_eq!(bindings.len(), 2, "should have 2 interactor bindings");
        assert!(
            bindings.iter().all(|b| b.selection == "brush"),
            "all bindings should target brush"
        );
    }

    // SpecAnalysis integration with new fields
    #[test]
    fn analyse_spec_integration_selection_subscribers_and_bindings() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
vconcat:
  - plot:
    - select: intervalX
      as: $brush
    - mark: dot
      data: { from: flights, filterBy: $brush }
  - plot:
    - select: intervalX
      as: $brush
    - mark: rectY
      data: { from: flights, filterBy: $brush }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");

        // selection_subscribers present
        assert!(analysis.selection_subscribers.contains_key("brush"));
        let subs = analysis.selection_subscribers.get("brush").unwrap();
        assert!(
            subs.len() >= 2,
            "brush should have at least 2 selection subscribers"
        );

        // interactor_bindings present
        assert_eq!(analysis.interactor_bindings.len(), 2);
        assert!(analysis
            .interactor_bindings
            .iter()
            .all(|b| b.selection == "brush"));

        // No errors — valid crossfilter spec
    }

    // vendored corpus passes analyse_spec
    #[test]
    fn vendored_corpus_passes_analyse() {
        use std::path::PathBuf;
        let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("vendor")
            .join("mosaic-specs")
            .join("yaml");
        let mut tested = 0;
        for entry in std::fs::read_dir(&corpus)
            .expect("corpus dir exists")
            .flatten()
        {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read");
            let out = parse_spec(&source, Format::Yaml)
                .unwrap_or_else(|e| panic!("{}: parse failed: {e}", path.display()));
            analyse_spec(&out.spec)
                .unwrap_or_else(|e| panic!("{}: analyse_spec failed: {e}", path.display()));
            tested += 1;
        }
        assert!(tested > 0, "no vendored specs found");
    }

    // round-trip preserved (filterBy on selection still round-trips)
    #[test]
    fn round_trip_with_selection_filterby() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
plot:
  - mark: dot
    data: { from: flights, filterBy: $brush }
  - select: intervalX
    as: $brush
"#;
        let a = parse_spec(yaml, Format::Yaml).expect("first parse");
        let serialised = serde_yaml::to_string(&a.spec).expect("serialise");
        let b = parse_spec(&serialised, Format::Yaml).expect("second parse");
        assert_eq!(a.spec, b.spec, "round-trip should produce equal Specs");
    }

    // -----------------------------------------------------------------------
    // cfs3 — brushable_bindings derived view (v3)
    // -----------------------------------------------------------------------

    /// **An interval brush is not installed over a curved projection.** The
    /// parser warns (`IntervalBrushUnderCurvedProjection`); this is the half
    /// that makes the warning true, because a binding that exists is a binding
    /// the shell hosts a gesture for.
    ///
    /// A rectangle swept in pixels has a rectangle of longitudes and latitudes
    /// behind it only when `u` depends on the longitude alone and `v` on the
    /// latitude alone. Under a conic or an azimuthal the `BETWEEN` bounds the
    /// brush would build name a region nobody swept — and it would look exactly
    /// like a brush that worked.
    /// A brush on a plot whose first layer is a `geo` backdrop sweeps the columns of the first
    /// layer that names them: the countries drawn behind a map's points have no `x` or `y` of
    /// their own, so the points' longitude and latitude are what the sweep bounds.
    #[test]
    fn a_brush_over_a_geo_backdrop_reads_the_points_columns() {
        let yaml = "params:\n  sel: { select: crossfilter }\nplot:\n  \
                    - mark: geo\n    data: { from: countries }\n  \
                    - mark: dot\n    data: { from: t }\n    x: longitude\n    y: latitude\n  \
                    - select: intervalXY\n    as: $sel\n";
        let bindings =
            build_brushable_bindings(&parse_spec(yaml, Format::Yaml).expect("parses").spec);
        assert_eq!(bindings.len(), 1);
        assert_eq!(
            (
                bindings[0].channels.x.clone(),
                bindings[0].channels.y.clone()
            ),
            (
                Some(ChannelField::Column("longitude".into())),
                Some(ChannelField::Column("latitude".into()))
            )
        );
    }

    /// The columns a brush on a plot of `marks` sweeps, as `(x, y)` names.
    fn swept(marks: &str) -> (Option<String>, Option<String>) {
        let yaml = format!(
            "params:\n  sel: {{ select: crossfilter }}\nplot:\n{marks}  \
             - {{ select: intervalXY, as: $sel }}\n"
        );
        let bindings =
            build_brushable_bindings(&parse_spec(&yaml, Format::Yaml).expect("parses").spec);
        assert_eq!(bindings.len(), 1);
        let name = |field: &Option<ChannelField>| field.as_ref().map(|f| f.name().to_string());
        (name(&bindings[0].channels.x), name(&bindings[0].channels.y))
    }

    /// A frame is drawn around a plot's marks and names no column, so a brush over one sweeps
    /// the columns of the marks inside it.
    #[test]
    fn a_brush_over_a_frame_reads_the_columns_of_the_marks_inside_it() {
        assert_eq!(
            swept(
                "  - { mark: frame, stroke: '#ccc' }\n  \
                 - { mark: dot, data: { from: t }, x: bill_length, y: body_mass }\n"
            ),
            (Some("bill_length".into()), Some("body_mass".into()))
        );
    }

    /// Each axis is looked up on its own, so a mark that names a column on one axis alone
    /// leaves the other to an earlier mark, and the mark nearest the brush that names an
    /// axis gives its column.
    #[test]
    fn a_brush_looks_up_each_axis_on_its_own() {
        assert_eq!(
            swept(
                "  - { mark: dot, data: { from: t }, x: other, y: price }\n  \
                 - { mark: ruleX, data: { from: t }, x: day }\n"
            ),
            (Some("day".into()), Some("price".into()))
        );
    }

    /// A brush reads the last mark before it on each axis and ignores a mark
    /// written after it, matching Mosaic's placement rule.
    #[test]
    fn a_brush_reads_the_last_mark_before_it_and_ignores_later_ones() {
        let after_rule = "params:\n  sel: { select: crossfilter }\nplot:\n  \
                          - { mark: dot, data: { from: t }, x: price, y: weight }\n  \
                          - { mark: ruleX, data: { from: t }, x: target }\n  \
                          - { select: intervalX, as: $sel }\n";
        let before_rule = "params:\n  sel: { select: crossfilter }\nplot:\n  \
                           - { mark: dot, data: { from: t }, x: price, y: weight }\n  \
                           - { select: intervalX, as: $sel }\n  \
                           - { mark: ruleX, data: { from: t }, x: target }\n";
        let x_of = |yaml: &str| {
            let bindings =
                build_brushable_bindings(&parse_spec(yaml, Format::Yaml).expect("parses").spec);
            assert_eq!(bindings.len(), 1);
            bindings[0]
                .channels
                .x
                .as_ref()
                .map(|f| f.name().to_string())
        };
        assert_eq!(x_of(after_rule).as_deref(), Some("target"));
        assert_eq!(x_of(before_rule).as_deref(), Some("price"));
    }

    /// A plot whose marks name no column on an axis has nothing there to sweep.
    #[test]
    fn a_brush_over_marks_with_no_columns_reads_none() {
        assert_eq!(swept("  - { mark: frame }\n"), (None, None));
    }

    #[test]
    fn an_interval_brush_is_not_installed_over_a_curved_projection() {
        let spec_with = |projection: &str| {
            let attrs = if projection.is_empty() {
                String::new()
            } else {
                format!("projectionType: {projection}\n")
            };
            let yaml = format!(
                "params:\n  brush: {{ select: crossfilter }}\nplot:\n  \
                 - select: intervalXY\n    as: $brush\n  \
                 - mark: dot\n    data: {{ from: t }}\n    x: lon\n    y: lat\n{attrs}"
            );
            build_brushable_bindings(&parse_spec(&yaml, Format::Yaml).expect("parses").spec)
        };
        // No projection, and the four whose axes invert separately: the brush
        // stands, because its per-axis inverse is exact.
        for keeps in ["", "equirectangular", "identity", "reflect-y", "mercator"] {
            assert_eq!(
                spec_with(keeps).len(),
                1,
                "`{keeps}` must keep its intervalXY binding"
            );
        }
        // The curved ones: no binding at all, so no gesture is hosted.
        for refuses in [
            "orthographic",
            "albers",
            "equal-earth",
            "conic-conformal",
            "stereographic",
            "transverse-mercator",
        ] {
            assert!(
                spec_with(refuses).is_empty(),
                "`{refuses}` must install no interval brush"
            );
        }
        // And the refusal is about the INTERVAL kinds specifically: a toggle on
        // the same curved plot is untouched, because a category click has no
        // axis to invert.
        let toggle = "params:\n  sel: { select: crossfilter }\nplot:\n  \
                      - select: toggleX\n    as: $sel\n  \
                      - mark: dot\n    data: { from: t }\n    x: lon\n    y: lat\n\
                      projectionType: orthographic\n";
        assert_eq!(
            build_brushable_bindings(&parse_spec(toggle, Format::Yaml).expect("parses").spec).len(),
            1,
            "a toggle over a curved projection is untouched"
        );
    }

    /// build_brushable_bindings filters interactor_bindings to
    /// brush-compatible kinds (IntervalX/Y/XY) and pairs each with the
    /// parent plot's resolved channel columns. Non-brushable interactors
    /// (panZoom etc.) are excluded.
    #[test]
    fn brushable_bindings_built() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
plot:
  - select: intervalXY
    as: $brush
  - select: panZoom
  - mark: dot
    data: { from: flights, filterBy: $brush }
    x: speed
    y: delay
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");

        assert_eq!(
            analysis.brushable_bindings.len(),
            1,
            "panZoom is filtered out — exactly one brushable binding remains"
        );
        let bb = &analysis.brushable_bindings[0];
        assert_eq!(
            bb.interactor_path,
            ComponentPath("root/plot[0]/interactor[intervalXY]".to_string()),
            "path uses kind.wire_name() per analysis convention"
        );
        assert_eq!(
            bb.parent_plot,
            ComponentPath("root".to_string()),
            "contributor identity is the stable plot-node path (here the root \
             plot), NOT the interactor's item-index path — so it matches the \
             subscriber mark's plot_node_path for self-exclusion"
        );
        assert_eq!(bb.selection, "brush");
        assert_eq!(bb.kind, BrushKind::IntervalXY);
        assert_eq!(
            bb.channels.x,
            Some(ChannelField::Column("speed".to_string()))
        );
        assert_eq!(
            bb.channels.y,
            Some(ChannelField::Column("delay".to_string()))
        );
    }

    /// Sub-clause c — spec-side property: a plot containing only
    /// non-brushable interactors (panZoom) produces zero brushable bindings.
    /// Asserts the property "non-brushable kinds excluded from
    /// brushable_bindings" without coupling to the UI-side BrushKind::Point
    /// naming.
    #[test]
    fn non_brushable_kinds_excluded() {
        let yaml = r#"
params: {}
plot:
  - select: panZoom
  - mark: dot
    data: { from: flights }
    x: speed
    y: delay
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis.brushable_bindings.is_empty(),
            "panZoom-only plot must yield no brushable bindings: {:?}",
            analysis.brushable_bindings
        );
    }

    /// cfs point-selection: a `toggleX` interactor becomes a
    /// brushable binding of kind `PointX` carrying the plot's x column; a
    /// `toggleY` becomes `PointY` on the y column. This wires point selections
    /// into the same binding pipeline the interval brushes use.
    #[test]
    fn toggle_x_y_produce_point_bindings() {
        let yaml = r#"
params:
  sel: { select: single }
plot:
  - select: toggleX
    as: $sel
  - select: toggleY
    as: $sel
  - mark: dot
    data: { from: flights, filterBy: $sel }
    x: speed
    y: delay
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");

        let kinds: Vec<(BrushKind, Option<&str>, Option<&str>)> = analysis
            .brushable_bindings
            .iter()
            .map(|b| {
                (
                    b.kind,
                    b.channels.x.as_ref().map(ChannelField::name),
                    b.channels.y.as_ref().map(ChannelField::name),
                )
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                (BrushKind::PointX, Some("speed"), Some("delay")),
                (BrushKind::PointY, Some("speed"), Some("delay")),
            ],
            "toggleX→PointX and toggleY→PointY, each carrying the plot's channels"
        );
    }

    // -----------------------------------------------------------------------
    // Cross-filter column reachability validation
    // -----------------------------------------------------------------------

    /// AC — validation-time diagnosis: a cross-filter whose producer plot
    /// brushes a column absent from a subscriber mark's inline source is
    /// rejected by `analyse_spec`, naming the mark, the column, and the
    /// projected alternatives.
    #[test]
    fn crossfilter_column_unprojected_diagnoses_mark_column_alternatives() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  a:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
  b:
    - { p: 1, q: 10 }
    - { p: 2, q: 20 }
hconcat:
  - plot:
    - mark: dot
      data: { from: a }
      x: x
      y: y
    - select: intervalX
      as: $brush
  - plot:
    - mark: dot
      data: { from: b, filterBy: $brush }
      x: p
      y: q
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let err = analyse_spec(&out.spec).expect_err("must reject unbindable cross-filter");
        match err {
            ParseError::CrossfilterColumnUnprojected {
                mark,
                column,
                alternatives,
                ..
            } => {
                assert_eq!(
                    mark, "root/hconcat[1]/plot[0]/mark[dot]",
                    "names the subscriber mark"
                );
                assert_eq!(column, "x", "names the unbindable cross-filter column");
                assert_eq!(
                    alternatives,
                    vec!["p".to_string(), "q".to_string()],
                    "lists the subscriber source's projected columns"
                );
            }
            other => panic!("expected CrossfilterColumnUnprojected, got {other:?}"),
        }
    }

    /// A cross-filter whose producer and subscriber share one inline source
    /// (so the brushed column exists) passes — no false positive. This is the
    /// canonical mutual-crossfilter shape reduced to a single source.
    #[test]
    fn crossfilter_same_source_present_column_passes() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
    - select: intervalX
      as: $brush
  - plot:
    - mark: dot
      data: { from: t, filterBy: $brush }
      x: x
      y: y
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        analyse_spec(&out.spec).expect("valid same-source cross-filter must pass");
    }

    /// A subscriber whose source is a FILE (schema not statically knowable) is
    /// NOT flagged even when the producer brushes a column the file may lack —
    /// the runtime binder stays the honest fallback for unknowable schemas.
    #[test]
    fn crossfilter_file_source_subscriber_not_flagged() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  a:
    - { x: 1, y: 10 }
  b: { file: data/other.parquet }
hconcat:
  - plot:
    - mark: dot
      data: { from: a }
      x: x
      y: y
    - select: intervalX
      as: $brush
  - plot:
    - mark: dot
      data: { from: b, filterBy: $brush }
      x: p
      y: q
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        analyse_spec(&out.spec)
            .expect("unknowable file schema is left to the runtime binder fallback");
    }

    /// A plot that both brushes and filters itself on one inline source is not
    /// flagged: crossfilter self-exclusion drops the plot's own contribution,
    /// so no cross-plot binder failure can arise.
    #[test]
    fn crossfilter_self_filtering_plot_not_flagged() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  t:
    - { x: 1, y: 10 }
    - { x: 2, y: 20 }
plot:
  - mark: dot
    data: { from: t, filterBy: $brush }
    x: x
    y: y
  - select: intervalX
    as: $brush
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        analyse_spec(&out.spec).expect("self-filtering plot must not be flagged");
    }

    /// An `intervalXY` brush contributes BOTH channel columns; a subscriber
    /// missing the y column is diagnosed on that column.
    #[test]
    fn crossfilter_interval_xy_diagnoses_missing_y_channel() {
        let yaml = r#"
params:
  brush: { select: crossfilter }
data:
  a:
    - { x: 1, y: 10 }
  b:
    - { x: 1, q: 10 }
hconcat:
  - plot:
    - mark: dot
      data: { from: a }
      x: x
      y: y
    - select: intervalXY
      as: $brush
  - plot:
    - mark: dot
      data: { from: b, filterBy: $brush }
      x: x
      y: q
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let err = analyse_spec(&out.spec).expect_err("y channel `y` is absent from source b");
        match err {
            ParseError::CrossfilterColumnUnprojected { column, .. } => {
                assert_eq!(column, "y", "the missing y channel is the offending column");
            }
            other => panic!("expected CrossfilterColumnUnprojected, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // Legend producer bindings — legend click-to-filter
    // -----------------------------------------------------------------------

    /// Two plots sharing a categorical column, with the legend bound
    /// `as: $sel for: scatter` — the fixture.
    const LEGEND_BINDING_SPEC: &str = r#"
params:
  sel: { select: crossfilter }
data:
  t:
    - { x: 1, y: 3, species: adelie }
    - { x: 2, y: 5, species: gentoo }
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: species
    name: scatter
  - legend: color
    for: scatter
    as: $sel
  - plot:
    - mark: dot
      data: { from: t, filterBy: $sel }
      x: x
      y: y
"#;

    /// A `legend: color as: $sel for: scatter` yields a binding that names the
    /// `for:` plot, the column of that plot's first mark's fill, the legend's
    /// own path, and a contributor made from that path which spares no mark,
    /// the legend's own plot's included.
    #[test]
    fn legend_as_binding_resolves_producer_fields() {
        let out = parse_spec(LEGEND_BINDING_SPEC, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");

        assert_eq!(
            analysis.legend_bindings.len(),
            1,
            "exactly one bound legend: {:?}",
            analysis.legend_bindings
        );
        let b = &analysis.legend_bindings[0];
        assert_eq!(b.selection, "sel", "`as: $sel` names the selection");
        assert_eq!(
            b.plot_path.0, "root/hconcat[0]",
            "the for:-plot's node path"
        );
        assert_eq!(b.channel, crate::vocab::LegendChannel::Color);
        assert_eq!(
            b.column, "species",
            "the column of the for:-plot's first mark's fill channel"
        );
        assert_eq!(
            b.legend_path.0, "root/hconcat[1]",
            "the legend node's own path"
        );
        assert_eq!(
            crate::contributor::component_of(&b.contributor.0),
            "root/hconcat[1]",
            "the clause is held under the legend's own path"
        );
        for mark in [
            "root/hconcat[0]/plot[0]/mark[dot]",
            "root/hconcat[2]/plot[0]/mark[dot]",
        ] {
            assert!(
                !crate::contributor::spares(&b.contributor.0, mark),
                "a legend spares nothing, {mark} included"
            );
        }
    }

    /// A legend in a plot's own list binds to that plot, under the item path
    /// an interaction there would have, and does not spare the plot it sits
    /// in.
    #[test]
    fn a_legend_inside_a_plot_binds_to_that_plot() {
        let yaml = r#"
params:
  click: { select: single }
hconcat:
  - plot:
    - mark: dot
      data: { from: t, filterBy: $click }
      x: x
      y: y
      fill: weather
    - select: intervalX
      as: $range
    - legend: color
      as: $click
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: other
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert_eq!(
            analysis.legend_bindings.len(),
            1,
            "{:?}",
            analysis.legend_bindings
        );
        let b = &analysis.legend_bindings[0];
        assert_eq!(b.legend_path.0, "root/hconcat[0]/plot[2]");
        assert_eq!(b.plot_path.0, "root/hconcat[0]");
        assert_eq!(b.selection, "click");
        assert_eq!(
            b.column, "weather",
            "its own plot's column, not the other's"
        );
        assert_eq!(
            b.contributor,
            crate::contributor::contributor(
                "root/hconcat[0]/plot[2]",
                &crate::contributor::Spares::Nothing
            )
        );
        assert!(
            !crate::contributor::spares(&b.contributor.0, "root/hconcat[0]/plot[0]/mark[dot]"),
            "the plot the legend sits in is filtered by it"
        );
        // The brush beside it has another name, so neither overwrites the other.
        let brush = &analysis.brushable_bindings[0];
        assert_ne!(brush.contributor, b.contributor);
    }

    /// The published example with a legend in its plot binds it.
    #[test]
    fn the_weather_examples_legend_binds_in_its_plot() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("vendor/mosaic-specs/yaml/weather.yaml");
        let out = crate::parse_spec_path(&path).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert_eq!(
            analysis.legend_bindings.len(),
            1,
            "{:?}",
            analysis.legend_bindings
        );
        let b = &analysis.legend_bindings[0];
        assert_eq!(b.legend_path.0, "root/vconcat[0]/hconcat[0]/plot[3]");
        assert_eq!(b.plot_path.0, "root/vconcat[0]/hconcat[0]");
        assert_eq!(
            (b.selection.as_str(), b.column.as_str()),
            ("click", "weather")
        );
    }

    /// Opacity and symbol legends bind to the column their plot draws on
    /// their own channel, and to no other channel's column.
    #[test]
    fn opacity_and_symbol_legends_bind_to_their_channels_column() {
        let with = |legend: &str, channels: &str| {
            format!(
                r#"
hconcat:
  - name: scatter
    plot:
    - mark: frame
      opacity: 0.5
      symbol: star
    - mark: dot
      data: {{ from: t }}
      x: x
      y: y
      fill: grp
{channels}
  - legend: {legend}
    for: scatter
    as: $sel
"#
            )
        };
        let bound = |legend: &str, channels: &str| {
            let out = parse_spec(&with(legend, channels), Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
            analysis
                .legend_bindings
                .iter()
                .map(|b| (b.channel, b.column.clone()))
                .collect::<Vec<_>>()
        };
        use crate::vocab::LegendChannel::{Opacity, Symbol};
        assert_eq!(
            bound("opacity", "      opacity: depth"),
            vec![(Opacity, "depth".to_string())]
        );
        // `opacity` before `fillOpacity` before `strokeOpacity` on one mark.
        assert_eq!(
            bound(
                "opacity",
                "      strokeOpacity: third\n      fillOpacity: second"
            ),
            vec![(Opacity, "second".to_string())]
        );
        assert_eq!(
            bound("opacity", "      strokeOpacity: third"),
            vec![(Opacity, "third".to_string())]
        );
        assert_eq!(
            bound("symbol", "      symbol: species\n      opacity: depth"),
            vec![(Symbol, "species".to_string())]
        );
        // The fill's column is the colour legend's and no other's.
        assert!(bound("opacity", "").is_empty());
        assert!(bound("symbol", "      opacity: depth").is_empty());
        // A value written out, a param and a computed channel are no column.
        assert!(bound("opacity", "      opacity: 0.3").is_empty());
        assert!(bound("opacity", "      opacity: $level").is_empty());
        assert!(bound("opacity", "      opacity: { sql: depth / 2 }").is_empty());
        assert!(bound("symbol", "      symbol: diamond").is_empty());
    }

    /// A legend whose plot has marks, none drawing a plain column on its
    /// channel, binds nothing and says so. One whose plot has no marks says
    /// nothing: it is bound to the placeholder name when the plot sets a
    /// domain for the legend to show, and to nothing otherwise.
    #[test]
    fn a_legend_over_no_column_warns_only_when_its_plot_has_marks() {
        let missing = |analysis: &SpecAnalysis| {
            analysis
                .warnings
                .iter()
                .filter_map(|w| match w {
                    ParseWarning::LegendChannelMissing { channel } => Some(channel.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // A stroke worked out in SQL, with the legend apart and in the plot.
        for legend_in_plot in [false, true] {
            let (inside, apart) = if legend_in_plot {
                ("    - legend: color\n      as: $sel\n", "")
            } else {
                ("", "  - legend: color\n    for: map\n    as: $sel\n")
            };
            let yaml = format!(
                r#"
params:
  sel: {{ select: union }}
vconcat:
  - name: map
    plot:
    - mark: vector
      data: {{ from: wind }}
      x: longitude
      y: latitude
      stroke: {{ sql: sqrt(u * u + v * v) }}
{inside}{apart}"#
            );
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
            assert!(analysis.legend_bindings.is_empty(), "{yaml}");
            assert_eq!(missing(&analysis), vec!["color".to_string()], "{yaml}");
        }
        // An aggregate on the channel is no plain column either.
        let aggregate = r#"
hconcat:
  - plot:
    - mark: rectY
      data: { from: t }
      x: { bin: x }
      y: { count: }
      fill: { max: grp }
    - legend: color
      as: $sel
"#;
        let out = parse_spec(aggregate, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(analysis.legend_bindings.is_empty());
        assert_eq!(missing(&analysis), vec!["color".to_string()]);

        // The same with the legend apart and no `for:`: it reads the file's
        // one plot with marks. Beside a second plot with marks it could mean
        // either, and says nothing.
        let apart = |second: &str| {
            format!(
                r#"
hconcat:
  - plot:
    - mark: rectY
      data: {{ from: t }}
      x: {{ bin: x }}
      y: {{ count: }}
      fill: {{ max: grp }}
{second}  - legend: color
    as: $sel
"#
            )
        };
        let out = parse_spec(&apart(""), Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(analysis.legend_bindings.is_empty());
        assert_eq!(missing(&analysis), vec!["color".to_string()]);
        let two = apart("  - plot:\n    - mark: frame\n");
        let out = parse_spec(&two, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(analysis.legend_bindings.is_empty());
        assert!(missing(&analysis).is_empty(), "{:?}", analysis.warnings);

        // No marks at all, and a domain for the legend to show: each legend is
        // bound to the placeholder name, under its own path, and nothing is
        // said. Without the domain there is nothing to show or to bind.
        let markless = |domains: bool| {
            let (colour, symbol) = if domains {
                ("    colorDomain: $domain\n", "    symbolDomain: $domain\n")
            } else {
                ("", "")
            };
            format!(
                r#"
params:
  toggle: {{ select: single }}
  domain: [foo, bar]
hconcat:
  - plot:
    - legend: color
      as: $toggle
    name: swatches
{colour}  - legend: color
    for: swatches
    as: $toggle
  - plot:
    - legend: symbol
      as: $toggle
{symbol}"#
            )
        };
        let out = parse_spec(&markless(true), Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        let bound: Vec<(&str, &str, &str)> = analysis
            .legend_bindings
            .iter()
            .map(|b| {
                (
                    b.legend_path.0.as_str(),
                    b.plot_path.0.as_str(),
                    b.column.as_str(),
                )
            })
            .collect();
        assert_eq!(
            bound,
            vec![
                ("root/hconcat[0]/plot[0]", "root/hconcat[0]", "value"),
                ("root/hconcat[1]", "root/hconcat[0]", "value"),
                ("root/hconcat[2]/plot[0]", "root/hconcat[2]", "value"),
            ]
        );
        assert!(analysis
            .legend_bindings
            .iter()
            .all(|b| b.is_placeholder(&out.spec) && b.contributor.0 != b.plot_path.0));
        assert!(missing(&analysis).is_empty(), "{:?}", analysis.warnings);

        let out = parse_spec(&markless(false), Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(analysis.legend_bindings.is_empty());
        assert!(missing(&analysis).is_empty(), "{:?}", analysis.warnings);
    }

    /// A mark that filters by a selection a legend over a plot with no marks
    /// writes is not asked to hold the placeholder name, so the file opens.
    #[test]
    fn a_placeholder_legend_does_not_refuse_a_mark_that_filters_by_its_selection() {
        let yaml = r#"
params:
  toggle: { select: single }
data:
  t:
    - { a: 1, b: 2 }
hconcat:
  - plot:
    - legend: color
      as: $toggle
    colorDomain: [foo, bar]
  - plot:
    - mark: dot
      data: { from: t, filterBy: $toggle }
      x: a
      y: b
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("the file opens");
        assert_eq!(analysis.legend_bindings.len(), 1);
        assert_eq!(
            analysis.legend_bindings[0].column,
            LEGEND_PLACEHOLDER_COLUMN
        );
    }

    /// The legends of one plot are listed with those in its own list first,
    /// then those that stand alone, each in file order, with or without `as:`.
    #[test]
    fn legend_places_lists_a_plots_own_legends_before_those_that_stand_alone() {
        let yaml = r#"
hconcat:
  - legend: color
    for: p
    as: $sel
  - name: p
    plot:
    - mark: dot
      data: { from: t }
      x: a
      y: b
      fill: grp
      symbol: grp
    - legend: symbol
    - legend: color
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let places: Vec<(String, Option<String>, crate::vocab::LegendChannel)> =
            legend_places(&out.spec)
                .into_iter()
                .map(|l| (l.legend_path, l.plot_path, l.channel))
                .collect();
        use crate::vocab::LegendChannel::{Color, Symbol};
        let plot = Some("root/hconcat[1]".to_string());
        assert_eq!(
            places,
            vec![
                ("root/hconcat[1]/plot[1]".to_string(), plot.clone(), Symbol),
                ("root/hconcat[1]/plot[2]".to_string(), plot.clone(), Color),
                ("root/hconcat[0]".to_string(), plot, Color),
            ]
        );
    }

    /// A legend spares nothing, so its column is checked against a mark of its
    /// own plot too: a mark there that filters by the legend's selection and
    /// reads a source without the column refuses the file, and the file opens
    /// once that source has the column.
    #[test]
    fn a_legends_column_is_checked_against_a_mark_of_its_own_plot() {
        let file = |second_source: &str| {
            format!(
                r#"
params:
  sel: {{ select: crossfilter }}
data:
  a:
    - {{ x: 1, y: 10, grp: p }}
    - {{ x: 2, y: 20, grp: q }}
  b:
{second_source}
plot:
  - mark: dot
    data: {{ from: a }}
    x: x
    y: y
    fill: grp
  - mark: dot
    data: {{ from: b, filterBy: $sel }}
    x: x
    y: y
  - legend: color
    as: $sel
"#
            )
        };
        let without = file("    - { x: 1, y: 10 }\n    - { x: 2, y: 20 }");
        let out = parse_spec(&without, Format::Yaml).expect("parses");
        match analyse_spec(&out.spec).expect_err("the second mark cannot filter by grp") {
            ParseError::CrossfilterColumnUnprojected {
                mark,
                column,
                alternatives,
                ..
            } => {
                assert_eq!(mark, "root/plot[1]/mark[dot]");
                assert_eq!(column, "grp");
                assert_eq!(alternatives, vec!["x".to_string(), "y".to_string()]);
            }
            other => panic!("expected CrossfilterColumnUnprojected, got {other:?}"),
        }
        let with = file("    - { x: 1, y: 10, grp: p }\n    - { x: 2, y: 20, grp: q }");
        let out = parse_spec(&with, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("the file opens");
        assert_eq!(analysis.legend_bindings.len(), 1);
        assert_eq!(analysis.legend_bindings[0].column, "grp");
    }

    /// The backwards-wiring trap, pinned: the legend's `as:` is a
    /// producer binding, so the legend must NOT appear in `$sel`'s subscriber
    /// graph — only marks subscribe (via filterBy). Before the fix the
    /// analysis arm registered `as: $sel` as a legend subscription.
    #[test]
    fn legend_is_not_a_subscriber_of_its_selection() {
        let out = parse_spec(LEGEND_BINDING_SPEC, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");

        let subs = analysis
            .subscriber_graph
            .get("sel")
            .expect("$sel is in the graph (the downstream mark subscribes)");
        assert!(
            !subs.is_empty() && subs.iter().all(|p| p.0.contains("/mark[")),
            "subscribers of $sel are marks only, never the producing legend: {subs:?}"
        );
        assert!(
            subs.iter().all(|p| !p.0.contains("/legend")),
            "regression: `as:` must not wire the legend as a subscriber: {subs:?}"
        );
    }

    /// A colour written out is not a column: the legend filters by the first
    /// mark that has one, past a frame drawn first in grey.
    #[test]
    fn a_legend_passes_over_a_mark_with_only_a_written_colour() {
        let yaml = r##"
params:
  sel: { select: crossfilter }
hconcat:
  - name: scatter
    plot:
    - mark: frame
      stroke: "#ccc"
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: steelblue
      stroke: version
  - legend: color
    for: scatter
    as: $sel
"##;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert_eq!(analysis.legend_bindings.len(), 1);
        assert_eq!(analysis.legend_bindings[0].column, "version");

        let uncoloured = yaml.replace("stroke: version", "stroke: gray");
        let out = parse_spec(&uncoloured, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(analysis.legend_bindings.is_empty());
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::LegendChannelMissing { channel } if channel == "color"
            )),
            "a plot with marks and no colour column is named: {:?}",
            analysis.warnings
        );
    }

    /// For:-resolution matches resolve_legends semantics: with
    /// `for:` absent, the legend binds to the dashboard's SOLE colour-encoded
    /// plot; with two colour-encoded plots the fallback is ambiguous and no
    /// binding forms. A legend without `as:` never binds (display-only).
    #[test]
    fn sole_colour_plot_fallback_and_display_only() {
        // for:-absent + one colour-encoded plot → binds to it.
        let sole = r#"
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: grp
  - legend: color
    as: $sel
"#;
        let out = parse_spec(sole, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert_eq!(
            analysis.legend_bindings.len(),
            1,
            "sole-colour-plot fallback binds"
        );
        assert_eq!(analysis.legend_bindings[0].plot_path.0, "root/hconcat[0]");
        assert_eq!(analysis.legend_bindings[0].column, "grp");

        // for:-absent + TWO colour-encoded plots → ambiguous, no binding.
        let ambiguous = r#"
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: grp
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: other
  - legend: color
    as: $sel
"#;
        let out = parse_spec(ambiguous, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis.legend_bindings.is_empty(),
            "two colour plots + no for: is ambiguous — no binding: {:?}",
            analysis.legend_bindings
        );

        // No `as:` → display-only, no binding (behaviour preserved).
        let display_only = r#"
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: grp
    name: scatter
  - legend: color
    for: scatter
"#;
        let out = parse_spec(display_only, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis.legend_bindings.is_empty(),
            "a display-only legend (no as:) yields no binding"
        );
    }

    /// lcf F2 (named ≠ sole): with TWO colour-encoded plots, `for: scatter`
    /// must resolve by NAME to the scatter plot — a mutant that falls back to
    /// "the sole colour plot" either binds nothing (two candidates) or the
    /// wrong plot, and fails here. The single-colour-plot fixtures above
    /// cannot distinguish named resolution from the sole fallback.
    #[test]
    fn lcf_f2_named_for_resolves_among_multiple_colour_plots() {
        let yaml = r#"
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: species
    name: scatter
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: grp
    name: other
  - legend: color
    for: scatter
    as: $sel
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert_eq!(
            analysis.legend_bindings.len(),
            1,
            "exactly one binding: {:?}",
            analysis.legend_bindings
        );
        let b = &analysis.legend_bindings[0];
        assert_eq!(
            b.plot_path.0, "root/hconcat[0]",
            "for: scatter resolves to the NAMED plot, not a sole fallback"
        );
        assert_eq!(b.column, "species", "the named plot's fill column");
    }

    /// lcf F2 (named-but-unmatched): a `for:` that names no colour-encoded
    /// plot binds NOTHING, even when a sole colour plot exists — never
    /// silently borrow another plot's scale (mirrors resolve_legends'
    /// explicit-for:-must-match rule). A param-valued `for:` is equally
    /// unresolvable. Duplicate plot names resolve last-wins, matching the
    /// resolver.
    #[test]
    fn lcf_f2_unmatched_for_never_borrows_the_sole_plot() {
        // for: nosuch + one sole colour plot → EMPTY, not the sole plot.
        let unmatched = r#"
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: grp
    name: scatter
  - legend: color
    for: nosuch
    as: $sel
"#;
        let out = parse_spec(unmatched, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis.legend_bindings.is_empty(),
            "for: nosuch must not borrow the sole colour plot: {:?}",
            analysis.legend_bindings
        );

        // for: $param → unresolvable, no binding.
        let param_for = r#"
params:
  sel: { select: crossfilter }
  which: scatter
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: grp
    name: scatter
  - legend: color
    for: $which
    as: $sel
"#;
        let out = parse_spec(param_for, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            analysis.legend_bindings.is_empty(),
            "a param-valued for: never binds: {:?}",
            analysis.legend_bindings
        );

        // Duplicate name → last-wins (matching resolve_legends).
        let duplicate = r#"
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: first_col
    name: scatter
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: second_col
    name: scatter
  - legend: color
    for: scatter
    as: $sel
"#;
        let out = parse_spec(duplicate, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert_eq!(analysis.legend_bindings.len(), 1);
        assert_eq!(
            analysis.legend_bindings[0].plot_path.0, "root/hconcat[1]",
            "duplicate plot names resolve last-wins, matching resolve_legends"
        );
        assert_eq!(analysis.legend_bindings[0].column, "second_col");
    }

    /// The `as:` target is any selection: one declared with any of the four
    /// resolutions, or a name `params:` does not declare, which the legend
    /// makes by naming it. A mark may filter by such a name. Only a target
    /// declared as a plain value skips the legend, with its warning.
    #[test]
    fn a_legend_binds_to_any_selection_and_to_no_plain_value() {
        let with_params = |params: &str| {
            format!(
                r#"
{params}
hconcat:
  - plot:
    - mark: dot
      data: {{ from: t }}
      x: x
      y: y
      fill: grp
    name: scatter
  - legend: color
    for: scatter
    as: $sel
  - plot:
    - mark: dot
      data: {{ from: t, filterBy: $sel }}
      x: x
      y: y
"#
            )
        };
        let legend_warnings = |analysis: &SpecAnalysis| {
            analysis
                .warnings
                .iter()
                .filter(|w| {
                    matches!(
                        w,
                        ParseWarning::LegendBindingNonSelection { .. }
                            | ParseWarning::LegendChannelMissing { .. }
                    )
                })
                .count()
        };

        for resolution in ["single", "union", "intersect", "crossfilter"] {
            let yaml = with_params(&format!("params:\n  sel: {{ select: {resolution} }}"));
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
            assert_eq!(
                analysis.legend_bindings.len(),
                1,
                "a `select: {resolution}` target binds: {:?}",
                analysis.warnings
            );
            assert_eq!(analysis.legend_bindings[0].selection, "sel");
            assert_eq!(legend_warnings(&analysis), 0, "{:?}", analysis.warnings);
        }

        // A name `params:` does not declare: the legend makes it, and the
        // mark that filters by it is a subscriber of a selection.
        let out = parse_spec(&with_params(""), Format::Yaml).expect("parses");
        assert!(out.spec.params.is_empty());
        let analysis =
            analyse_spec(&out.spec).expect("a filterBy on a name only a legend makes is accepted");
        assert_eq!(analysis.legend_bindings.len(), 1);
        assert_eq!(analysis.legend_bindings[0].selection, "sel");
        assert_eq!(legend_warnings(&analysis), 0, "{:?}", analysis.warnings);
        assert_eq!(
            analysis.selection_subscribers.get("sel"),
            Some(&vec![ComponentPath(
                "root/hconcat[2]/plot[0]/mark[dot]".to_string()
            )]),
            "the legend's name is a selection the mark subscribes to"
        );
        assert_eq!(undeclared_filter_selections(&out.spec), vec!["sel"]);

        // A plain value: no binding, and the warning that says why.
        let yaml = with_params("params:\n  sel: 42").replace(", filterBy: $sel", "");
        let out = parse_spec(&yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(analysis.legend_bindings.is_empty());
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::LegendBindingNonSelection { name } if name == "sel"
            )),
            "warns non-selection: {:?}",
            analysis.warnings
        );
    }

    /// lcf F5 (DeadParam symmetry): a selection produced ONLY by a legend
    /// `as:` (no filterBy subscriber anywhere) must not flag DeadParam —
    /// interactor producers already suppress it via their pseudo-subscriber
    /// push, and the produced-params set extends the same courtesy to legend
    /// producers. A genuinely dead param still warns.
    #[test]
    fn lcf_f5_legend_only_produced_selection_is_not_dead() {
        let yaml = r#"
params:
  sel: { select: crossfilter }
  unused: 7
hconcat:
  - plot:
    - mark: dot
      data: { from: t }
      x: x
      y: y
      fill: grp
    name: scatter
  - legend: color
    for: scatter
    as: $sel
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis succeeds");
        assert!(
            !analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::DeadParam { name } if name == "sel"
            )),
            "a legend-only-produced selection is not dead: {:?}",
            analysis.warnings
        );
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::DeadParam { name } if name == "unused"
            )),
            "a genuinely dead param still warns: {:?}",
            analysis.warnings
        );
    }

    // --- highlight consumer bindings ---

    /// Each specialist mark that draws a shape for each row takes a highlight
    /// with no other mark beside it. A mesh or a hull is one shape for many
    /// rows, and takes none.
    #[test]
    fn a_specialist_mark_of_one_shape_a_row_takes_a_highlight() {
        let subscribes = |mark: &str| {
            let yaml = format!(
                "params:\n  picked: {{ select: single }}\nplot:\n  \
                 - {{ mark: {mark}, data: {{ from: t }}, x: a, y: b, src: c }}\n  \
                 - {{ select: toggleX, as: $picked }}\n  \
                 - {{ select: highlight, by: $picked }}\n"
            );
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis ok");
            let subscribed = analysis
                .selection_subscribers
                .get("picked")
                .is_some_and(|subs| !subs.is_empty());
            assert_eq!(subscribed, analysis.highlight_bindings.len() == 1, "{mark}");
            subscribed
        };
        for mark in ["image", "vector", "spike", "hexagon", "waffleY", "voronoi"] {
            assert!(subscribes(mark), "{mark}");
        }
        for mark in ["hull", "voronoiMesh", "delaunayMesh"] {
            assert!(!subscribes(mark), "{mark}");
        }
    }

    #[test]
    fn ticks_links_and_arrows_take_a_highlight_and_cells_warn() {
        for mark in ["tickX", "tickY", "link", "arrow"] {
            let yaml = format!(
                "params:\n  picked: {{ select: single }}\nplot:\n  \
                 - {{ mark: {mark}, data: {{ from: t }}, x: a, y: b }}\n  \
                 - {{ select: toggleX, as: $picked }}\n  \
                 - {{ select: highlight, by: $picked }}\n"
            );
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis ok");
            assert_eq!(analysis.highlight_bindings.len(), 1, "{mark}");
            assert!(
                analysis
                    .selection_subscribers
                    .get("picked")
                    .is_some_and(|subs| !subs.is_empty()),
                "{mark} subscribes"
            );
        }
        for mark in ["cell", "cellX", "cellY"] {
            let yaml = format!(
                "params:\n  picked: {{ select: single }}\nplot:\n  \
                 - {{ mark: {mark}, data: {{ from: t }}, x: a, y: b, fill: {{ count: }} }}\n  \
                 - {{ select: highlight, by: $picked }}\n"
            );
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis ok");
            assert!(
                analysis
                    .warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::HighlightOnAggregate { .. })),
                "{mark} raises HighlightOnAggregate: {:?}",
                analysis.warnings
            );
        }
    }

    /// a `highlight, by: $sel, opacity:` builds one binding carrying the
    /// parent-plot identity, the consumed selection, and the resolved style; and
    /// the plot's honouring dot becomes a subscriber to `$sel`.
    #[test]
    fn highlight_binding_and_subscriber() {
        let yaml = r#"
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
    opacity: 0.1
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis ok");
        assert_eq!(analysis.highlight_bindings.len(), 1);
        let b = &analysis.highlight_bindings[0];
        assert_eq!(b.selection, "brush");
        assert_eq!(b.parent_plot.0, "root");
        assert_eq!(b.style.opacity, Some(0.1));
        // The dot honours highlight → it subscribes to `brush` (so a brush change
        // re-queries it with the __bf_selected projection).
        let subs = analysis
            .selection_subscribers
            .get("brush")
            .expect("brush selection subscribers");
        assert!(
            subs.iter().any(|p| p.0 == "root/plot[0]/mark[dot]"),
            "highlight-bound dot must subscribe to its `by:` selection, got {subs:?}"
        );
    }

    /// `by:` a value param → `HighlightBindingNonSelection`, no binding.
    #[test]
    fn highlight_by_value_param_warns_non_selection() {
        let yaml = r#"
params:
  notasel: 5
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: highlight
    by: $notasel
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis ok");
        assert!(analysis.highlight_bindings.is_empty(), "no binding forms");
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::HighlightBindingNonSelection { name } if name == "notasel"
            )),
            "expected HighlightBindingNonSelection, got {:?}",
            analysis.warnings
        );
    }

    /// `by:` an undeclared / unbound name → `HighlightBindingMissing`.
    #[test]
    fn highlight_by_unknown_warns_missing() {
        let yaml = r#"
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - select: highlight
    by: $ghost
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis ok");
        assert!(analysis.highlight_bindings.is_empty());
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::HighlightBindingMissing { name } if name == "ghost"
            )),
            "expected HighlightBindingMissing, got {:?}",
            analysis.warnings
        );
    }

    /// a highlight on a plot whose mark AGGREGATES in SQL (a heatmap)
    /// is guarded out — `HighlightOnAggregate`, no binding — so the membership
    /// projection can't reference a dropped column and crash at runtime.
    #[test]
    fn highlight_on_aggregate_mark_guarded() {
        let yaml = r#"
params:
  brush: { select: single }
plot:
  - mark: heatmap
    data: { from: t }
    x: a
    y: b
  - select: intervalXY
    as: $brush
  - select: highlight
    by: $brush
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis ok");
        assert!(
            analysis.highlight_bindings.is_empty(),
            "aggregate-mark highlight forms no binding"
        );
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::HighlightOnAggregate { mark, .. } if mark == "heatmap"
            )),
            "expected HighlightOnAggregate, got {:?}",
            analysis.warnings
        );
    }

    /// FIX C: a plot mixing a honouring dot with an aggregating heatmap
    /// keeps the DOT's highlight (per-mark guard, matching emit) — the heatmap is
    /// still warned but does not veto the dot. Only the dot subscribes.
    #[test]
    fn mixed_plot_binds_honouring_mark_warns_aggregate() {
        let yaml = r#"
params:
  brush: { select: single }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - mark: heatmap
    data: { from: t }
    x: a
    y: b
  - select: intervalXY
    as: $brush
  - select: highlight
    by: $brush
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis ok");
        assert_eq!(
            analysis.highlight_bindings.len(),
            1,
            "the honouring dot keeps its highlight despite the heatmap sibling"
        );
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::HighlightOnAggregate { mark, .. } if mark == "heatmap"
            )),
            "the heatmap is still flagged, got {:?}",
            analysis.warnings
        );
        let subs = analysis.selection_subscribers.get("brush").expect("subs");
        assert!(
            subs.iter().any(|p| p.0 == "root/plot[0]/mark[dot]"),
            "dot subscribes"
        );
        assert!(
            !subs.iter().any(|p| p.0.contains("heatmap")),
            "the aggregate heatmap is NOT a highlight subscriber"
        );
    }

    #[test]
    fn sum_aggregated_bar_binds_highlight_without_warning() {
        for (mark, x, y, toggle) in [
            ("barX", "{ sum: amount }", "region", "toggleY"),
            ("barY", "region", "{ sum: amount }", "toggleX"),
        ] {
            let yaml = format!(
                "params:\n  brush: {{ select: crossfilter }}\nplot:\n  - mark: {mark}\n    \
                 data: {{ from: t }}\n    x: {x}\n    y: {y}\n  - select: {toggle}\n    \
                 as: $brush\n  - select: highlight\n    by: $brush\n"
            );
            let out = parse_spec(&yaml, Format::Yaml).expect("parses");
            let analysis = analyse_spec(&out.spec).expect("analysis ok");
            assert_eq!(
                analysis.highlight_bindings.len(),
                1,
                "{mark} aggregating with sum must bind highlight"
            );
            assert!(
                analysis.warnings.is_empty(),
                "{mark} with sum should not warn, got {:?}",
                analysis.warnings
            );
            let subs = analysis.selection_subscribers.get("brush").expect("subs");
            assert!(
                subs.iter().any(|p| p.0.contains(mark)),
                "{mark} with sum must subscribe to highlight"
            );
        }
    }

    #[test]
    fn non_additive_bar_aggregate_withholds_highlight_and_warns() {
        for (wire, expected) in [
            ("mean", "avg"),
            ("avg", "avg"),
            ("min", "min"),
            ("max", "max"),
        ] {
            for (mark, x, y) in [
                (
                    "barX",
                    format!("{{ {wire}: amount }}"),
                    "region".to_string(),
                ),
                (
                    "barY",
                    "region".to_string(),
                    format!("{{ {wire}: amount }}"),
                ),
            ] {
                let yaml = format!(
                    "params:\n  brush: {{ select: crossfilter }}\nplot:\n  - mark: {mark}\n    \
                     data: {{ from: t }}\n    x: {x}\n    y: {y}\n  - select: highlight\n    \
                     by: $brush\n"
                );
                let out = parse_spec(&yaml, Format::Yaml).expect("parses");
                let analysis = analyse_spec(&out.spec).expect("analysis ok");
                assert!(
                    analysis.highlight_bindings.is_empty(),
                    "{mark} with {wire} must not form a highlight binding"
                );
                assert!(
                    analysis.warnings.iter().any(|w| matches!(
                        w,
                        ParseWarning::HighlightOnNonAdditiveAggregate {
                            selection,
                            mark: m,
                            aggregate,
                        } if selection == "brush" && m == mark && aggregate == expected
                    )),
                    "expected HighlightOnNonAdditiveAggregate for {mark} {wire}, got {:?}",
                    analysis.warnings
                );
                let subs = analysis.selection_subscribers.get("brush");
                assert!(
                    subs.is_none_or(|s| s.iter().all(|p| !p.0.contains(mark))),
                    "{mark} with {wire} must not subscribe to highlight"
                );
            }
        }
    }

    #[test]
    fn mixed_plot_keeps_sibling_highlight_while_withholding_mean_bar() {
        let yaml = r#"
params:
  brush: { select: single }
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
  - mark: barX
    data: { from: t }
    x: { mean: amount }
    y: region
  - select: highlight
    by: $brush
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analysis ok");
        assert_eq!(analysis.highlight_bindings.len(), 1);
        assert!(analysis.warnings.iter().any(|w| matches!(
            w,
            ParseWarning::HighlightOnNonAdditiveAggregate { mark, aggregate, .. }
                if mark == "barX" && aggregate == "avg"
        )));
        let subs = analysis.selection_subscribers.get("brush").expect("subs");
        assert!(subs.iter().any(|p| p.0 == "root/plot[0]/mark[dot]"));
        assert!(!subs.iter().any(|p| p.0.contains("barX")));
    }

    /// What each click, hover and region of `items` publishes, as the clause's
    /// name, its mark and its fields.
    fn picks(items: &str) -> (Vec<(String, PickSource)>, Vec<ParseWarning>) {
        let yaml = format!(
            "params:\n  sel: {{ select: crossfilter }}\n  day: {{ date: '2026-01-01' }}\nplot:\n{items}"
        );
        let out = crate::parse_spec(&yaml, crate::Format::Yaml).expect("parses");
        let picks = build_brushable_bindings(&out.spec)
            .into_iter()
            .map(|b| (b.contributor.0, b.pick.expect("it picks")))
            .collect();
        (picks, validate_interactor_bindings(&out.spec))
    }

    fn columns(pick: &PickSource) -> Vec<&str> {
        pick.fields.iter().map(|f| f.column.as_str()).collect()
    }

    #[test]
    fn a_pick_reads_the_nearest_earlier_mark_that_has_its_channels() {
        let (picks, _) = picks(
            "- { mark: lineY, data: { from: t }, x: day, y: price, stroke: name }\n\
             - { mark: ruleX, data: { from: t }, x: day }\n\
             - { select: toggleColor, as: $sel }\n\
             - { select: nearestX, as: $sel }\n\
             - { select: region, channels: [color, x], as: $sel, peers: false }\n",
        );
        let line = ComponentPath("root/plot[0]/mark[lineY]".to_string());
        let rule = ComponentPath("root/plot[1]/mark[ruleX]".to_string());
        assert_eq!(picks[0].1.mark, line);
        assert_eq!(columns(&picks[0].1), ["name"]);
        assert_eq!(picks[1].1.mark, rule);
        assert_eq!(columns(&picks[1].1), ["day"]);
        assert_eq!(picks[2].1.mark, line);
        assert_eq!(columns(&picks[2].1), ["name", "day"]);
        // A toggle spares its plot, a nearest pick its mark, and `peers: false`
        // makes a region spare its mark alone.
        assert_eq!(picks[0].0, "root/plot[2]#spares=plot");
        assert_eq!(picks[1].0, format!("root/plot[3]#spares=mark:{}", rule.0));
        assert_eq!(picks[2].0, format!("root/plot[4]#spares=mark:{}", line.0));
    }

    #[test]
    fn a_pick_lists_the_marks_drawn_behind_its_own_over_the_same_columns() {
        let (picks, _) = picks(
            "- { mark: barX, data: { from: t }, x: { count: }, y: kind, fill: '#ccc' }\n\
             - { mark: barX, data: { from: t }, x: { count: }, y: other }\n\
             - { mark: barX, data: { from: t, filterBy: $sel }, x: { count: }, y: kind }\n\
             - { select: toggleY, as: $sel }\n",
        );
        assert_eq!(picks[0].1.mark.0, "root/plot[2]/mark[barX]");
        assert_eq!(
            picks[0].1.behind,
            [ComponentPath("root/plot[0]/mark[barX]".to_string())]
        );
    }

    /// A mark drawn over the one picked from is not behind it, so a click on it
    /// chooses nothing.
    #[test]
    fn a_mark_written_later_is_not_behind_the_one_picked_from() {
        let bar = "- { mark: barX, data: { from: t }, x: { count: }, y: kind }\n";
        let toggle = "- { select: toggleY, as: $sel }\n";
        let dot = "- { mark: dot, data: { from: t }, x: a, y: kind }\n";
        for items in [format!("{bar}{toggle}{dot}"), format!("{toggle}{bar}{dot}")] {
            let (found, _) = picks(&items);
            assert!(found[0].1.mark.0.ends_with("mark[barX]"), "{items}");
            assert!(found[0].1.behind.is_empty(), "{items}");
        }
    }

    /// A mark whose rows are grouped has only the columns it is grouped by.
    #[test]
    fn a_pick_reads_no_column_a_grouped_mark_leaves_out() {
        let dot = "- { mark: dot, data: { from: t }, x: a, y: b, z: shop }\n";
        let by_z = "- { select: region, channels: [z], as: $sel }\n";
        for grouped in [
            "- { mark: rectY, data: { from: t }, x: { bin: a }, y: { count: }, fill: kind, channels: { z: shop } }\n",
            "- { mark: cell, data: { from: t }, x: a, y: b, fill: { count: }, z: shop }\n",
            "- { mark: barX, data: { from: t }, x: { sum: a }, y: kind, channels: { z: shop } }\n",
        ] {
            let (found, _) = picks(&format!("{dot}{grouped}{by_z}"));
            assert_eq!(found[0].1.mark.0, "root/plot[0]/mark[dot]", "{grouped}");
            let (found, warnings) = picks(&format!("{grouped}{by_z}"));
            assert!(found.is_empty(), "{grouped}: {found:?}");
            assert!(
                warnings.iter().any(|w| matches!(
                    w,
                    ParseWarning::InteractorChannelMissing { channel, .. } if channel == "z"
                )),
                "{grouped}: {warnings:?}"
            );
        }
        // A fitted line has no row to be nearest to, and a hover takes the dots.
        let dots = "- { mark: dot, data: { from: t }, x: a, y: b, fill: kind }\n";
        let line = "- { mark: regressionY, data: { from: t }, x: a, y: b, stroke: kind }\n";
        for hover in [
            "- { select: nearestX, as: $sel }\n",
            "- { select: nearest, channels: [color], as: $sel }\n",
        ] {
            let (found, _) = picks(&format!("{dots}{line}{hover}"));
            assert_eq!(found[0].1.mark.0, "root/plot[0]/mark[dot]", "{hover}");
            let (found, warnings) = picks(&format!("{line}{hover}"));
            assert!(found.is_empty(), "{hover}: {found:?}");
            assert!(
                warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InteractorChannelMissing { .. })),
                "{hover}: {warnings:?}"
            );
        }
        // A count of a dot's size does not group its rows.
        let (found, _) = picks(&format!(
            "- {{ mark: dot, data: {{ from: t }}, x: a, y: b, r: {{ count: }}, z: shop }}\n{by_z}"
        ));
        assert_eq!(columns(&found[0].1), ["shop"]);
        // The columns it is grouped by are there to read.
        let (found, _) = picks(
            "- { mark: rectY, data: { from: t }, x: { bin: a }, y: { count: }, fill: kind }\n\
             - { select: toggleColor, as: $sel }\n\
             - { mark: barX, data: { from: t }, x: { sum: a }, y: kind }\n\
             - { select: toggleY, as: $sel }\n",
        );
        assert_eq!(columns(&found[0].1), ["kind"]);
        assert_eq!(columns(&found[1].1), ["kind"]);
    }

    /// A mark with a computed channel and an aggregate is grouped by the
    /// channels its grouping keeps, so its rows hold them.
    #[test]
    fn a_pick_reads_the_channels_a_computed_mark_is_grouped_by() {
        let (found, _) = picks(
            "- { mark: barX, data: { from: t }, x: { sum: a }, y: { sql: \"upper(kind)\" }, z: shop }\n\
             - { select: toggle, channels: [y, z], as: $sel }\n",
        );
        assert_eq!(
            found[0].1.fields,
            [
                PickField {
                    column: "__bf_ch_y".to_string(),
                    clause: ChannelField::Expression("upper(kind)".to_string()),
                },
                PickField {
                    column: "shop".to_string(),
                    clause: ChannelField::Column("shop".to_string()),
                },
            ]
        );
        // Extra `channels:` on a non-binning grouped mark, a column kept by
        // another grouped channel, and a computed `symbol` are all returned.
        for (items, expected_column) in [
            (
                "- { mark: barX, data: { from: t }, x: { sum: a }, y: { sql: \"upper(kind)\" }, channels: { who: author } }\n\
                 - { select: toggle, channels: [who], as: $sel }\n",
                "author",
            ),
            (
                "- { mark: rectY, data: { from: t }, x: { bin: v, step: 5 }, y: { count: }, fill: author, channels: { who: author } }\n\
                 - { select: toggle, channels: [who], as: $sel }\n",
                "author",
            ),
            (
                "- { mark: dot, data: { from: t }, x: a, y: { avg: b }, symbol: { sql: \"upper(kind)\" } }\n\
                 - { select: toggle, channels: [symbol], as: $sel }\n",
                "__bf_ch_symbol",
            ),
        ] {
            let (found, warnings) = picks(items);
            assert_eq!(columns(&found[0].1), [expected_column], "{items}");
            assert!(
                !warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InteractorChannelMissing { .. })),
                "{items}: {warnings:?}"
            );
        }
    }

    /// A grouped computed mark leaves out extra `channels:` on a binned rect,
    /// plain columns on `symbol`, and a `fx`/`fy` disabled with `facet: null`,
    /// so a pick over them passes over the mark and warns when none is left.
    #[test]
    fn a_pick_reads_no_column_a_computed_mark_leaves_out() {
        for (mark, channel) in [
            (
                "- { mark: rectY, data: { from: t }, x: { bin: v, step: 5 }, y: { count: }, channels: { who: author } }\n",
                "who",
            ),
            (
                "- { mark: rectX, data: { from: t }, y: { bin: v, step: 5 }, x: { count: }, channels: { who: author } }\n",
                "who",
            ),
            (
                "- { mark: dot, data: { from: t }, x: { sql: \"upper(a)\" }, y: { avg: b }, symbol: triangle }\n",
                "symbol",
            ),
            (
                "- { mark: rectY, data: { from: t }, x: { bin: v, step: 5 }, y: { count: }, symbol: kind }\n",
                "symbol",
            ),
            (
                "- { mark: barX, data: { from: t }, x: { sum: a }, y: { sql: \"upper(kind)\" }, fx: region, facet: null }\n",
                "fx",
            ),
        ] {
            let toggle = format!("- {{ select: toggle, channels: [{channel}], as: $sel }}\n");
            let (found, warnings) = picks(&format!("{mark}{toggle}"));
            assert!(found.is_empty(), "{mark}: {found:?}");
            let missing: Vec<_> = warnings
                .iter()
                .filter(|w| {
                    matches!(
                        w,
                        ParseWarning::InteractorChannelMissing {
                            interactor,
                            channel: ch,
                        } if interactor == "toggle" && ch == channel
                    )
                })
                .collect();
            assert_eq!(missing.len(), 1, "{mark}: {warnings:?}");
        }
        // A grouped dot with a data-bound `symbol` keeps and picks that column.
        let (kept, kept_warnings) = picks(
            "- { mark: dot, data: { from: t }, x: { sql: \"upper(a)\" }, y: { avg: b }, symbol: kind }\n\
             - { select: toggle, channels: [symbol], as: $sel }\n",
        );
        assert_eq!(kept.len(), 1, "expected dot symbol pick: {kept_warnings:?}");
        assert_eq!(kept[0].1.fields[0].column, "kind");
        // An earlier ungrouped mark carrying the channel is still picked.
        let (found, warnings) = picks(
            "- { mark: dot, data: { from: t }, x: v, y: v, channels: { who: author } }\n\
             - { mark: rectY, data: { from: t }, x: { bin: v, step: 5 }, y: { count: }, channels: { who: author } }\n\
             - { select: toggle, channels: [who], as: $sel }\n",
        );
        assert_eq!(found[0].1.mark.0, "root/plot[0]/mark[dot]");
        assert_eq!(columns(&found[0].1), ["author"]);
        assert!(
            !warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InteractorChannelMissing { .. })),
            "{warnings:?}"
        );
        // On a plot that cannot split (holding a hexbin layer or a map
        // projection), `computed::grouped` leaves out `fx`/`fy`, so a pick on
        // `fx` passes over the grouped mark unless another grouped channel
        // (such as `fill`) also returns it.
        let (found, warnings) = picks(
            "- { mark: hexbin, data: { from: t }, x: a, y: b }\n\
             - { mark: barX, data: { from: t }, x: { sum: a }, y: { sql: \"upper(kind)\" }, fx: region }\n\
             - { select: toggle, channels: [fx], as: $sel }\n",
        );
        assert!(
            found.is_empty(),
            "hexbin plot should not pick fx: {found:?}"
        );
        assert_eq!(
            warnings
                .iter()
                .filter(|w| matches!(
                    w,
                    ParseWarning::InteractorChannelMissing {
                        interactor,
                        channel,
                    } if interactor == "toggle" && channel == "fx"
                ))
                .count(),
            1,
            "{warnings:?}"
        );
        let (found, warnings) = picks(
            "- { mark: hexbin, data: { from: t }, x: a, y: b }\n\
             - { mark: dot, data: { from: t }, x: a, y: b, fx: region }\n\
             - { mark: barX, data: { from: t }, x: { sum: a }, y: { sql: \"upper(kind)\" }, fx: region }\n\
             - { select: toggle, channels: [fx], as: $sel }\n",
        );
        assert_eq!(found[0].1.mark.0, "root/plot[1]/mark[dot]");
        assert_eq!(columns(&found[0].1), ["region"]);
        assert!(
            !warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InteractorChannelMissing { .. })),
            "{warnings:?}"
        );
        let (found, warnings) = picks(
            "- { mark: hexbin, data: { from: t }, x: a, y: b }\n\
             - { mark: barX, data: { from: t }, x: { sum: a }, y: { sql: \"upper(kind)\" }, fx: region, fill: region }\n\
             - { select: toggle, channels: [fx], as: $sel }\n",
        );
        assert_eq!(found[0].1.mark.0, "root/plot[1]/mark[barX]");
        assert_eq!(columns(&found[0].1), ["region"]);
        assert!(
            !warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InteractorChannelMissing { .. })),
            "{warnings:?}"
        );
        let yaml = "params:\n  sel: { select: crossfilter }\n\
            plot:\n\
            - { mark: barX, data: { from: t }, x: { sum: a }, y: { sql: \"upper(kind)\" }, fx: region }\n\
            - { select: toggle, channels: [fx], as: $sel }\n\
            projectionType: mercator\n";
        let parsed = crate::parse::parse_spec(yaml, crate::parse::Format::Yaml).expect("parses");
        let analysed = analyse_spec(&parsed.spec).expect("analyses");
        assert!(
            analysed.brushable_bindings.iter().all(|b| b.pick.is_none()),
            "{:?}",
            analysed.brushable_bindings
        );
        assert_eq!(
            analysed
                .warnings
                .iter()
                .filter(|w| matches!(
                    w,
                    ParseWarning::InteractorChannelMissing {
                        interactor,
                        channel,
                    } if interactor == "toggle" && channel == "fx"
                ))
                .count(),
            1,
            "{:?}",
            analysed.warnings
        );
    }

    /// Another chart's `WHERE` has no way to work out a value of a group of
    /// rows or of the rows around one, and a bin is a span.
    #[test]
    fn a_pick_reads_no_computed_channel_a_clause_cannot_compare() {
        for channel in [
            "{ sql: \"sum(a)\" }",
            "{ sum: a, orderby: b }",
            "{ bin: a, step: 5 }",
        ] {
            let (found, warnings) = picks(&format!(
                "- {{ mark: dot, data: {{ from: t }}, x: {channel}, y: b }}\n\
                 - {{ select: toggleX, as: $sel }}\n"
            ));
            assert!(found.is_empty(), "{channel}: {found:?}");
            assert!(
                warnings
                    .iter()
                    .any(|w| matches!(w, ParseWarning::InteractorChannelMissing { .. })),
                "{channel}: {warnings:?}"
            );
        }
    }

    /// Two marks return a computed `y` under one name, and are the same column
    /// only when they compute the same thing.
    #[test]
    fn a_mark_behind_computes_the_same_value() {
        let bar = |y: &str| {
            format!(
                "- {{ mark: barX, data: {{ from: t }}, x: {{ count: }}, y: {{ sql: \"{y}\" }} }}\n"
            )
        };
        let (found, _) = picks(&format!(
            "{}{}{}- {{ select: toggleY, as: $sel }}\n",
            bar("upper(kind)"),
            bar("lower(kind)"),
            bar("upper(kind)")
        ));
        assert_eq!(
            found[0].1.behind,
            [ComponentPath("root/plot[0]/mark[barX]".to_string())]
        );
    }

    #[test]
    fn a_nearest_pick_sets_a_plain_value_without_a_warning() {
        let (picks, warnings) = picks(
            "- { mark: lineY, data: { from: t }, x: day, y: price }\n\
             - { select: nearestX, as: $day, maxRadius: 12, fields: [observed] }\n",
        );
        let pick = &picks[0].1;
        assert!(pick.to_value);
        assert_eq!(pick.max_radius, 12.0);
        assert_eq!(
            pick.fields,
            [PickField {
                column: "day".to_string(),
                clause: ChannelField::Column("observed".to_string()),
            }]
        );
        assert!(
            !warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::InteractorBindingNonSelection { .. })),
            "{warnings:?}"
        );
    }

    /// A colour is not a column, a `toggle` has to name its channels, and
    /// neither binds anything.
    #[test]
    fn a_pick_with_no_column_to_read_is_named() {
        let (picks, warnings) = picks(
            "- { mark: dot, data: { from: t }, x: a, y: b, fill: steelblue }\n\
             - { select: toggleColor, as: $sel }\n\
             - { select: toggle, as: $sel }\n",
        );
        assert!(picks.is_empty(), "{picks:?}");
        let missing: Vec<(&str, &str)> = warnings
            .iter()
            .filter_map(|w| match w {
                ParseWarning::InteractorChannelMissing {
                    interactor,
                    channel,
                } => Some((interactor.as_str(), channel.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(missing, [("toggleColor", "color"), ("toggle", "channels")]);
    }

    /// A hexbin draws counts and no element for a row, so a region beside one
    /// reads another mark, or says it has nothing to read.
    #[test]
    fn a_pick_passes_over_a_mark_that_draws_a_summary() {
        let hexbin = "- { mark: hexbin, data: { from: t }, x: a, y: b, fill: { count: } }\n";
        let region = "- { select: region, channels: [x, y], as: $sel }\n";
        let dot = "- { mark: dot, data: { from: t }, x: a, y: b }\n";
        let (found, _) = picks(&format!("{dot}{hexbin}{region}"));
        assert_eq!(found[0].1.mark.0, "root/plot[0]/mark[dot]");

        let (found, warnings) = picks(&format!("{hexbin}{region}"));
        assert!(found.is_empty(), "{found:?}");
        assert!(
            warnings.iter().any(|w| matches!(
                w,
                ParseWarning::InteractorChannelMissing { interactor, channel }
                    if interactor == "region" && channel == "x"
            )),
            "{warnings:?}"
        );
    }

    #[test]
    fn pan_zoom_bindings_resolve_axes_zoom_selections_and_field_overrides() {
        let yaml = r#"
data:
  t:
    - { a: 1, b: 2, c: 3, d: 4 }
vconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoom, x: $xs, y: $ys, xfield: c, yfield: d }
  - plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panX, x: $xs, y: $ignored }
  - plot:
      - { mark: dot, data: { from: t }, x: a, y: b }
      - { select: panZoomY, y: $ys }
  - plot:
      - { mark: dot, data: { from: t, filterBy: $xs }, x: c, y: b }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let analysis = analyse_spec(&out.spec).expect("analyses");
        assert!(analysis.warnings.is_empty(), "{:?}", analysis.warnings);
        assert_eq!(analysis.pan_zoom_bindings.len(), 3);

        let b0 = &analysis.pan_zoom_bindings[0];
        assert_eq!(b0.axes, PanAxes::Both);
        assert!(b0.zoom);
        assert_eq!(b0.x_selection.as_deref(), Some("xs"));
        assert_eq!(b0.y_selection.as_deref(), Some("ys"));
        assert_eq!(b0.x_field, Some(ChannelField::Column("c".to_string())));
        assert_eq!(b0.y_field, Some(ChannelField::Column("d".to_string())));
        assert_eq!(b0.plot_x_column.as_deref(), Some("a"));
        assert_eq!(b0.plot_y_column.as_deref(), Some("b"));

        let b1 = &analysis.pan_zoom_bindings[1];
        assert_eq!(b1.axes, PanAxes::X);
        assert!(!b1.zoom);
        assert_eq!(b1.x_selection.as_deref(), Some("xs"));
        assert_eq!(b1.y_selection, None);
        assert_eq!(b1.x_field, Some(ChannelField::Column("a".to_string())));
        assert_eq!(b1.y_field, None);

        let b2 = &analysis.pan_zoom_bindings[2];
        assert_eq!(b2.axes, PanAxes::Y);
        assert!(b2.zoom);
        assert_eq!(b2.x_selection, None);
        assert_eq!(b2.y_selection.as_deref(), Some("ys"));
        assert_eq!(b2.y_field, Some(ChannelField::Column("b".to_string())));

        // `$xs` is created implicitly so `filterBy: $xs` subscribes mark 3.
        assert!(
            analysis
                .selection_subscribers
                .get("xs")
                .is_some_and(|subs| subs.iter().any(|p| p.0.contains("vconcat[3]"))),
            "{:?}",
            analysis.selection_subscribers
        );
    }

    #[test]
    fn pan_zoom_bound_to_scalar_param_warns_and_drops_selection() {
        let yaml = r#"
params:
  val: 10
data:
  t:
    - { a: 1, b: 2 }
plot:
  - { mark: dot, data: { from: t }, x: a, y: b }
  - { select: panZoomX, x: $val }
"#;
        let out = parse_spec(yaml, Format::Yaml).expect("parses");
        let analysis = analyse_spec(&out.spec).expect("analyses");
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                ParseWarning::InteractorBindingNonSelection { name } if name == "val"
            )),
            "{:?}",
            analysis.warnings
        );
        assert_eq!(analysis.pan_zoom_bindings.len(), 1);
        assert_eq!(analysis.pan_zoom_bindings[0].x_selection, None);
    }

    #[test]
    fn grid_mark_subscribes_to_plot_domain_param_and_inline_rows_subscribe_to_param() {
        let yaml = r#"
data:
  pts:
    - { px: 10, py: 20 }
params:
  ends: [0, 100]
  caption: Hello
plot:
  - mark: raster
    data: { from: pts }
    x: px
    y: py
  - mark: text
    data: [{ label: $caption }]
    text: label
    frameAnchor: top-left
  - { mark: rasterTile, data: { from: pts }, x: px, y: py }
  - { mark: denseLine, data: { from: pts }, x: px, y: py }
  - { mark: vector, data: { from: pts }, x: px, y: py }
xDomain: $ends
"#;
        let spec = crate::parse::parse_spec(yaml, crate::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let graph = build_subscriber_graph(&spec);
        let ends_subs: Vec<&str> = graph
            .get("ends")
            .expect("ends subscribers")
            .iter()
            .map(|p| p.0.as_str())
            .collect();
        for grid in [
            "root/plot[0]/mark[raster]",
            "root/plot[2]/mark[rasterTile]",
            "root/plot[3]/mark[denseLine]",
        ] {
            assert!(
                ends_subs.contains(&grid),
                "{grid} must subscribe to plot xDomain param: {ends_subs:?}"
            );
        }
        assert!(
            !ends_subs.iter().any(|s| s.ends_with("mark[vector]")),
            "a vector's query has no use for the ends: {ends_subs:?}"
        );
        let caption_subs: Vec<&str> = graph
            .get("caption")
            .expect("caption subscribers")
            .iter()
            .map(|p| p.0.as_str())
            .collect();
        assert!(
            caption_subs.contains(&"root/plot[1]/mark[text]"),
            "inline text mark must subscribe to param inside data rows: {caption_subs:?}"
        );
    }

    #[test]
    fn inline_crossfilter_validation_unions_keys_across_heterogeneous_rows() {
        let yaml = r#"
data:
  pts:
    - { a: 1, b: 2 }
    - { a: 3, c: 4 }
params:
  sel: { select: crossfilter }
vconcat:
  - plot:
      - mark: dot
        data: { from: pts }
        x: a
        y: c
      - select: intervalY
        as: $sel
  - plot:
      - mark: dot
        data: { from: pts, filterBy: $sel }
        x: a
        y: b
"#;
        let spec = crate::parse::parse_spec(yaml, crate::parse::Format::Yaml)
            .expect("parses")
            .spec;
        assert!(
            validate_crossfilter_columns(&spec).is_ok(),
            "column `c` present only on row 2 must be recognised in inline source schema"
        );
    }

    #[test]
    fn schema_qualified_interval_slider_parses_without_warning() {
        let yaml = r#"
params:
  q: { select: intersect }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: [sales, orders]
    column: amount
"#;
        let spec = crate::parse::parse_spec(yaml, crate::parse::Format::Yaml)
            .expect("parses")
            .spec;
        let mut warnings = Vec::new();
        let sliders = build_interval_sliders(&spec, &mut warnings);
        assert!(
            warnings.is_empty(),
            "schema-qualified data-derived slider must not warn: {warnings:?}"
        );
        assert_eq!(sliders.len(), 1);
        assert_eq!(
            sliders[0].from,
            Some(crate::ast::TableSource::Qualified(vec![
                "sales".to_string(),
                "orders".to_string(),
            ]))
        );
    }

    #[test]
    fn stacked_area_rect_and_bar_interval_classification() {
        let first_mark = |yaml: &str| {
            let spec = crate::parse::parse_spec(yaml, crate::parse::Format::Yaml)
                .expect("parses")
                .spec;
            let Some(Component::Plot(plot)) = spec.root else {
                panic!("expected plot");
            };
            let Component::Mark(mark) = plot.items.into_iter().next().expect("mark") else {
                panic!("expected mark");
            };
            mark
        };

        let none = crate::layout::StackOffset::None;
        let normalize = crate::layout::StackOffset::Normalize;

        // Bare `area` stacks when none of x1/x2/y1/y2 is written and a series splits it.
        let bare =
            first_mark("plot:\n  - { mark: area, data: { from: t }, x: d, y: v, fill: s }\n");
        let expected_area = Some(StackedRows {
            band: "d".to_string(),
            value: "v".to_string(),
            value_key: "y",
        });
        assert_eq!(stacked_area(&bare, None), expected_area);
        assert_eq!(stacked_rows(&bare, None, none), expected_area);

        let bounded_area = first_mark(
            "plot:\n  - { mark: area, data: { from: t }, x: d, y: v, x1: a, fill: s }\n",
        );
        assert_eq!(stacked_area(&bounded_area, None), None);

        // Unsplit `areaY` with an active offset (`normalize`, `center`, `wiggle`)
        // stacks even without a series column or under `z: null`; plain or
        // `offset: null` unsplit areas stay unstacked.
        for active in [
            "plot:\n  - { mark: areaY, data: { from: t }, x: d, y: v, offset: normalize }\n",
            "plot:\n  - { mark: areaY, data: { from: t }, x: d, y: v, offset: center, z: null }\n",
            "plot:\n  - { mark: areaY, data: { from: t }, x: d, y: v, offset: wiggle }\n",
        ] {
            let mark = first_mark(active);
            assert_eq!(stacked_area(&mark, None), expected_area, "{active}");
        }
        for inactive in [
            "plot:\n  - { mark: areaY, data: { from: t }, x: d, y: v }\n",
            "plot:\n  - { mark: areaY, data: { from: t }, x: d, y: v, offset: null }\n",
            "plot:\n  - { mark: areaY, data: { from: t }, x: d, y1: a, y: v, offset: normalize }\n",
        ] {
            let mark = first_mark(inactive);
            assert_eq!(stacked_area(&mark, None), None, "{inactive}");
        }

        // Unbinned `rect`, `rectY`, and `rectX` stack across series or explicit
        // stack controls (`order`, `reverse`, active `offset` or plot `stackOffset`)
        // unless excluded.
        let bare_rect = first_mark(
            "plot:\n  - { mark: rect, data: { from: t }, x1: lo, x2: hi, y: v, fill: s }\n",
        );
        assert_eq!(
            stacked_rect(&bare_rect, None, none),
            Some(StackedRows {
                band: "lo".to_string(),
                value: "v".to_string(),
                value_key: "y",
            })
        );
        let bounded_bare_rect = first_mark(
            "plot:\n  - { mark: rect, data: { from: t }, x1: lo, x2: hi, y1: a, y2: b, fill: s }\n",
        );
        assert_eq!(stacked_rect(&bounded_bare_rect, None, none), None);

        // Plot-level `stackOffset: normalize` activates stacking on an unsplit
        // rect unless mark-level `offset: null` or `z: null` turns it off.
        let unsplit_rect =
            first_mark("plot:\n  - { mark: rectY, data: { from: t }, x1: lo, x2: hi, y: v }\n");
        assert_eq!(stacked_rect(&unsplit_rect, None, none), None);
        assert_eq!(
            stacked_rect(&unsplit_rect, None, normalize),
            Some(StackedRows {
                band: "lo".to_string(),
                value: "v".to_string(),
                value_key: "y",
            })
        );
        let offset_null_rect = first_mark(
            "plot:\n  - { mark: rectY, data: { from: t }, x1: lo, x2: hi, y: v, offset: null }\n",
        );
        assert_eq!(stacked_rect(&offset_null_rect, None, normalize), None);
        let z_null_rect = first_mark(
            "plot:\n  - { mark: rectY, data: { from: t }, x1: lo, x2: hi, y: v, z: null }\n",
        );
        assert_eq!(stacked_rect(&z_null_rect, None, normalize), None);

        let ordered_rect =
            first_mark("plot:\n  - { mark: rectY, data: { from: t }, x: k, y: v, order: sum }\n");
        assert_eq!(
            stacked_rect(&ordered_rect, None, none),
            Some(StackedRows {
                band: "k".to_string(),
                value: "v".to_string(),
                value_key: "y",
            })
        );
        let reversed_rect = first_mark(
            "plot:\n  - { mark: rectY, data: { from: t }, x: k, y: v, reverse: true }\n",
        );
        assert!(stacked_rect(&reversed_rect, None, none).is_some());
        let z_null_ordered = first_mark(
            "plot:\n  - { mark: rectY, data: { from: t }, x: k, y: v, order: sum, z: null }\n",
        );
        assert_eq!(stacked_rect(&z_null_ordered, None, none), None);

        let rect_xy =
            first_mark("plot:\n  - { mark: rectY, data: { from: t }, x: k, y: v, fill: s }\n");
        let expected_rect = Some(StackedRows {
            band: "k".to_string(),
            value: "v".to_string(),
            value_key: "y",
        });
        assert_eq!(stacked_rect(&rect_xy, None, none), expected_rect);
        assert_eq!(stacked_rows(&rect_xy, None, none), expected_rect);

        let rect_span = first_mark(
            "plot:\n  - { mark: rectY, data: { from: t }, x1: lo, x2: hi, y: v, z: s }\n",
        );
        assert_eq!(
            stacked_rect(&rect_span, None, none),
            Some(StackedRows {
                band: "lo".to_string(),
                value: "v".to_string(),
                value_key: "y",
            })
        );

        let rect_x = first_mark(
            "plot:\n  - { mark: rectX, data: { from: t }, y1: lo, y2: hi, x: v, stroke: s }\n",
        );
        assert_eq!(
            stacked_rect(&rect_x, None, none),
            Some(StackedRows {
                band: "lo".to_string(),
                value: "v".to_string(),
                value_key: "x",
            })
        );

        for excluded in [
            "plot:\n  - { mark: rectY, data: { from: t }, x: k, y: v, fill: steelblue }\n",
            "plot:\n  - { mark: rectY, data: { from: t }, x: k, y: v, fill: s, z: null }\n",
            "plot:\n  - { mark: rectY, data: { from: t }, x: k, y1: a, y: v, fill: s }\n",
            "plot:\n  - { mark: rectY, data: { from: t }, x: { bin: k }, y: { count: null }, fill: s }\n",
            "plot:\n  - { mark: rectY, data: { from: t }, x1: lo, x2: hi, y: v, fill: s, interval: 2 }\n",
        ] {
            let mark = first_mark(excluded);
            assert_eq!(stacked_rect(&mark, None, none), None, "{excluded}");
            assert_eq!(stacked_rows(&mark, None, none), None, "{excluded}");
        }

        // `barY`/`barX` with `interval` draw unstacked spans, not stacked totals.
        for interval_bar in [
            "plot:\n  - { mark: barY, data: { from: t }, x: k, y: v, interval: 2 }\n",
            "plot:\n  - { mark: barX, data: { from: t }, y: k, x: v, interval: day }\n",
        ] {
            let mark = first_mark(interval_bar);
            assert_eq!(stacked_bar(&mark), None, "{interval_bar}");
            assert_eq!(stacked_rows(&mark, None, none), None, "{interval_bar}");
        }
    }

    #[test]
    fn split_bar_aggregate_withholds_highlight_while_unsplit_struct_bar_honours_it() {
        let first_mark = |spec: &crate::ast::Spec| -> Mark {
            let Some(Component::Plot(plot)) = &spec.root else {
                panic!("expected root plot");
            };
            plot.items
                .iter()
                .find_map(|c| match c {
                    Component::Mark(m) => Some(m.clone()),
                    _ => None,
                })
                .expect("expected mark")
        };

        // Split bar with additive aggregate: must withhold highlight with HighlightOnAggregate.
        let split_sum = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: barY
    data: { from: sales }
    x: category
    y: { sum: amount }
    fill: region
  - { select: highlight, by: $sel }
"#;
        let parsed =
            crate::parse::parse_spec(split_sum, crate::parse::Format::Yaml).expect("parses");
        let analysis = analyse_spec(&parsed.spec).expect("analysis ok");
        assert!(!mark_can_honour_highlight(&first_mark(&parsed.spec)));
        assert!(
            analysis
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::HighlightOnAggregate { .. })),
            "expected HighlightOnAggregate for split sum bar, got {:?}",
            analysis.warnings
        );

        // Split bar with non-additive aggregate: still HighlightOnAggregate, not NonAdditive.
        let split_avg = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: barY
    data: { from: sales }
    x: category
    y: { avg: amount }
    fill: region
  - { select: highlight, by: $sel }
"#;
        let parsed =
            crate::parse::parse_spec(split_avg, crate::parse::Format::Yaml).expect("parses");
        let analysis = analyse_spec(&parsed.spec).expect("analysis ok");
        assert!(!mark_can_honour_highlight(&first_mark(&parsed.spec)));
        assert!(
            analysis
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::HighlightOnAggregate { .. })),
            "expected HighlightOnAggregate for split avg bar, got {:?}",
            analysis.warnings
        );
        assert!(
            !analysis
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::HighlightOnNonAdditiveAggregate { .. })),
            "split avg bar must not emit HighlightOnNonAdditiveAggregate: {:?}",
            analysis.warnings
        );

        // Unsplit bar over a folded struct field with additive aggregate honours highlight.
        let struct_sum = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: barY
    data: { from: sales }
    x: { sql: '"category"."name"', label: "category.name" }
    y: { sum: { sql: '"category"."amount"', label: "category.amount" } }
  - { select: toggleX, as: $sel }
  - { select: highlight, by: $sel }
"#;
        let parsed =
            crate::parse::parse_spec(struct_sum, crate::parse::Format::Yaml).expect("parses");
        let analysis = analyse_spec(&parsed.spec).expect("analysis ok");
        assert!(mark_can_honour_highlight(&first_mark(&parsed.spec)));
        assert_eq!(analysis.highlight_bindings.len(), 1);
        assert!(
            analysis.warnings.is_empty(),
            "unsplit struct sum bar must not warn on highlight: {:?}",
            analysis.warnings
        );

        // Unsplit bar over a folded struct field with non-additive aggregate emits NonAdditive.
        let struct_avg = r#"
params:
  sel: { select: crossfilter }
plot:
  - mark: barY
    data: { from: sales }
    x: { sql: '"category"."name"', label: "category.name" }
    y: { avg: { sql: '"category"."amount"', label: "category.amount" } }
  - { select: highlight, by: $sel }
"#;
        let parsed =
            crate::parse::parse_spec(struct_avg, crate::parse::Format::Yaml).expect("parses");
        let analysis = analyse_spec(&parsed.spec).expect("analysis ok");
        assert!(!mark_can_honour_highlight(&first_mark(&parsed.spec)));
        assert!(
            analysis
                .warnings
                .iter()
                .any(|w| matches!(w, ParseWarning::HighlightOnNonAdditiveAggregate { .. })),
            "expected HighlightOnNonAdditiveAggregate for unsplit struct avg bar, got {:?}",
            analysis.warnings
        );
    }
}
