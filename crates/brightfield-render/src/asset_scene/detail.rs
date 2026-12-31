//! The asset graph drawn smaller than full size: which of three drawings a
//! scale gets, and the two that replace the cards.
//!
//! A card shrunk far enough is a grey box with unreadable words in it, so the
//! graph changes what it draws rather than only how large. See
//! [`GraphDetail::for_scale`] for the scales the drawings change at.

use kurbo::{Affine, Rect, RoundedRect, Stroke};
use peniko::{Color, Fill, Mix};
use vello::Scene;

use std::collections::{BTreeMap, BTreeSet};

use brightfield_protocol::collapse::StageBand;
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, AssetNode, StepId};
use brightfield_protocol::layout::{Layout, Rect as LayoutRect};
use meridian_design::marks::{glyph, StepMark};

use super::{
    draw_step_mark, edge_stroke, ink, motion, picked_part_nodes,
    render_asset_graph_with_marks_and_background, rounded_path, AssetInk, CanvasBackground,
    GraphMarks, STATUS_FAILED,
};
use crate::text::{draw_text, measure_width, TextAnchor, LABEL_SIZE};

/// The smallest scale the full cards are drawn at: a card's name is then set at
/// 8.25 points, and its stage and kind pills at a little over 7.
pub const CARDS_FROM: f32 = 0.75;
/// The smallest scale a node keeps a shape of its own at.
pub const NAMES_FROM: f32 = 0.15;

/// The smallest type, in points on screen, the [`GraphDetail::Names`] and
/// [`GraphDetail::Stages`] drawings set. A name that would need smaller type is
/// left off, and hovering its node says it.
pub const SMALLEST_NAME: f64 = 8.0;

/// The step from one line of a name to the next, in type sizes.
const LINE_HEIGHT: f64 = 1.2;

/// What the graph draws of each node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GraphDetail {
    /// One shape per stage, and none per node.
    Stages,
    /// Each node as its name on a plane tinted by its step's mark.
    Names,
    /// Each node's whole card.
    Cards,
}

impl GraphDetail {
    /// The drawing `scale` gets, `1.0` being full size.
    #[must_use]
    pub fn for_scale(scale: f32) -> Self {
        if scale >= CARDS_FROM {
            Self::Cards
        } else if scale >= NAMES_FROM {
            Self::Names
        } else {
            Self::Stages
        }
    }
}

/// One stage's shape at [`GraphDetail::Stages`]: the box round the nodes the
/// stage draws.
#[derive(Clone, Debug, PartialEq)]
pub struct StageHull {
    /// The stage's name.
    pub label: String,
    /// The box round `nodes`, in layout coordinates.
    pub rect: LayoutRect,
    /// The drawn nodes inside, in the stage's own order.
    pub nodes: Vec<AssetId>,
    /// Every step the stage holds, with the ones that draw no node: a check, or
    /// a step folded into another's drawer.
    pub steps: Vec<StepId>,
}

impl StageHull {
    /// The box's area, by which two that overlap are ordered.
    #[must_use]
    pub fn area(&self) -> f64 {
        self.rect.width * self.rect.height
    }

    /// The mark the stage shows: the worst of its steps. A file or chart no
    /// step makes has no part in it.
    fn mark(&self, marks: &BTreeMap<StepId, StepMark>) -> StepMark {
        worst_mark(&self.steps, marks)
    }
}

/// The hull of each stage band that draws a node in `layout`, in band order.
///
/// `full_to_visible` names the tile a folded node is drawn in, so a stage
/// folded to one tile is that tile's box.
#[must_use]
pub fn stage_hulls(
    layout: &Layout,
    bands: &[StageBand],
    full_to_visible: &BTreeMap<AssetId, AssetId>,
) -> Vec<StageHull> {
    let mut placed: BTreeSet<&AssetId> = BTreeSet::new();
    let mut hulls = Vec::new();
    for band in bands {
        let mut nodes = Vec::new();
        let mut bounds: Option<Rect> = None;
        for id in &band.node_ids {
            let visible = full_to_visible.get(id).unwrap_or(id);
            let Some(rect) = layout.positions.get(visible) else {
                continue;
            };
            if !placed.insert(visible) {
                continue;
            }
            nodes.push(visible.clone());
            let rect = Rect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
            bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
        }
        if let Some(b) = bounds {
            hulls.push(StageHull {
                label: band.stage.display_label().into_owned(),
                rect: LayoutRect {
                    x: b.x0,
                    y: b.y0,
                    width: b.width(),
                    height: b.height(),
                },
                nodes,
                steps: band.step_ids.clone(),
            });
        }
    }
    hulls
}

/// Inputs to [`render_asset_graph_at_scale_with_background`], bundled into a
/// struct so the renderer stays free of long positional parameter lists.
#[derive(Clone, Copy, Debug)]
pub struct ScaledGraphRender<'a> {
    /// Laid-out node rectangles and edge lanes.
    pub layout: &'a Layout,
    /// Displayed asset graph.
    pub graph: &'a AssetGraph,
    /// Per-step status, step marks, picked step, filter matches, and badges.
    pub marks: &'a GraphMarks<'a>,
    /// Stage hulls from [`stage_hulls`], read at [`GraphDetail::Stages`].
    pub hulls: &'a [StageHull],
    /// Graph scale (`1.0` being full size).
    pub scale: f32,
    /// Whether to resolve tokens for dark mode.
    pub dark: bool,
    /// Opaque canvas fill or transparent backdrop for an independent layer behind the graph.
    pub background: CanvasBackground,
}

/// Draw the graph into `scene` at `scale`, in the drawing
/// [`GraphDetail::for_scale`] gives it. One scene unit is one point on screen.
///
/// `hulls` are [`stage_hulls`]' answer for the same `layout`, read at
/// [`GraphDetail::Stages`] alone.
pub fn render_asset_graph_at_scale(
    scene: &mut Scene,
    layout: &Layout,
    graph: &AssetGraph,
    marks: &GraphMarks<'_>,
    hulls: &[StageHull],
    scale: f32,
    dark: bool,
) {
    render_asset_graph_at_scale_with_background(
        scene,
        &ScaledGraphRender {
            layout,
            graph,
            marks,
            hulls,
            scale,
            dark,
            background: CanvasBackground::Opaque,
        },
    );
}

/// Draw the graph into `scene` with explicit scale and [`CanvasBackground`]
/// options.
pub fn render_asset_graph_at_scale_with_background(
    scene: &mut Scene,
    render: &ScaledGraphRender<'_>,
) {
    let ScaledGraphRender {
        layout,
        graph,
        marks,
        hulls,
        scale,
        dark,
        background,
    } = *render;
    let s = f64::from(scale);
    let detail = GraphDetail::for_scale(scale);
    if detail == GraphDetail::Cards {
        let mut full = Scene::new();
        render_asset_graph_with_marks_and_background(
            &mut full, layout, graph, marks, dark, background,
        );
        scene.append(&full, Some(Affine::scale(s)));
        return;
    }
    let palette = AssetInk::for_mode(dark);
    if background == CanvasBackground::Opaque {
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            palette.canvas,
            None,
            &Rect::new(0.0, 0.0, layout.width * s, layout.height * s),
        );
    }
    let in_part = picked_part_nodes(layout, graph, marks.picked_step);
    let emphasis = marks.emphasis();
    // The picked step's lanes go last, over the ones they cross.
    for on_top in [false, true] {
        for route in layout
            .lanes
            .iter()
            .filter(|r| emphasis.is_picked(r) == on_top)
        {
            let points: Vec<(f64, f64)> =
                route.points.iter().map(|(x, y)| (x * s, y * s)).collect();
            let dormant = emphasis.is_dormant(route);
            let (ink, width) = if on_top {
                (palette.pick_edge(), 2.0)
            } else if dormant {
                (palette.skipped, 1.0)
            } else {
                (palette.edge, 1.5)
            };
            scene.stroke(
                &edge_stroke(width, dormant),
                Affine::IDENTITY,
                ink.multiply_alpha(emphasis.edge_fade(route).unwrap_or(1.0)),
                None,
                &rounded_path(&points, layout.flow, motion::EDGE_BEND_RADIUS * s),
            );
        }
    }
    let mut in_a_hull: BTreeSet<&AssetId> = BTreeSet::new();
    if detail == GraphDetail::Stages {
        // The smaller of two that overlap goes on top, where a click finds it.
        let mut largest_first: Vec<&StageHull> = hulls.iter().collect();
        largest_first.sort_by(|a, b| b.area().total_cmp(&a.area()));
        let mut shapes = Vec::new();
        for hull in largest_first {
            in_a_hull.extend(&hull.nodes);
            let holds_pick = hull.nodes.iter().any(|id| in_part.contains(id));
            let shape = Shape {
                rect: scaled(&hull.rect, s),
                name: &hull.label,
                mark: (!hull.steps.is_empty()).then(|| hull.mark(marks.marks)),
                dark,
                in_part: holds_pick,
                is_stage: true,
            };
            // A stage is faded only when each of its nodes is.
            let fades = hull.nodes.iter().map(|id| emphasis.node_fade(id));
            let fade = fades.reduce(|a, b| a.and(b)).flatten();
            shapes.push((fade, shape));
        }
        // The names go over every plane, so one stage does not cover another's.
        for (fade, shape) in &shapes {
            paint(scene, *fade, shape, palette, paint_plane);
        }
        for (fade, shape) in &shapes {
            paint(scene, *fade, shape, palette, paint_name);
        }
    }
    // A node no stage holds keeps its own shape, so none is left out.
    for (id, rect) in &layout.positions {
        let Some(node) = graph.nodes.get(id).filter(|_| !in_a_hull.contains(id)) else {
            continue;
        };
        let shape = Shape {
            rect: scaled(rect, s),
            name: &node.label,
            mark: node_mark(node, marks.marks),
            dark,
            in_part: in_part.contains(id),
            is_stage: false,
        };
        paint(
            scene,
            emphasis.node_fade(id),
            &shape,
            palette,
            |scene, shape, palette| {
                paint_plane(scene, shape, palette);
                paint_name(scene, shape, palette);
            },
        );
    }
}

/// A node or a stage, as the two smaller drawings draw it.
struct Shape<'a> {
    rect: Rect,
    name: &'a str,
    /// The state the plane is tinted with and, where there is room beside the
    /// name, marked with. `None` where no step is behind it.
    mark: Option<StepMark>,
    dark: bool,
    in_part: bool,
    /// Whether the name sits at the top of the box, clear of a smaller stage
    /// drawn over its middle, in place of the centre.
    is_stage: bool,
}

fn scaled(rect: &LayoutRect, s: f64) -> Rect {
    Rect::new(
        rect.x * s,
        rect.y * s,
        (rect.x + rect.width) * s,
        (rect.y + rect.height) * s,
    )
}

/// Run `draw` for `shape`, at the opacity it is faded to.
fn paint(
    scene: &mut Scene,
    fade: Option<f32>,
    shape: &Shape<'_>,
    palette: AssetInk,
    draw: impl Fn(&mut Scene, &Shape<'_>, AssetInk),
) {
    if let Some(alpha) = fade {
        scene.push_layer(
            Fill::NonZero,
            Mix::Normal,
            alpha,
            Affine::IDENTITY,
            &shape.rect.inflate(2.0, 2.0),
        );
    }
    draw(scene, shape, palette);
    if fade.is_some() {
        scene.pop_layer();
    }
}

fn paint_plane(scene: &mut Scene, shape: &Shape<'_>, palette: AssetInk) {
    let r = shape.rect;
    let radius = (r.width().min(r.height()) / 2.0).min(5.0);
    let plane = RoundedRect::from_rect(r, radius);
    let tint = shape.mark.and_then(|mark| tint(mark, shape.dark));
    // A step that is done is the resting state, so it is tinted lightly and has
    // no outline: the path and the steps that need something stand over it.
    let done = shape.mark == Some(StepMark::Ok);
    let share = if done { 0.08 } else { 0.18 };
    let fill = tint.map_or(palette.node_fill, |t| mix(palette.node_fill, t, share));
    scene.fill(Fill::NonZero, Affine::IDENTITY, fill, None, &plane);
    let border = if shape.in_part {
        Some((palette.part_border(), 2.0))
    } else {
        tint.filter(|_| !done).map(|t| (t, 1.0))
    };
    if let Some((ink, width)) = border {
        scene.stroke(&Stroke::new(width), Affine::IDENTITY, ink, None, &plane);
    }
}

/// The room a state mark takes at the start of a name's line.
const MARK_ROOM: f64 = 14.0;

/// Paint the shape's name, with its state's mark before it where the box is
/// wide enough for both, so the tint is not the only thing that says it.
fn paint_name(scene: &mut Scene, shape: &Shape<'_>, palette: AssetInk) {
    let r = shape.rect;
    let marked = shape.mark.and_then(|mark| {
        let set = name_that_fits(shape.name, r.width() - MARK_ROOM, r.height())?;
        Some((mark, set))
    });
    let (mark, (lines, size)) = match marked {
        Some((mark, set)) => (Some(mark), set),
        None => match name_that_fits(shape.name, r.width(), r.height()) {
            Some(set) => (None, set),
            None => return,
        },
    };
    let leading = f64::from(size) * LINE_HEIGHT;
    let centred = r.center().y - leading * (lines.len() - 1) as f64 / 2.0;
    let first = if shape.is_stage {
        centred.min(r.y0 + 4.0 + leading / 2.0)
    } else {
        centred
    };
    let mut cx = r.center().x;
    if let Some(mark) = mark {
        cx += MARK_ROOM / 2.0;
        let longest = lines
            .iter()
            .map(|line| measure_width(line, size))
            .fold(0.0, f64::max);
        let at = cx - longest / 2.0 - MARK_ROOM * 0.6;
        draw_step_mark(scene, at, first, glyph(mark, shape.dark));
    }
    for (at, line) in lines.iter().enumerate() {
        draw_text(
            scene,
            line,
            cx,
            first + leading * at as f64 + f64::from(size) * 0.36,
            size,
            palette.label,
            TextAnchor::Middle,
        );
    }
}

/// `name` set in a `width` by `height` box: its lines and the type size they
/// take, or `None` where it would need type under [`SMALLEST_NAME`] or leaves
/// room for fewer than four letters of a longer name.
///
/// A name too long for every line the box holds is cut in its middle, since
/// names that sit side by side mostly start alike and differ at the end.
fn name_that_fits(name: &str, width: f64, height: f64) -> Option<(Vec<String>, f32)> {
    let size = (height - 3.0).min(f64::from(LABEL_SIZE));
    if size < SMALLEST_NAME {
        return None;
    }
    let most = (((height - 3.0) / (size * LINE_HEIGHT)) as usize).max(1);
    let measured = |c: char| (c, measure_width(c.encode_utf8(&mut [0; 4]), size as f32));
    let whole: Vec<(char, f64)> = name.chars().map(measured).collect();
    let set = |text: &[(char, f64)]| {
        wrap(text, width - 6.0, most, true).or_else(|| wrap(text, width - 6.0, most, false))
    };
    let lines = set(&whole).or_else(|| {
        (4..whole.len()).rev().find_map(|kept| {
            let tail = kept / 2;
            let mut cut = whole[..kept - tail].to_vec();
            cut.push(measured('\u{2026}'));
            cut.extend(&whole[whole.len() - tail..]);
            set(&cut)
        })
    })?;
    Some((lines, size as f32))
}

/// `text`, each letter with its width, broken into at most `most` lines no
/// wider than `room`; `None` where it needs more. `at_joins` breaks a line after
/// the last `_`, `/`, `.`, `-` or space it holds, where it holds one.
fn wrap(text: &[(char, f64)], room: f64, most: usize, at_joins: bool) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if lines.len() == most {
            return None;
        }
        let mut used = 0.0;
        let fits = rest
            .iter()
            .take_while(|(_, w)| {
                used += w;
                used <= room
            })
            .count();
        if fits == 0 {
            return None;
        }
        let join = rest[..fits]
            .iter()
            .rposition(|(c, _)| matches!(c, '_' | '/' | '.' | '-' | ' '));
        let end = match join {
            Some(at) if at_joins && fits < rest.len() => at + 1,
            _ => fits,
        };
        lines.push(rest[..end].iter().map(|(c, _)| c).collect());
        rest = &rest[end..];
    }
    Some(lines)
}

fn mix(base: Color, over: Color, share: f32) -> Color {
    let [br, bg, bb, ba] = base.components;
    let [or, og, ob, _] = over.components;
    let m = |b: f32, o: f32| b + (o - b) * share;
    Color::new([m(br, or), m(bg, og), m(bb, ob), ba])
}

/// The ink a plane showing `mark` is tinted with, or `None` for a step that has
/// not run. It is the mark's own ink, but for a failure, which takes the one
/// status red in both themes, as a failed step's chevron does.
fn tint(mark: StepMark, dark: bool) -> Option<Color> {
    match mark {
        StepMark::NotRun => None,
        StepMark::Failed => Some(STATUS_FAILED),
        ran => Some(ink(glyph(ran, dark).ink)),
    }
}

/// The mark of the step behind `node`, or the worst of the steps folded into
/// it, or `None` where no step is. A source takes the mark of the step that
/// fetches it, though its full card draws none: here the plane is all there is
/// to say how the fetch went.
fn node_mark(node: &AssetNode, marks: &BTreeMap<StepId, StepMark>) -> Option<StepMark> {
    let mut steps = node.tile_steps.iter().chain(&node.step).peekable();
    steps.peek()?;
    Some(worst_mark(steps, marks))
}

/// The mark `node`'s full card shows, which is [`node_mark`]'s for any node but
/// a source.
pub(super) fn shown_mark(node: &AssetNode, marks: &BTreeMap<StepId, StepMark>) -> Option<StepMark> {
    node_mark(node, marks).filter(|_| node.kind != AssetKind::Source)
}

/// The mark `steps` show together, ranked as the spine ranks a folded header: a
/// failure over a step still running, that over a stale one, that over one that
/// has not run, and success only when nothing is outstanding. A step with no
/// mark has not run.
fn worst_mark<'a>(
    steps: impl IntoIterator<Item = &'a StepId>,
    marks: &BTreeMap<StepId, StepMark>,
) -> StepMark {
    let rank = |m: &StepMark| match m {
        StepMark::Failed => 4,
        StepMark::Running => 3,
        StepMark::Stale => 2,
        StepMark::NotRun => 1,
        StepMark::Ok => 0,
    };
    steps
        .into_iter()
        .map(|step| marks.get(step).copied().unwrap_or(StepMark::NotRun))
        .max_by_key(rank)
        .unwrap_or(StepMark::NotRun)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_drawing_starts_at_its_own_scale() {
        for (scale, detail) in [
            (1.0, GraphDetail::Cards),
            (0.75, GraphDetail::Cards),
            (0.749, GraphDetail::Names),
            (0.15, GraphDetail::Names),
            (0.149, GraphDetail::Stages),
        ] {
            assert_eq!(GraphDetail::for_scale(scale), detail, "at {scale}");
        }
    }

    #[test]
    fn a_name_is_cut_before_its_type_goes_under_the_floor() {
        let long = "crosswalk_edges_resolved";
        let (cut, size) = name_that_fits(long, 60.0, 12.0).expect("room for some of it");
        assert_eq!(cut.len(), 1, "a low box holds one line");
        assert!(cut[0].contains('\u{2026}') && cut[0].starts_with("cros"));
        assert!(f64::from(size) >= SMALLEST_NAME);
        assert_eq!(name_that_fits(long, 200.0, SMALLEST_NAME), None, "too low");
        assert_eq!(name_that_fits(long, 20.0, 12.0), None, "too narrow");
    }

    #[test]
    fn a_long_name_takes_a_second_line_before_it_is_cut() {
        let lines = |name| name_that_fits(name, 80.0, 40.0).expect("room").0;
        assert_eq!(lines("edgar"), ["edgar"]);
        assert_eq!(lines("crosswalk_edges"), ["crosswalk_", "edges"]);
        // Both are cut, and their endings still tell them apart.
        let (a, b) = (
            lines("build/registrations_from_filings_2023.parquet"),
            lines("build/registrations_from_filings_2024.parquet.zip"),
        );
        assert!(a.concat().contains('\u{2026}') && b.concat().contains('\u{2026}'));
        assert_ne!(a, b);
        for line in a.iter().chain(&b) {
            assert!(measure_width(line, LABEL_SIZE) <= 74.0, "{line}");
        }
    }

    #[test]
    fn a_group_reads_as_succeeded_only_when_nothing_is_outstanding() {
        use StepMark::{Failed, NotRun, Ok, Running, Stale};
        for (steps, shown) in [
            (vec![Ok, Ok], Ok),
            (vec![Ok, NotRun], NotRun),
            (vec![Ok, NotRun, Stale], Stale),
            (vec![Ok, Running, Stale], Running),
            (vec![Running, Failed, Ok], Failed),
            (vec![], NotRun),
        ] {
            let marks: BTreeMap<StepId, StepMark> = steps
                .iter()
                .enumerate()
                .map(|(at, mark)| (format!("s{at}"), *mark))
                .collect();
            assert_eq!(worst_mark(marks.keys(), &marks), shown, "{steps:?}");
        }
        assert_eq!(
            worst_mark(&["unknown".to_string()], &BTreeMap::new()),
            NotRun
        );
    }

    /// The run's own status says a step skipped as current was skipped, and a
    /// step edited since its run succeeded. The two smaller drawings go by the
    /// mark, as the full card does.
    #[test]
    fn the_smaller_drawings_are_tinted_by_the_mark_not_the_runs_status() {
        use brightfield_protocol::contract_graph::SeamStatus;
        let step = "load".to_string();
        let node = AssetNode {
            id: "orders".to_string(),
            kind: AssetKind::Table,
            label: "orders".to_string(),
            step: Some(step.clone()),
            family_count: None,
            issue: None,
            stage: None,
            group: None,
            kinds: Vec::new(),
            plumbing_drawer: None,
            tile_steps: Vec::new(),
            tile_group_count: None,
        };
        let graph = AssetGraph {
            protocol: "demo".to_string(),
            nodes: [(node.id.clone(), node)].into(),
            seams: BTreeMap::new(),
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let rect = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 60.0,
        };
        let layout = Layout {
            width: 200.0,
            height: 60.0,
            positions: [("orders".to_string(), rect.clone())].into(),
            lanes: Vec::new(),
            flow: brightfield_protocol::layout::Flow::Horizontal,
            view_chips: BTreeMap::new(),
            drawer_rects: BTreeMap::new(),
        };
        let hull = StageHull {
            label: "Acquire".to_string(),
            rect,
            nodes: vec!["orders".to_string()],
            steps: vec![step.clone()],
        };
        let drawn = |scale: f32, status: SeamStatus, mark: StepMark| {
            let mut scene = Scene::new();
            render_asset_graph_at_scale(
                &mut scene,
                &layout,
                &graph,
                &GraphMarks {
                    status: &[(step.clone(), status)].into(),
                    marks: &[(step.clone(), mark)].into(),
                    showing: None,
                    picked_step: None,
                    filter_matches: None,
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                std::slice::from_ref(&hull),
                scale,
                false,
            );
            scene.encoding().draw_data.clone()
        };
        for scale in [0.5, 0.1] {
            let ran = drawn(scale, SeamStatus::Ok, StepMark::Ok);
            let unrun = drawn(scale, SeamStatus::NotRun, StepMark::NotRun);
            assert_ne!(ran, unrun, "at {scale}");
            let current = drawn(scale, SeamStatus::Skipped, StepMark::Ok);
            assert_eq!(current, ran, "skipped as current, at {scale}");
            let edited = drawn(scale, SeamStatus::Ok, StepMark::Stale);
            assert!(edited != ran && edited != unrun, "edited, at {scale}");
        }
    }

    /// A step that draws no node still counts in its stage, and a node no step
    /// makes does not.
    #[test]
    fn a_stage_reads_as_its_steps_ran_not_as_its_nodes_did() {
        use StepMark::{Failed, Ok};
        let rect = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let layout = Layout {
            width: 10.0,
            height: 10.0,
            positions: ["orders.csv", "orders"]
                .map(|id| (id.to_string(), rect.clone()))
                .into(),
            lanes: Vec::new(),
            flow: brightfield_protocol::layout::Flow::Horizontal,
            view_chips: BTreeMap::new(),
            drawer_rects: BTreeMap::new(),
        };
        let band = StageBand {
            id: "stage.demo.acquire.0".to_string(),
            stage: brightfield_protocol::stage::ResolvedStage::Acquire,
            ordinal: 0,
            step_ids: vec!["load".to_string(), "check_rows".to_string()],
            node_ids: vec!["orders.csv".to_string(), "orders".to_string()],
            groups: Vec::new(),
        };
        let hulls = stage_hulls(&layout, &[band], &BTreeMap::new());
        let read = |check| {
            let ran = [("load".to_string(), Ok), ("check_rows".to_string(), check)];
            hulls[0].mark(&ran.into())
        };
        assert_eq!(read(Ok), Ok, "the file no step makes was counted");
        assert_eq!(read(Failed), Failed, "the check with no node was not");
    }
}
