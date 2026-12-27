//! Multi-view placement collectors for plots, concat titles, inputs, and
//! legends, plus AST node collectors by component path.

use crate::ast::{Component, Input, PlotNode, Spec};

use super::{
    compute_layout, compute_layout_with, is_legend_host, plot_above_legend, LayoutNode,
    LegendHosts, Rect, PLOT_TITLE_BAND,
};

// ---------------------------------------------------------------------------
// Plot placement (multi-view)
// ---------------------------------------------------------------------------

/// A plot leaf with its component-path identity and positioned rect.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedPlot {
    /// Component path of the plot node (e.g. `root`, `root/hconcat[0]`).
    /// Matches `brightfield_sql::collect_plot_groups`' `plot_path`, so a
    /// positioned plot joins back to its marks' data.
    pub path: String,
    /// The plot's position and size within the viewport.
    pub rect: Rect,
}

/// A titled `hconcat` / `vconcat` container with its positioned title band and
/// declared title text.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedConcatTitle {
    /// Component path of the concat node (e.g. `root`, `root/vconcat[0]`).
    pub path: String,
    /// The title band reserved at the top of the concat: as wide as the concat
    /// and [`PLOT_TITLE_BAND`] tall.
    pub rect: Rect,
    /// The concat's declared title text.
    pub title: String,
}

/// The positioned concat titles of a spec, in tree order.
#[must_use]
pub fn placed_concat_titles(spec: &Spec, viewport: Rect) -> Vec<PlacedConcatTitle> {
    placed_concat_titles_with(spec, viewport, &|_, _| PLOT_TITLE_BAND)
}

/// [`placed_concat_titles`], measuring each titled concat's heading band with
/// `title_height(title, width)`.
#[must_use]
pub fn placed_concat_titles_with(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
) -> Vec<PlacedConcatTitle> {
    let mut out = Vec::new();
    if let (Some(root), Some(tree)) = (
        &spec.root,
        compute_layout_with(spec, viewport, title_height),
    ) {
        collect_placed_concat_titles(root, &tree, "root", title_height, &mut out);
    }
    out
}

fn collect_placed_concat_titles(
    component: &Component,
    node: &LayoutNode,
    path: &str,
    title_height: &dyn Fn(&str, f64) -> f64,
    out: &mut Vec<PlacedConcatTitle>,
) {
    match (component, node) {
        (Component::HConcat(concat), LayoutNode::HConcat { rect, children }) => {
            if let Some(title) = &concat.title {
                out.push(PlacedConcatTitle {
                    path: path.to_string(),
                    rect: Rect::new(rect.x, rect.y, rect.width, title_height(title, rect.width)),
                    title: title.clone(),
                });
            }
            for (i, (item, child)) in concat.items.iter().zip(children).enumerate() {
                collect_placed_concat_titles(
                    item,
                    child,
                    &format!("{path}/hconcat[{i}]"),
                    title_height,
                    out,
                );
            }
        }
        (Component::VConcat(concat), LayoutNode::VConcat { rect, children }) => {
            if let Some(title) = &concat.title {
                out.push(PlacedConcatTitle {
                    path: path.to_string(),
                    rect: Rect::new(rect.x, rect.y, rect.width, title_height(title, rect.width)),
                    title: title.clone(),
                });
            }
            for (i, (item, child)) in concat.items.iter().zip(children).enumerate() {
                collect_placed_concat_titles(
                    item,
                    child,
                    &format!("{path}/vconcat[{i}]"),
                    title_height,
                    out,
                );
            }
        }
        _ => {}
    }
}

/// The positioned plot leaves of a spec, each with its component-path identity.
///
/// This is the multi-view consumer's view of the layout — "where does each plot
/// go, and which plot is it?" The `path` join key matches the per-plot mark
/// grouping, so a renderer can place each plot's scene at its rect.
#[must_use]
pub fn placed_plots(spec: &Spec, viewport: Rect) -> Vec<PlacedPlot> {
    placed_plots_with(spec, viewport, &|_, _| PLOT_TITLE_BAND)
}

/// [`placed_plots`], measuring each titled concat's heading band with
/// `title_height(title, width)`.
#[must_use]
pub fn placed_plots_with(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
) -> Vec<PlacedPlot> {
    let mut out = Vec::new();
    if let Some(tree) = compute_layout_with(spec, viewport, title_height) {
        collect_placed_plots(&tree, "root", &mut out);
    }
    out
}

fn collect_placed_plots(node: &LayoutNode, path: &str, out: &mut Vec<PlacedPlot>) {
    match node {
        LayoutNode::Plot { rect, .. } => out.push(PlacedPlot {
            path: path.to_string(),
            rect: *rect,
        }),
        LayoutNode::HConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_placed_plots(child, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        LayoutNode::VConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_placed_plots(child, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        // Non-plot leaves (spacers, standalone legends/inputs/marks) are not
        // plot render units; ignored here.
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Input placement (widgets)
// ---------------------------------------------------------------------------

/// A composition-level input widget (e.g. a slider) with its component-path
/// identity and positioned rect — the input analogue of [`PlacedPlot`].
///
/// The `path` uses the same scheme as [`PlacedPlot`] / `collect_plot_groups`
/// (`root`, `root/hconcat[0]`, …), so it joins to the input's AST node via
/// [`collect_input_nodes`]. See [`placed_input_nodes`] for the joined view.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedInput {
    /// Component path of the input node.
    pub path: String,
    /// The widget's position and reserved size within the viewport.
    pub rect: Rect,
}

/// The positioned composition-level input leaves of a spec.
///
/// Mirrors [`placed_plots`]: walks the layout tree and emits one [`PlacedInput`]
/// per `input:` node placed in an hconcat/vconcat. Inputs nested inside a plot's
/// items are not composition widgets and are ignored (matching
/// the private `collect_placed_plots`'s stop-at-plot behaviour).
#[must_use]
pub fn placed_inputs(spec: &Spec, viewport: Rect) -> Vec<PlacedInput> {
    let mut out = Vec::new();
    if let Some(tree) = compute_layout(spec, viewport) {
        collect_placed_inputs(&tree, "root", &mut out);
    }
    out
}

/// [`placed_inputs`] using a custom `title_height` measurer (matching
/// [`placed_plots_with`] and [`placed_concat_titles_with`] when concat headings
/// wrap across lines).
#[must_use]
pub fn placed_inputs_with(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
) -> Vec<PlacedInput> {
    let mut out = Vec::new();
    if let Some(tree) = compute_layout_with(spec, viewport, title_height) {
        collect_placed_inputs(&tree, "root", &mut out);
    }
    out
}

fn collect_placed_inputs(node: &LayoutNode, path: &str, out: &mut Vec<PlacedInput>) {
    match node {
        LayoutNode::Input { rect } => out.push(PlacedInput {
            path: path.to_string(),
            rect: *rect,
        }),
        LayoutNode::HConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_placed_inputs(child, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        LayoutNode::VConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_placed_inputs(child, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        // Stop at plots (a slider is a composition sibling, not a plot item);
        // ignore spacers/legends/marks/interactors.
        _ => {}
    }
}

/// The composition-level input AST nodes of a spec, each paired with its
/// component path — the node-side of the [`placed_inputs`] join.
///
/// Walks the [`Component`] tree with the *same* path scheme as
/// the private `collect_placed_inputs` (which walks the layout tree). Because
/// [`compute_layout`] maps each Component to exactly one LayoutNode, the paths
/// align, so a placed rect joins to its `Input` node by path.
#[must_use]
pub fn collect_input_nodes(spec: &Spec) -> Vec<(String, &Input)> {
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_input_nodes_in(root, "root", &mut out);
    }
    out
}

fn collect_input_nodes_in<'a>(
    component: &'a Component,
    path: &str,
    out: &mut Vec<(String, &'a Input)>,
) {
    match component {
        Component::Input(input) => out.push((path.to_string(), input)),
        Component::HConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_input_nodes_in(item, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        Component::VConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_input_nodes_in(item, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        // Stop at plots; ignore spacers/legends/marks/interactors.
        _ => {}
    }
}

/// Positioned input widgets joined to their AST nodes: `(rect, &Input)` per
/// composition-level input. This is the app-facing view — build a
/// widget binding from each `&Input` and host a widget at its `rect`.
#[must_use]
pub fn placed_input_nodes(spec: &Spec, viewport: Rect) -> Vec<(Rect, &Input)> {
    let placed = placed_inputs(spec, viewport);
    let nodes = collect_input_nodes(spec);
    placed
        .into_iter()
        .filter_map(|p| {
            nodes
                .iter()
                .find(|(path, _)| path == &p.path)
                .map(|(_, node)| (p.rect, *node))
        })
        .collect()
}

/// The plot AST nodes of a spec, each paired with its component path — the
/// same path scheme as [`placed_plots`]. Lets a consumer join a positioned plot
/// back to its `PlotNode` (e.g. to read the `name` attribute a standalone
/// legend's `for:` references).
#[must_use]
pub fn collect_plot_nodes(spec: &Spec) -> Vec<(String, &PlotNode)> {
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_plot_nodes_in(root, "root", &mut out);
    }
    out
}

fn collect_plot_nodes_in<'a>(
    component: &'a Component,
    path: &str,
    out: &mut Vec<(String, &'a PlotNode)>,
) {
    match component {
        Component::Plot(plot) => out.push((path.to_string(), plot)),
        Component::HConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_plot_nodes_in(item, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        Component::VConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_plot_nodes_in(item, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Legend placement (standalone colour legends)
// ---------------------------------------------------------------------------

/// A composition-level standalone `legend:` node with its component-path
/// identity and positioned rect — the legend analogue of [`PlacedInput`].
///
/// Uses the same path scheme as [`PlacedPlot`] / [`placed_inputs`], so a placed
/// legend joins to its [`LegendNode`](crate::ast::LegendNode) via
/// [`collect_legend_nodes`]. See [`placed_legend_nodes`] for the joined view an
/// app hosts.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedLegend {
    /// Component path of the legend node.
    pub path: String,
    /// The legend's position and reserved size within the viewport.
    pub rect: Rect,
}

/// The positioned composition-level standalone legends of a spec.
///
/// Mirrors [`placed_inputs`]: walks the layout tree and emits one
/// [`PlacedLegend`] per `legend:` node placed in an hconcat/vconcat. A legend
/// nested inside a plot's items is that plot's own inline legend (drawn in the
/// plot scene), not a composition node, so it is ignored here.
#[must_use]
pub fn placed_legends(spec: &Spec, viewport: Rect) -> Vec<PlacedLegend> {
    placed_legends_with(spec, viewport, &|_, _| PLOT_TITLE_BAND)
}

/// [`placed_legends`], measuring each titled concat's heading band with
/// `title_height(title, width)`.
#[must_use]
pub fn placed_legends_with(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
) -> Vec<PlacedLegend> {
    let mut out = Vec::new();
    if let Some(tree) = compute_layout_with(spec, viewport, title_height) {
        collect_placed_legends(&tree, "root", &mut out);
    }
    out
}

fn collect_placed_legends(node: &LayoutNode, path: &str, out: &mut Vec<PlacedLegend>) {
    match node {
        LayoutNode::Legend { rect } => out.push(PlacedLegend {
            path: path.to_string(),
            rect: *rect,
        }),
        LayoutNode::HConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_placed_legends(child, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        LayoutNode::VConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_placed_legends(child, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        // Stop at plots (an inline legend is a plot item, not a composition
        // node); ignore spacers/inputs/marks/interactors.
        _ => {}
    }
}

/// The composition-level standalone legend AST nodes, each paired with its
/// component path — the node-side of the [`placed_legends`] join. Walks the
/// [`Component`] tree with the same path scheme as the private
/// `collect_placed_legends`.
#[must_use]
pub fn collect_legend_nodes(spec: &Spec) -> Vec<(String, &crate::ast::LegendNode)> {
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_legend_nodes_in(root, "root", &mut out);
    }
    out
}

fn collect_legend_nodes_in<'a>(
    component: &'a Component,
    path: &str,
    out: &mut Vec<(String, &'a crate::ast::LegendNode)>,
) {
    match component {
        Component::Legend(legend) => out.push((path.to_string(), legend)),
        Component::HConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_legend_nodes_in(item, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        Component::VConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_legend_nodes_in(item, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        // Stop at plots; ignore spacers/inputs/marks/interactors.
        _ => {}
    }
}

/// Positioned standalone legends joined to their AST nodes: `(rect, &LegendNode)`
/// per composition-level legend. The app-facing view — resolve each legend's
/// `for:` plot and draw its colour scale at `rect`.
#[must_use]
pub fn placed_legend_nodes(spec: &Spec, viewport: Rect) -> Vec<(Rect, &crate::ast::LegendNode)> {
    let placed = placed_legends(spec, viewport);
    let nodes = collect_legend_nodes(spec);
    placed
        .into_iter()
        .filter_map(|p| {
            nodes
                .iter()
                .find(|(path, _)| path == &p.path)
                .map(|(_, node)| (p.rect, *node))
        })
        .collect()
}

/// A standalone colour legend placed in the band under the plot it is for: the
/// plot, the legend and the band's rect.
#[derive(Debug, Clone, PartialEq)]
pub struct BelowLegend {
    /// Component path of the plot the legend is for — the join key
    /// [`PlacedPlot::path`] carries.
    pub plot_path: String,
    /// Component path of the legend node.
    pub legend_path: String,
    /// The band, on the same plane as [`PlacedPlot::rect`]: [`super::BELOW_LEGEND_HEIGHT`]
    /// high, as wide as the plot, directly under it.
    pub rect: Rect,
}

/// The standalone colour legends of a spec that sit under the plot they are
/// for: a legend in a `vconcat` after a sibling plot whose `name:` its `for:`
/// names. A standalone legend placed any other way — in an `hconcat`, for a plot
/// that is not its sibling, with no `for:` — is not here, and the shell draws the
/// plot's legend at its right.
///
/// The rect is [`placed_legends`]'s, so it is the one the layout reserved: the
/// plot above it was laid out in the height that was left.
#[must_use]
pub fn below_legends(spec: &Spec, viewport: Rect) -> Vec<BelowLegend> {
    below_legends_with(spec, viewport, &|_, _| PLOT_TITLE_BAND)
}

/// [`below_legends`], measuring each titled concat's heading band with
/// `title_height(title, width)`.
#[must_use]
pub fn below_legends_with(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
) -> Vec<BelowLegend> {
    let placed = placed_legends_with(spec, viewport, title_height);
    let hosts = LegendHosts::of(spec);
    let mut out = Vec::new();
    if let Some(root) = &spec.root {
        collect_below_legends(root, "root", &placed, &hosts, &mut out);
    }
    out
}

fn collect_below_legends(
    component: &Component,
    path: &str,
    placed: &[PlacedLegend],
    hosts: &LegendHosts<'_>,
    out: &mut Vec<BelowLegend>,
) {
    match component {
        Component::HConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                collect_below_legends(item, &format!("{path}/hconcat[{i}]"), placed, hosts, out);
            }
        }
        Component::VConcat(concat) => {
            for (i, item) in concat.items.iter().enumerate() {
                let item_path = format!("{path}/vconcat[{i}]");
                match plot_above_legend(concat, i, hosts) {
                    Some(plot) => {
                        if let Some(legend) = placed.iter().find(|p| p.path == item_path) {
                            out.push(BelowLegend {
                                plot_path: format!("{path}/vconcat[{plot}]"),
                                legend_path: item_path,
                                rect: legend.rect,
                            });
                        }
                    }
                    None => collect_below_legends(item, &item_path, placed, hosts, out),
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Legends of a plot that holds no mark
// ---------------------------------------------------------------------------

/// A legend that is drawn where it stands on the page, in its own box: one in
/// a plot that holds legends and no mark, or a standalone one whose `for:`
/// names such a plot.
#[derive(Debug, Clone, PartialEq)]
pub struct PageLegend {
    /// Component path of the legend node. One in a plot has the path of the
    /// plot's item (`<plot>/plot[<index>]`).
    pub path: String,
    /// Component path of the plot whose scale the legend shows.
    pub plot_path: String,
    /// The legend's box, on the same plane as [`PlacedPlot::rect`].
    pub rect: Rect,
}

/// The legends of a spec that are drawn where they stand
/// ([`PageLegend`]), in file order: each legend in a plot that holds legends
/// and no mark ([`is_legend_host`]), and each standalone legend whose `for:`
/// names such a plot. A plot with a mark draws its legends in the band at its
/// right or under it, so none of them is listed here.
///
/// A `for:` that two plots answer to means the later of them, and one that is
/// a `$param` names no plot.
#[must_use]
pub fn page_legends_with(
    spec: &Spec,
    viewport: Rect,
    title_height: &dyn Fn(&str, f64) -> f64,
) -> Vec<PageLegend> {
    let plots = collect_plot_nodes(spec);
    if !plots.iter().any(|(_, plot)| is_legend_host(plot)) {
        return Vec::new();
    }
    let Some(tree) = compute_layout_with(spec, viewport, title_height) else {
        return Vec::new();
    };
    let mut boxes = Vec::new();
    collect_legend_boxes(&tree, "root", &mut boxes);
    let standalone = collect_legend_nodes(spec);
    let host_named = |legend: &crate::ast::LegendNode| -> Option<&str> {
        let Some(crate::ast::ValueOrParamRef::Value(crate::ast::SpecValue::String(named))) =
            legend.options.get("for")
        else {
            return None;
        };
        plots
            .iter()
            .rev()
            .find(|(_, plot)| {
                matches!(plot.attributes.get("name"), Some(crate::ast::SpecValue::String(n)) if n == named)
            })
            .filter(|(_, plot)| is_legend_host(plot))
            .map(|(path, _)| path.as_str())
    };
    boxes
        .into_iter()
        .filter_map(|(path, own_plot, rect)| {
            let plot_path = match own_plot {
                Some(plot_path) => plots
                    .iter()
                    .find(|(p, plot)| *p == plot_path && is_legend_host(plot))
                    .map(|(p, _)| p.clone())?,
                None => {
                    let (_, legend) = standalone.iter().find(|(p, _)| *p == path)?;
                    host_named(legend)?.to_string()
                }
            };
            Some(PageLegend {
                path,
                plot_path,
                rect,
            })
        })
        .collect()
}

/// Each legend's box in the layout, with its path and, for one in a plot, the
/// plot's path.
fn collect_legend_boxes(
    node: &LayoutNode,
    path: &str,
    out: &mut Vec<(String, Option<String>, Rect)>,
) {
    match node {
        LayoutNode::Legend { rect } => out.push((path.to_string(), None, *rect)),
        LayoutNode::Plot { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                if let LayoutNode::Legend { rect } = child {
                    out.push((format!("{path}/plot[{i}]"), Some(path.to_string()), *rect));
                }
            }
        }
        LayoutNode::HConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_legend_boxes(child, &format!("{path}/hconcat[{i}]"), out);
            }
        }
        LayoutNode::VConcat { children, .. } => {
            for (i, child) in children.iter().enumerate() {
                collect_legend_boxes(child, &format!("{path}/vconcat[{i}]"), out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::SLIDER_SPEC;
    use super::*;
    use crate::parse::{parse_spec, Format};

    // placed_inputs surfaces a composition-level input's
    // rect + path (the rect the multi-view extraction used to drop).
    #[test]
    fn placed_inputs_path_and_rect() {
        let parsed = parse_spec(SLIDER_SPEC, Format::Yaml).expect("parse");
        let inputs = placed_inputs(&parsed.spec, Rect::new(0.0, 0.0, 0.0, 0.0));
        assert_eq!(inputs.len(), 1, "one composition-level input");
        assert_eq!(inputs[0].path, "root/vconcat[0]/hconcat[1]");
        // Reserved 200x32, stacked right of the 300-wide plot.
        assert_eq!(inputs[0].rect, Rect::new(300.0, 0.0, 200.0, 32.0));

        // A plots-only spec yields no placed inputs.
        let plots_only = r#"
data:
  t: [{ x: 1, y: 2 }]
plot:
  - { mark: dot, data: { from: t }, x: x, y: y }
"#;
        let p2 = parse_spec(plots_only, Format::Yaml).expect("parse");
        assert!(placed_inputs(&p2.spec, Rect::zero()).is_empty());
    }

    // collect_input_nodes paths match placed_inputs, and
    // placed_input_nodes joins each rect to the Input that writes the param.
    #[test]
    fn collect_input_nodes_and_join() {
        let parsed = parse_spec(SLIDER_SPEC, Format::Yaml).expect("parse");
        let spec = &parsed.spec;

        let nodes = collect_input_nodes(spec);
        let placed = placed_inputs(spec, Rect::zero());
        assert_eq!(nodes.len(), 1);
        assert_eq!(placed.len(), 1);
        assert_eq!(nodes[0].0, placed[0].path, "node path matches placed path");
        assert_eq!(
            nodes[0].1.as_param.as_ref().map(|p| p.0.as_str()),
            Some("threshold"),
            "the input writes $threshold"
        );

        let joined = placed_input_nodes(spec, Rect::zero());
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].0, Rect::new(300.0, 0.0, 200.0, 32.0));
        assert_eq!(
            joined[0].1.as_param.as_ref().map(|p| p.0.as_str()),
            Some("threshold")
        );
    }

    // multi-view: placed_plots joins identity to positioned rects
    #[test]
    fn mvdash_placed_plots_hconcat_paths_and_rects() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 2 }
hconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: x, y: y }
    width: 300
    height: 200
  - plot:
      - { mark: line, data: { from: t }, x: x, y: y }
    width: 300
    height: 200
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let plots = placed_plots(&parsed.spec, Rect::new(0.0, 0.0, 0.0, 0.0));

        assert_eq!(plots.len(), 2, "two plots placed");
        // Paths match collect_plot_groups' plot_path so data joins to position.
        assert_eq!(plots[0].path, "root/hconcat[0]");
        assert_eq!(plots[1].path, "root/hconcat[1]");
        // hconcat stacks left-to-right with declared sizes.
        assert_eq!(plots[0].rect, Rect::new(0.0, 0.0, 300.0, 200.0));
        assert_eq!(plots[1].rect, Rect::new(300.0, 0.0, 300.0, 200.0));
    }

    // Spacer hosting: an `hspace:` between two plots offsets the right plot by
    // the gap. placed_plots drives both the window and the composite, so the
    // offset is the whole of "hosting" a spacer (a gap renders nothing).
    #[test]
    fn hspace_offsets_subsequent_plot() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 2 }
hconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: x, y: y }
    width: 300
    height: 200
  - hspace: 64
  - plot:
      - { mark: line, data: { from: t }, x: x, y: y }
    width: 300
    height: 200
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let plots = placed_plots(&parsed.spec, Rect::zero());
        assert_eq!(plots.len(), 2, "spacers are not plots");
        assert_eq!(plots[0].rect.x, 0.0);
        // Second plot pushed right by plot-0 width (300) + the 64px spacer.
        assert_eq!(
            plots[1].rect.x, 364.0,
            "the 64px hspace offsets the right plot"
        );
    }

    // The vspace twin of the above, and the evidence behind
    // `ComponentKind::VSpace`'s status: a `vspace:` between two stacked plots
    // pushes the lower plot down through the SAME `placed_plots` call the
    // window and the composite both take. `sorted-bars.yaml` (vendored,
    // unmodified) declares exactly this shape.
    #[test]
    fn vspace_offsets_subsequent_plot() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 2 }
vconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: x, y: y }
    width: 300
    height: 200
  - vspace: 40
  - plot:
      - { mark: line, data: { from: t }, x: x, y: y }
    width: 300
    height: 200
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let plots = placed_plots(&parsed.spec, Rect::zero());
        assert_eq!(plots.len(), 2, "spacers are not plots");
        assert_eq!(plots[0].rect.y, 0.0);
        // Second plot pushed down by plot-0 height (200) + the 40px spacer.
        assert_eq!(
            plots[1].rect.y, 240.0,
            "the 40px vspace offsets the lower plot"
        );
    }

    // Standalone legend placement: a composition-level `legend:` node is emitted
    // by placed_legends (an inline plot legend is not), joined to its LegendNode.
    #[test]
    fn placed_legend_nodes_join_rect_to_node() {
        let yaml = r#"
data:
  t:
    - { x: 1, y: 2, grp: a }
hconcat:
  - plot:
      - { mark: dot, data: { from: t }, x: x, y: y, fill: grp }
    name: scatter
    width: 300
    height: 200
  - legend: color
    for: scatter
"#;
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let legends = placed_legends(&parsed.spec, Rect::zero());
        assert_eq!(legends.len(), 1, "one standalone legend");
        assert_eq!(legends[0].path, "root/hconcat[1]");
        // Positioned to the right of the 300px plot.
        assert_eq!(legends[0].rect.x, 300.0);

        let joined = placed_legend_nodes(&parsed.spec, Rect::zero());
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].1.channel, crate::vocab::LegendChannel::Color);
    }

    /// A plot that holds a legend and no mark is as large as its legend, and
    /// the legend beside it and for it takes a box of its own: neither is drawn
    /// in a plot's band, so each needs room on the page. A legend's `width:`
    /// and `height:` size its box.
    #[test]
    fn a_plot_of_legends_alone_is_as_large_as_they_are() {
        use super::super::{PAGE_LEGEND_HEIGHT, PAGE_LEGEND_WIDTH};
        let parsed = parse_spec(
            "hconcat:\n  - plot:\n    - legend: opacity\n    - legend: symbol\n      width: 200\n      height: 30\n    name: host\n    width: 0\n    height: 20\n    opacityDomain: [0, 100]\n  - hspace: 10\n  - legend: opacity\n    for: host\n",
            Format::Yaml,
        )
        .expect("parse");
        let legends = page_legends_with(&parsed.spec, Rect::zero(), &|_, _| PLOT_TITLE_BAND);
        let found: Vec<(&str, &str, Rect)> = legends
            .iter()
            .map(|l| (l.path.as_str(), l.plot_path.as_str(), l.rect))
            .collect();
        let (w, h) = (PAGE_LEGEND_WIDTH, PAGE_LEGEND_HEIGHT);
        assert_eq!(
            found,
            vec![
                (
                    "root/hconcat[0]/plot[0]",
                    "root/hconcat[0]",
                    Rect::new(0.0, 0.0, w, h)
                ),
                (
                    "root/hconcat[0]/plot[1]",
                    "root/hconcat[0]",
                    Rect::new(0.0, h, 200.0, 30.0)
                ),
                (
                    "root/hconcat[2]",
                    "root/hconcat[0]",
                    Rect::new(w + 10.0, 0.0, w, h)
                ),
            ]
        );
        let plots = placed_plots(&parsed.spec, Rect::zero());
        assert_eq!(plots[0].rect, Rect::new(0.0, 0.0, w, h + 30.0));
    }

    /// A legend for a plot that holds no mark takes its own box wherever the
    /// two stand: in another concat than its plot, where a `width:` sizes it,
    /// and after its plot in a `vconcat`, where it is given no band under the
    /// plot and keeps the `width:` and `height:` it writes.
    #[test]
    fn a_legend_for_a_plot_of_legends_is_sized_wherever_it_stands() {
        use super::super::{PAGE_LEGEND_HEIGHT, PAGE_LEGEND_WIDTH};
        let (w, h) = (PAGE_LEGEND_WIDTH, PAGE_LEGEND_HEIGHT);
        let boxes = |source: &str| -> Vec<(String, String, Rect)> {
            let parsed = parse_spec(source, Format::Yaml).expect("parse");
            page_legends_with(&parsed.spec, Rect::zero(), &|_, _| PLOT_TITLE_BAND)
                .into_iter()
                .map(|l| (l.path, l.plot_path, l.rect))
                .collect()
        };
        let row = |path: &str, plot: &str, rect: Rect| (path.to_string(), plot.to_string(), rect);

        // The plots in one column and their legends in the next.
        let apart = "hconcat:\n  - vconcat:\n    - plot:\n      - legend: color\n      name: a\n      colorDomain: [0, 100]\n    - plot:\n      - legend: color\n      name: b\n      colorDomain: [0, 10]\n  - vconcat:\n    - legend: color\n      for: a\n    - legend: color\n      for: b\n      width: 300\n";
        assert_eq!(
            boxes(apart),
            vec![
                row(
                    "root/hconcat[0]/vconcat[0]/plot[0]",
                    "root/hconcat[0]/vconcat[0]",
                    Rect::new(0.0, 0.0, w, h)
                ),
                row(
                    "root/hconcat[0]/vconcat[1]/plot[0]",
                    "root/hconcat[0]/vconcat[1]",
                    Rect::new(0.0, h, w, h)
                ),
                row(
                    "root/hconcat[1]/vconcat[0]",
                    "root/hconcat[0]/vconcat[0]",
                    Rect::new(w, 0.0, w, h)
                ),
                row(
                    "root/hconcat[1]/vconcat[1]",
                    "root/hconcat[0]/vconcat[1]",
                    Rect::new(w, h, 300.0, h)
                ),
            ]
        );

        // A colour legend under its plot in one column.
        let under = "vconcat:\n  - plot:\n    - legend: color\n    name: host\n    colorDomain: [0, 100]\n  - legend: color\n    for: host\n    width: 600\n    height: 80\n";
        assert_eq!(
            boxes(under),
            vec![
                row(
                    "root/vconcat[0]/plot[0]",
                    "root/vconcat[0]",
                    Rect::new(0.0, 0.0, w, h)
                ),
                row(
                    "root/vconcat[1]",
                    "root/vconcat[0]",
                    Rect::new(0.0, h, 600.0, 80.0)
                ),
            ]
        );
        let parsed = parse_spec(under, Format::Yaml).expect("parse");
        assert_eq!(below_legends(&parsed.spec, Rect::zero()), Vec::new());
    }

    /// A colour legend under a plot that has a mark keeps the band under it,
    /// as wide as the plot, whatever `width:` and `height:` it writes, and a
    /// legend for it in another concat keeps a standalone legend's box.
    #[test]
    fn a_legend_for_a_plot_with_a_mark_keeps_its_band_and_its_box() {
        use super::super::{BELOW_LEGEND_HEIGHT, DEFAULT_LEGEND_HEIGHT, DEFAULT_LEGEND_WIDTH};
        let parsed = parse_spec(
            "data:\n  t:\n    - { x: 1, y: 2 }\nhconcat:\n  - vconcat:\n    - plot:\n      - { mark: dot, data: { from: t }, x: x, y: y, fill: x }\n      name: p\n      width: 300\n      height: 200\n    - legend: color\n      for: p\n      width: 600\n      height: 80\n  - vconcat:\n    - legend: color\n      for: p\n      width: 600\n",
            Format::Yaml,
        )
        .expect("parse");
        assert_eq!(
            page_legends_with(&parsed.spec, Rect::zero(), &|_, _| PLOT_TITLE_BAND),
            Vec::new()
        );
        let below = below_legends(&parsed.spec, Rect::zero());
        assert_eq!(below.len(), 1);
        assert_eq!(
            below[0].rect,
            Rect::new(0.0, 200.0, 300.0, BELOW_LEGEND_HEIGHT)
        );
        let placed = placed_legends(&parsed.spec, Rect::zero());
        assert_eq!(
            placed[1].rect,
            Rect::new(300.0, 0.0, DEFAULT_LEGEND_WIDTH, DEFAULT_LEGEND_HEIGHT)
        );
    }

    /// A plot with a mark keeps the size it had, its legends are not listed as
    /// standing on the page, and a standalone legend for it keeps its box.
    #[test]
    fn a_plot_with_a_mark_lists_no_page_legend() {
        let parsed = parse_spec(
            "data:\n  t:\n    - { x: 1, y: 2 }\nhconcat:\n  - plot:\n    - { mark: dot, data: { from: t }, x: x, y: y }\n    - legend: opacity\n    name: p\n    width: 300\n    height: 200\n  - legend: symbol\n    for: p\n",
            Format::Yaml,
        )
        .expect("parse");
        assert_eq!(
            page_legends_with(&parsed.spec, Rect::zero(), &|_, _| PLOT_TITLE_BAND),
            Vec::new()
        );
        assert_eq!(
            placed_plots(&parsed.spec, Rect::zero())[0].rect,
            Rect::new(0.0, 0.0, 300.0, 200.0)
        );
        assert_eq!(
            placed_legends(&parsed.spec, Rect::zero())[0].rect,
            Rect::new(300.0, 0.0, 120.0, 24.0)
        );
    }
}
