//! Asset-graph scene builder — draws a `brightfield-protocol`
//! layout into a vello scene.
//!
//! The protocol DAG twin of `scene.rs`: same idiom (Meridian ink via the
//! `ink` boundary, labels through the `text` module, plain kurbo shapes),
//! but the input is an [`AssetGraph`] + [`Layout`] instead of data batches.
//! Cards are flat planes with no outline. Node treatments per kind: SOURCE
//! pill, FILE document silhouette, TABLE card, INTERNAL muted card, DATASET
//! inner ring, family tile with an `xN` count, opaque chip with a dashed
//! outline, report card with a left binding bar; any node carrying an issue
//! takes an amber badge. Steps render as seam chevrons on their edges; a
//! validation gate is a shield glyph beside the guarded edge, never a node.
//! Edges route along the layout's dummy-node lanes with rounded corners.
//!
//! Every colour is resolved for the caller's mode through [`AssetInk`], which
//! reads the same [`mod@meridian_design::semantic`] layer the workbench chrome
//! reads. No colour here is resolved without asking the mode first — the
//! light scales still appear, but only as the light branch of that question,
//! never as a value settled before it is asked.

use kurbo::{Affine, BezPath, Circle, Rect, RoundedRect, Stroke};
use peniko::{Color, Fill, Mix};
use vello::Scene;

use std::collections::{BTreeMap, BTreeSet};

use brightfield_protocol::contract_graph::SeamStatus;
use brightfield_protocol::cte_measure::CteMeasurement;
use brightfield_protocol::filter::FilterMatches;
use brightfield_protocol::graph::{AssetGraph, AssetId, AssetKind, AssetNode, StepId};
use brightfield_protocol::layout::{
    card_lead_width, family_pill_and_label_rects, family_warning_rect, is_open_card, pill_width,
    tile_summary, EdgeRoute, Flow, Layout, ViewChip, CARD_META_GAP, CARD_META_HEIGHT, CARD_PAD_X,
    CARD_PAD_Y, CARD_ROW_GAP, CARD_TITLE_HEIGHT, DRAWER_STRIP_HEIGHT, MAX_VISIBLE_KIND_PILLS,
    PILL_GAP, PILL_HEIGHT, TILE_STACK_OFFSET,
};
use brightfield_protocol::path::GraphPath;
use brightfield_protocol::stage::KindBadge;
use meridian_design::marks::{MarkShape, StepMark};

use crate::ink::ink;
use crate::text::{draw_text, TextAnchor, LABEL_SIZE};

pub mod detail;
pub mod motion;

/// Whether the asset-graph Vello scene paints an opaque canvas backdrop or
/// leaves open space transparent so a background layer (such as the optional
/// ambient vector field) can sit behind the cached node texture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CanvasBackground {
    /// Fill the canvas rectangle with [`AssetInk::canvas`].
    #[default]
    Opaque,
    /// Omit the canvas rectangle so open space stays transparent.
    Transparent,
}

/// Every colour this module paints, resolved for one mode.
///
/// The scene used to hold thirteen `const Color`s read straight off
/// `chrome::INK_LIGHT` and the `*_LIGHT` scales, which is why the DAG raster
/// stayed a white sheet inside a dark window: nothing in this file could see
/// the mode. This struct is the same list, resolved through
/// [`meridian_design::semantic()`] the way `brightfield_workbench::chrome` does
/// — the panel's chrome and the raster inside it now ask the same layer the
/// same question, so they cannot drift.
///
/// **Colour marks state only**: a step that ran, changed since it ran, is
/// running or failed, and a warning, each with a shape of its own as well. What
/// kind of thing a node is, how many it stands for and where its controls are
/// take warm greys. The one blue is the reader's own choice.
///
/// Where a slot names the thing being painted, the semantic layer is used and
/// the field says which slot. The rest take the mode's raw gray scale — the
/// crate docs sanction exactly that ("drop to a raw scale only when the thing
/// being coloured genuinely has no semantic name yet"), and each says why at
/// the field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AssetInk {
    /// Canvas behind the graph — the sheet the pane stands on, so the graph has
    /// no ground of its own to see.
    pub canvas: Color,
    /// Node card fill, a step off [`Self::canvas`] and the card's whole edge:
    /// a card takes no outline. Gray step 2 in light and step 3 in dark, the
    /// first step of each that reads against the sheet.
    pub node_fill: Color,
    /// Quiet rule inside a card (a dashboard's head, a document's fold, a
    /// drawer's divider) and the dashed outline of a statement that could not
    /// be read. Gray step 5 (index 4), **below** the semantic border band.
    pub node_border: Color,
    /// The stronger rule inside a card: a report's spine, and the ring that
    /// says a dataset is what the Protocol publishes. The secondary ink.
    pub rule: Color,
    /// Edge ink — the secondary ink, because the path from source to answer is
    /// what the graph is read for.
    pub edge: Color,
    /// The one accent, for what the reader has chosen — the focus border,
    /// exactly as `chrome::tone_colour` resolves `Tone::Accent`.
    pub accent: Color,
    /// Issue badge on any node carrying an issue (and warning pills): the
    /// Warning role's resting solid.
    /// Amber step 9 is byte-identical in both scales, so like
    /// [`Self::badge_glyph`] this one does not move with the mode: a bright
    /// solid is a paint, not a plane.
    pub issue: Color,
    /// Glyph drawn on the amber issue badge — the Warning role's own
    /// foreground, which is dark ink rather than the near-white every other
    /// role takes. The design crate says so twice, and means it: near-white on
    /// amber step 9 measures 2.47:1, dark ink on it 6.45:1. Like
    /// [`Self::issue`] it does not move with the mode, because a bright solid
    /// and the ink chosen to sit on it are both paints rather than planes.
    pub badge_glyph: Color,
    /// The plane under a card's face: the back card of a stack and a closed
    /// drawer's strip. One gray step past [`Self::node_fill`] in light and one
    /// before it in dark, so it recedes in both.
    pub under_fill: Color,
    /// Fill of the kind and column-count chips on a card, and of the card of a
    /// statement that could not be read: one gray step past
    /// [`Self::node_fill`] in both modes.
    pub chip_fill: Color,
    /// Primary label ink.
    pub label: Color,
    /// Muted label ink (internal/chip labels) — `text.placeholder`, which is
    /// the same step as chrome's `ink_muted` this replaces.
    pub muted_label: Color,
    /// Skipped-seam tint, and the ink of an edge no data came along. Gray step
    /// 9 (index 8): quieter than [`Self::edge`], and still a line to follow.
    pub skipped: Color,
    /// The hairline round a **view chip** the canvas is not showing —
    /// `borders.subtle`, the default hairline, because an unfilled chip is a
    /// way to somewhere else rather than a control that must be found.
    pub chip_border: Color,
    /// The plane behind the view chip the canvas **is** showing —
    /// `tabs.active_background`, which is the slot the design system already
    /// uses for "this is the one you are on" in a set of peers. The chip row
    /// in a node's foot is that set.
    pub chip_active_fill: Color,
    /// The hairline round the showing chip — `borders.default_`, one step up
    /// from [`Self::chip_border`], so the filled chip has an edge as well as a
    /// plane and does not read as a bare wash.
    pub chip_active_border: Color,
    /// The word on a chip the canvas is not showing — `tabs.foreground`.
    pub chip_label: Color,
    /// The word on the showing chip — `tabs.active_foreground`.
    pub chip_active_label: Color,
    /// Neutral stage word ink resolved from `meridian_design::semantic(dark).stages.custom`.
    /// Colour in Brightfield means only what kind of column something is;
    /// stages are told apart by word and symbol, so each stage shares this one
    /// contrast-gated warm grey.
    pub stage_foreground: Color,
    /// Idle flow-direction dot ink on resting edges: chrome token
    /// (`text.muted`, Radix warm grey step 10), never from the series palette.
    pub flow_dot: Color,
    /// Optional ambient vector field stroke ink behind the Protocol canvas:
    /// chrome focus token (`borders.focus`), drawn at low opacity.
    pub ambient_field: Color,
}

/// Opacity applied to non-matching nodes and incident edges during active filtering.
pub const FILTER_DIM_ALPHA: f32 = 0.22;

/// Opacity of a node or edge that is not on the chosen step's path. Higher than
/// [`FILTER_DIM_ALPHA`]: a filter asks for the rest to go, and a choice only
/// asks which way the path runs, so the rest stays readable.
pub const PATH_DIM_ALPHA: f32 = 0.38;

/// The width an edge is drawn at.
const EDGE_WIDTH: f64 = 1.75;
/// The width an edge of the chosen step is drawn at.
const PICKED_EDGE_WIDTH: f64 = 2.0;

/// Execution-status tints for a seam — the reserved Meridian status inks,
/// **fixed across modes by definition** (`viz::STATUS`: "reserved, never
/// reused as series, fixed across modes"), so they are the one part of this
/// palette that does not take a mode. `NotRun` keeps the quiet edge ink so an
/// unrun seam is never green.
const STATUS_OK: Color = ink(meridian_design::viz::STATUS.good);
const STATUS_RUNNING: Color = ink(meridian_design::viz::STATUS.warning);
const STATUS_FAILED: Color = ink(meridian_design::viz::STATUS.critical);

impl AssetInk {
    /// Resolve the palette for a mode — `dark` is the same flag
    /// [`meridian_design::semantic()`] takes, and callers pass `mode.is_dark()`.
    #[must_use]
    pub fn for_mode(dark: bool) -> Self {
        let sem = meridian_design::semantic(dark);
        let gray = if dark {
            meridian_design::scales::GRAY_DARK
        } else {
            meridian_design::scales::GRAY_LIGHT
        };
        Self {
            canvas: ink(sem.surfaces.raised),
            node_fill: ink(gray[if dark { 2 } else { 1 }]),
            node_border: ink(gray[4]),
            rule: ink(sem.text.secondary),
            edge: ink(sem.text.secondary),
            accent: ink(sem.borders.focus),
            issue: ink(sem.role(meridian_design::Role::Warning).background.base),
            badge_glyph: ink(sem.role(meridian_design::Role::Warning).foreground.base),
            under_fill: ink(gray[if dark { 1 } else { 2 }]),
            chip_fill: ink(gray[if dark { 3 } else { 2 }]),
            label: ink(sem.text.primary),
            muted_label: ink(sem.text.placeholder),
            skipped: ink(gray[8]),
            chip_border: ink(sem.borders.subtle),
            chip_active_fill: ink(sem.tabs.active_background),
            chip_active_border: ink(sem.borders.default_),
            chip_label: ink(sem.tabs.foreground),
            chip_active_label: ink(sem.tabs.active_foreground),
            stage_foreground: ink(sem.stages.custom.foreground),
            flow_dot: ink(sem.text.muted),
            ambient_field: ink(sem.borders.focus),
        }
    }

    /// The ink a seam chevron takes for its step's state: the ink of the mark
    /// on the card it leads to, so an edited step's chevron and card agree.
    /// `NotRun` falls back to the edge's own ink, so unmeasured never reads
    /// green, and a step with no mark goes by the run's own status.
    fn seam(self, status: SeamStatus, mark: Option<StepMark>, dark: bool) -> Color {
        match (mark, status) {
            (Some(StepMark::Failed), _) | (None, SeamStatus::Failed) => STATUS_FAILED,
            (Some(StepMark::NotRun) | None, SeamStatus::Skipped) => self.skipped,
            (Some(StepMark::NotRun), _) | (None, SeamStatus::NotRun) => self.edge,
            (Some(mark), _) => ink(meridian_design::marks::glyph(mark, dark).ink),
            (None, SeamStatus::Ok) => STATUS_OK,
            (None, SeamStatus::Running) => STATUS_RUNNING,
        }
    }

    /// Border ink for a node belonging to the picked step's part (`borders.focus`).
    #[must_use]
    pub fn part_border(self) -> Color {
        self.accent
    }

    /// Surface fill for a node belonging to the picked step's part: `base`
    /// mixed 10% toward `self.accent`, preserving `base`'s alpha.
    #[must_use]
    pub fn part_plane(self, base: Color) -> Color {
        const PART_PLANE_MIX: f32 = 0.10;
        let [br, bg, bb, ba] = base.components;
        let [ar, ag, ab, _] = self.accent.components;
        let mix = |b: f32, a: f32| b + (a - b) * PART_PLANE_MIX;
        Color::new([mix(br, ar), mix(bg, ag), mix(bb, ab), ba])
    }

    /// Stroke and chevron ink for an edge belonging to the picked step (`borders.focus`).
    #[must_use]
    pub fn pick_edge(self) -> Color {
        self.accent
    }
}

/// Per-step status, node marks, active view chip, picked step, filter matches,
/// and optional node metadata supplied to [`render_asset_graph_with_marks`].
#[derive(Clone, Copy, Debug)]
pub struct GraphMarks<'a> {
    /// Execution status per step id, used to tint unpicked seam chevrons.
    pub status: &'a BTreeMap<StepId, SeamStatus>,
    /// Step marks per step id, drawn inside step-produced nodes.
    pub marks: &'a BTreeMap<StepId, StepMark>,
    /// Node id and label of the view chip the canvas is currently showing.
    pub showing: Option<(&'a AssetId, &'a str)>,
    /// Step whose lanes and participating nodes are highlighted in a second
    /// edge pass without changing layout coordinates.
    pub picked_step: Option<&'a StepId>,
    /// Optional active filter projection used to dim non-matching nodes and
    /// incident edges in place and display hidden match counts on tiles.
    pub filter_matches: Option<&'a FilterMatches>,
    /// Optional row counts keyed by asset id, printed in open-card metadata rows.
    pub row_counts: Option<&'a BTreeMap<AssetId, u64>>,
    /// Optional read-only DuckDB CTE measurements (`DESCRIBE` schema and
    /// `EXPLAIN` estimated row counts) keyed by CTE node id. Kept separate from
    /// [`Self::row_counts`] so estimates stay distinct from exact counts
    /// (`cte_card_draws_estimated_row_count_and_schema_chip_on_separate_rows`).
    pub cte_measurements: Option<&'a BTreeMap<AssetId, CteMeasurement>>,
    /// Optional amber warning badge labels keyed by asset id.
    pub warning_badges: Option<&'a BTreeMap<AssetId, String>>,
    /// The path of what the reader has chosen, whose rest is faded, and the
    /// edges no data came along, which are dashed.
    pub path: Option<&'a GraphPath>,
}

impl<'a> GraphMarks<'a> {
    /// What stands out of the graph and what is faded in it.
    #[must_use]
    pub fn emphasis(&self) -> Emphasis<'a> {
        Emphasis {
            picked_step: self.picked_step,
            filter_matches: self.filter_matches,
            path: self.path,
        }
    }
}

/// What stands out of the graph and what is faded in it, answered once for the
/// three drawings and the flow dots over them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Emphasis<'a> {
    /// See [`GraphMarks::picked_step`].
    pub picked_step: Option<&'a StepId>,
    /// See [`GraphMarks::filter_matches`].
    pub filter_matches: Option<&'a FilterMatches>,
    /// See [`GraphMarks::path`].
    pub path: Option<&'a GraphPath>,
}

impl Emphasis<'_> {
    /// Whether the chosen step runs along `route`.
    #[must_use]
    pub fn is_picked(&self, route: &EdgeRoute) -> bool {
        self.picked_step
            .is_some_and(|step| route.vias.iter().any(|s| s == step))
    }

    /// Whether no data came along `route` in the last run.
    #[must_use]
    pub fn is_dormant(&self, route: &EdgeRoute) -> bool {
        self.path.is_some_and(|p| p.is_dormant(&route.vias))
    }

    /// The opacity a node is faded to, or `None` for one drawn in full. An
    /// active filter decides alone, so a match is never faded for being off a
    /// path the reader chose before filtering.
    #[must_use]
    pub fn node_fade(&self, id: &AssetId) -> Option<f32> {
        match self.filter_matches.filter(|m| m.active) {
            Some(m) => (!m.visible_matches.contains(id)).then_some(FILTER_DIM_ALPHA),
            None => self
                .path
                .is_some_and(|p| p.leaves_out_node(id))
                .then_some(PATH_DIM_ALPHA),
        }
    }

    /// The opacity an edge is faded to, by the same rule as
    /// [`Self::node_fade`].
    #[must_use]
    pub fn edge_fade(&self, route: &EdgeRoute) -> Option<f32> {
        match self.filter_matches.filter(|m| m.active) {
            Some(m) => m
                .is_edge_dimmed(&route.from, &route.to, &route.vias, route.shield)
                .then_some(FILTER_DIM_ALPHA),
            None => self
                .path
                .is_some_and(|p| p.leaves_out_edge(&route.from, &route.to))
                .then_some(PATH_DIM_ALPHA),
        }
    }
}

struct NodeVisual<'a> {
    chips: &'a [ViewChip],
    showing: Option<&'a str>,
    mark: Option<meridian_design::marks::MarkGlyph>,
    in_part: bool,
    drawer_rect: Option<&'a brightfield_protocol::layout::Rect>,
    row_count: Option<u64>,
    cte_measurement: Option<&'a CteMeasurement>,
    warning_badge: Option<&'a str>,
    hidden_matches: usize,
}
/// Vertical offset from a card's centre to the label baseline (the
/// `WIDGET_BASELINE_NUDGE` convention from `scene.rs`).
const BASELINE_NUDGE: f64 = 4.0;
/// Type size for compact stage pills, kind pills, metadata, and drawer footers.
const PILL_TEXT_SIZE: f32 = 9.5;
/// Baseline nudge inside a compact pill or metadata line at [`PILL_TEXT_SIZE`].
const PILL_BASELINE_NUDGE: f64 = 3.2;
/// Char budget per pixel of card width — matches the layout crate's
/// char-count width heuristic (~7px per char at 11px Inter).
const PX_PER_CHAR: f64 = 7.0;
/// Char budget per pixel of compact pill or metadata text at [`PILL_TEXT_SIZE`].
const PILL_PX_PER_CHAR: f64 = 6.0;

/// Fit `label` into `width` pixels at `px_per_char`, truncating with an ellipsis.
fn fit_text(label: &str, width: f64, px_per_char: f64) -> String {
    let budget = ((width - 12.0) / px_per_char).max(1.0) as usize;
    if label.chars().count() <= budget {
        return label.to_string();
    }
    let mut out: String = label.chars().take(budget.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// Fit `label` into `width` pixels, truncating with an ellipsis.
fn fit_label(label: &str, width: f64) -> String {
    fit_text(label, width, PX_PER_CHAR)
}

fn format_row_count(rows: u64) -> String {
    let digits = rows.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(ch);
    }
    if rows == 1 {
        format!("{formatted} row")
    } else {
        format!("{formatted} rows")
    }
}

#[derive(Clone, Copy)]
struct PillStyle {
    fill: Color,
    border: Option<Color>,
    fg: Color,
    radius: f64,
}

fn draw_pill(scene: &mut Scene, (x, y, width): (f64, f64, f64), text: &str, style: PillStyle) {
    let box_ = RoundedRect::new(x, y, x + width, y + PILL_HEIGHT, style.radius);
    scene.fill(Fill::NonZero, Affine::IDENTITY, style.fill, None, &box_);
    if let Some(border_colour) = style.border {
        scene.stroke(
            &Stroke::new(1.0),
            Affine::IDENTITY,
            border_colour,
            None,
            &box_,
        );
    }
    let fitted = fit_text(text, width, PILL_PX_PER_CHAR);
    draw_text(
        scene,
        &fitted,
        x + width / 2.0,
        y + PILL_HEIGHT / 2.0 + PILL_BASELINE_NUDGE,
        PILL_TEXT_SIZE,
        style.fg,
        TextAnchor::Middle,
    );
}

fn draw_disclosure_triangle(scene: &mut Scene, cx: f64, cy: f64, colour: Color) {
    let mut tri = BezPath::new();
    tri.move_to((cx - 2.0, cy - 3.0));
    tri.line_to((cx + 2.5, cy));
    tri.line_to((cx - 2.0, cy + 3.0));
    tri.close_path();
    scene.fill(Fill::NonZero, Affine::IDENTITY, colour, None, &tri);
}

fn draw_issue_badge(scene: &mut Scene, cx: f64, cy: f64, palette: AssetInk) {
    let badge = Circle::new((cx, cy), 5.0);
    scene.fill(Fill::NonZero, Affine::IDENTITY, palette.issue, None, &badge);
    draw_text(
        scene,
        "!",
        cx,
        cy + 3.5,
        9.0,
        palette.badge_glyph,
        TextAnchor::Middle,
    );
}

fn trimmed_warning_badge(warning_badge: Option<&str>) -> Option<&str> {
    warning_badge.map(str::trim).filter(|s| !s.is_empty())
}

struct PillRow<'a> {
    start_x: f64,
    max_x: f64,
    y: f64,
    kinds: &'a [KindBadge],
    schema_chip: Option<&'a str>,
    warning_badge: Option<&'a str>,
}

fn draw_kind_and_warning_pills(scene: &mut Scene, row: PillRow<'_>, palette: AssetInk) {
    let available = (row.max_x - row.start_x).max(0.0);
    let schema_label = row.schema_chip.map(str::trim).filter(|s| !s.is_empty());
    let warning_layout = trimmed_warning_badge(row.warning_badge).map(|label| {
        let max_warn = if row.kinds.is_empty() && schema_label.is_none() {
            available
        } else {
            (available * 0.55).max(36.0).min(available)
        };
        let w = pill_width(label).min(max_warn);
        (label, w)
    });
    let right_limit_x = warning_layout.map_or(row.max_x, |(_, warn_w)| {
        (row.max_x - warn_w - PILL_GAP).max(row.start_x)
    });
    let schema_w = schema_label.map(pill_width);
    let kind_limit_x = match schema_w {
        Some(sw) => (right_limit_x - sw - PILL_GAP).max(row.start_x),
        None => right_limit_x,
    };
    let chip_style = PillStyle {
        fill: palette.chip_fill,
        border: Some(palette.chip_border),
        fg: palette.chip_label,
        radius: f64::from(meridian_design::radius::CHIP),
    };
    let (drawn, overflow) = plan_kind_pills(row.kinds, row.start_x, kind_limit_x);
    let mut cursor_x = row.start_x;
    for kind in &row.kinds[..drawn] {
        let label = kind.label();
        let w = pill_width(label);
        draw_pill(scene, (cursor_x, row.y, w), label, chip_style);
        cursor_x += w + PILL_GAP;
    }
    if overflow > 0 {
        let label = format!("+{overflow}");
        let w = pill_width(&label);
        if cursor_x + w <= kind_limit_x + 0.5 {
            draw_pill(scene, (cursor_x, row.y, w), &label, chip_style);
            cursor_x += w + PILL_GAP;
        }
    }
    if let (Some(label), Some(sw)) = (schema_label, schema_w) {
        let room = (right_limit_x - cursor_x).max(0.0);
        if room >= 24.0 {
            let w = sw.min(room);
            draw_pill(scene, (cursor_x, row.y, w), label, chip_style);
        }
    }
    if let Some((label, warn_w)) = warning_layout {
        let warn_x = row.max_x - warn_w;
        draw_pill(
            scene,
            (warn_x, row.y, warn_w),
            label,
            PillStyle {
                fill: palette.issue,
                border: None,
                fg: palette.badge_glyph,
                radius: PILL_HEIGHT / 2.0,
            },
        );
    }
}

/// Compute how many leading kind pills fit inside `[start_x, kind_limit_x]`
/// (capped at [`MAX_VISIBLE_KIND_PILLS`]) and the exact overflow count of kinds
/// left undrawn, reserving room for the trailing `+N` pill whenever any kind
/// will be omitted.
fn plan_kind_pills(kinds: &[KindBadge], start_x: f64, kind_limit_x: f64) -> (usize, usize) {
    let max_visible = kinds.len().min(MAX_VISIBLE_KIND_PILLS);
    let mut cursor_x = start_x;
    let mut drawn = 0usize;
    for (idx, kind) in kinds[..max_visible].iter().enumerate() {
        let w = pill_width(kind.label());
        let remaining_after = kinds.len().saturating_sub(idx + 1);
        let reserved = if remaining_after == 0 {
            0.0
        } else {
            let overflow_w = PILL_GAP + pill_width(&format!("+{remaining_after}"));
            if kinds.len() <= MAX_VISIBLE_KIND_PILLS {
                let tail_w: f64 = kinds[idx + 1..]
                    .iter()
                    .map(|k| PILL_GAP + pill_width(k.label()))
                    .sum();
                tail_w.min(overflow_w)
            } else {
                overflow_w
            }
        };
        if cursor_x + w + reserved > kind_limit_x + 0.5 {
            break;
        }
        cursor_x += w + PILL_GAP;
        drawn += 1;
    }
    (drawn, kinds.len().saturating_sub(drawn))
}

fn draw_drawer_footer(
    scene: &mut Scene,
    rect: &brightfield_protocol::layout::Rect,
    label: &str,
    in_part: bool,
    palette: AssetInk,
) {
    let strip = Rect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
    let fill = if in_part {
        palette.part_plane(palette.under_fill)
    } else {
        palette.under_fill
    };
    scene.fill(Fill::NonZero, Affine::IDENTITY, fill, None, &strip);
    let mut divider = BezPath::new();
    divider.move_to((rect.x, rect.y));
    divider.line_to((rect.x + rect.width, rect.y));
    scene.stroke(
        &Stroke::new(1.0),
        Affine::IDENTITY,
        palette.node_border,
        None,
        &divider,
    );
    let cy = rect.y + rect.height / 2.0;
    let baseline = cy + PILL_BASELINE_NUDGE;
    let pad_x = CARD_PAD_X - 1.0;
    draw_disclosure_triangle(scene, rect.x + pad_x + 2.5, cy, palette.muted_label);
    let expand_w = pill_width("Expand") - CARD_PAD_X;
    let label_max_w = (rect.width - 2.0 * pad_x - 14.0 - expand_w).max(16.0);
    let fitted = fit_text(label, label_max_w + 12.0, PILL_PX_PER_CHAR);
    draw_text(
        scene,
        &fitted,
        rect.x + pad_x + 10.0,
        baseline,
        PILL_TEXT_SIZE,
        palette.muted_label,
        TextAnchor::Start,
    );
    draw_text(
        scene,
        "Expand",
        rect.x + rect.width - pad_x,
        baseline,
        PILL_TEXT_SIZE,
        palette.chip_label,
        TextAnchor::End,
    );
}

fn edge_clip_rect(route: &EdgeRoute) -> Option<Rect> {
    let &(x0, y0) = route.points.first()?;
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (x0, x0, y0, y0);
    for &(x, y) in &route.points[1..] {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    const PAD: f64 = 24.0;
    Some(Rect::new(
        min_x - PAD,
        min_y - PAD,
        max_x + PAD,
        max_y + PAD,
    ))
}

fn node_clip_rect(rect: &brightfield_protocol::layout::Rect) -> Rect {
    const PAD: f64 = 8.0;
    Rect::new(
        rect.x - PAD,
        rect.y - PAD,
        rect.x + rect.width + PAD,
        rect.y + rect.height + PAD,
    )
}

/// The line through the route's waypoints. Horizontal flow runs each hop H-V-H
/// (out along the flow to the midpoint, across to the next row, in); Vertical
/// flow transposes to V-H-V (down to the midpoint, across to the next column,
/// in) — the same lane discipline, rotated a quarter turn. Each corner is
/// rounded at `radius`, which a caller drawing at a scale scales too.
fn rounded_path(points: &[(f64, f64)], flow: Flow, radius: f64) -> BezPath {
    let mut path = BezPath::new();
    let square = motion::orthogonal_polyline(points, flow);
    let Some((&first, rest)) = square.split_first() else {
        return path;
    };
    path.move_to(first);
    let mut bends = motion::bends(&square, radius).into_iter().peekable();
    for &at in rest {
        match bends.next_if(|bend| bend.corner == at) {
            Some(bend) => {
                path.line_to(bend.from);
                path.quad_to(bend.corner, bend.to);
            }
            None => path.line_to(at),
        }
    }
    path
}

/// The stroke an edge takes: solid where data came along it, dashed where a
/// condition skipped the step it belongs to.
fn edge_stroke(width: f64, dormant: bool) -> Stroke {
    let stroke = Stroke::new(width);
    if dormant {
        stroke.with_dashes(0.0, [5.0, 4.0])
    } else {
        stroke
    }
}

/// A small double chevron at (`cx`, `cy`) pointing along the flow — right for
/// Horizontal, down for Vertical — the seam glyph.
fn draw_chevron(scene: &mut Scene, cx: f64, cy: f64, flow: Flow, colour: Color) {
    for offset in [-3.0, 2.0] {
        let mut chevron = BezPath::new();
        match flow {
            Flow::Horizontal => {
                chevron.move_to((cx + offset - 2.0, cy - 3.5));
                chevron.line_to((cx + offset + 2.0, cy));
                chevron.line_to((cx + offset - 2.0, cy + 3.5));
            }
            Flow::Vertical => {
                chevron.move_to((cx - 3.5, cy + offset - 2.0));
                chevron.line_to((cx, cy + offset + 2.0));
                chevron.line_to((cx + 3.5, cy + offset - 2.0));
            }
        }
        scene.stroke(&Stroke::new(1.4), Affine::IDENTITY, colour, None, &chevron);
    }
}

/// The gate-as-shield glyph near the guarded edge's target.
fn draw_shield(scene: &mut Scene, cx: f64, cy: f64, colour: Color) {
    let (w, h) = (9.0, 11.0);
    let mut shield = BezPath::new();
    shield.move_to((cx - w / 2.0, cy - h / 2.0));
    shield.line_to((cx + w / 2.0, cy - h / 2.0));
    shield.line_to((cx + w / 2.0, cy + h / 6.0));
    shield.line_to((cx, cy + h / 2.0));
    shield.line_to((cx - w / 2.0, cy + h / 6.0));
    shield.close_path();
    scene.fill(Fill::NonZero, Affine::IDENTITY, colour, None, &shield);
}

/// The chevron site on the route's middle segment. The right-pointing glyph
/// must land on a HORIZONTAL run: for a row-changing segment [`rounded_path`]
/// draws an H-V-H detour (horizontal at `a.y` to `mid_x`, vertical, horizontal
/// in at `b.y`), and the raw midpoint would sit on the vertical run. Place it
/// mid-way along the FIRST horizontal leg instead, so it always reads along the
/// flow direction. A bend takes at most half a leg, so the middle of one is on
/// the drawn line however short it is.
fn route_midpoint(points: &[(f64, f64)], flow: Flow) -> (f64, f64) {
    let seg = (points.len() - 1) / 2;
    let (a, b) = (points[seg], points[seg + 1]);
    match flow {
        Flow::Horizontal => {
            if (a.1 - b.1).abs() < 0.5 {
                // Already horizontal: the true midpoint reads along the flow.
                (((a.0 + b.0) / 2.0).round(), ((a.1 + b.1) / 2.0).round())
            } else {
                // Row-changing: sit on the first horizontal leg (a.y, a.0..mid_x),
                // matching rounded_path's `mid_x = round((a.0 + b.0) / 2)`.
                let mid_x = ((a.0 + b.0) / 2.0).round();
                (((a.0 + mid_x) / 2.0).round(), a.1.round())
            }
        }
        Flow::Vertical => {
            if (a.0 - b.0).abs() < 0.5 {
                // Already vertical: the true midpoint reads down the flow.
                (((a.0 + b.0) / 2.0).round(), ((a.1 + b.1) / 2.0).round())
            } else {
                // Column-changing: sit on the first vertical leg (a.x, a.1..mid_y),
                // matching rounded_path's `mid_y = round((a.1 + b.1) / 2)`.
                let mid_y = ((a.1 + b.1) / 2.0).round();
                (a.0.round(), ((a.1 + mid_y) / 2.0).round())
            }
        }
    }
}

/// How one edge is drawn.
struct EdgeVisual {
    /// The chevron's ink, from [`AssetInk::seam`].
    seam: Color,
    /// Whether the chosen step runs along it.
    picked: bool,
    /// Whether no data came along it in the last run.
    dormant: bool,
}

/// How far back from an edge's end its shield stands, and how far to its side.
/// Both are nine points, which puts it beside the straight run into the arrow
/// and past the bend before it.
const SHIELD_SET: f64 = 9.0;

fn draw_edge(
    scene: &mut Scene,
    route: &EdgeRoute,
    flow: Flow,
    visual: &EdgeVisual,
    palette: AssetInk,
) {
    let path = rounded_path(&route.points, flow, motion::EDGE_BEND_RADIUS);
    let (edge_colour, stroke_w) = if visual.picked {
        (palette.pick_edge(), PICKED_EDGE_WIDTH)
    } else if visual.dormant {
        (palette.skipped, EDGE_WIDTH)
    } else {
        (palette.edge, EDGE_WIDTH)
    };
    scene.stroke(
        &edge_stroke(stroke_w, visual.dormant),
        Affine::IDENTITY,
        edge_colour,
        None,
        &path,
    );
    // Arrowhead into the target, pointing along the flow (right / down).
    if let Some(&(tx, ty)) = route.points.last() {
        let mut head = BezPath::new();
        match flow {
            Flow::Horizontal => {
                head.move_to((tx - 5.0, ty - 3.5));
                head.line_to((tx, ty));
                head.line_to((tx - 5.0, ty + 3.5));
            }
            Flow::Vertical => {
                head.move_to((tx - 3.5, ty - 5.0));
                head.line_to((tx, ty));
                head.line_to((tx + 3.5, ty - 5.0));
            }
        }
        scene.stroke(
            &Stroke::new(stroke_w),
            Affine::IDENTITY,
            edge_colour,
            None,
            &head,
        );
    }
    if route.via.is_some() {
        let (cx, cy) = route_midpoint(&route.points, flow);
        let chevron_colour = if visual.picked {
            palette.pick_edge()
        } else {
            visual.seam
        };
        draw_chevron(scene, cx, cy, flow, chevron_colour);
    }
    if route.shield {
        // The shield stands just before the target so the guard reads as "what
        // flows IN here is checked" — above the line horizontally, left of it
        // vertically.
        if let Some(&(tx, ty)) = route.points.last() {
            draw_shield(scene, tx - SHIELD_SET, ty - SHIELD_SET, palette.rule);
        }
    }
}

/// Map a seam's execution status onto the design system's [`StepMark`], for
/// callers that hold seam statuses without a richer per-step run record.
#[must_use]
pub const fn seam_status_mark(status: SeamStatus) -> StepMark {
    match status {
        SeamStatus::Ok => StepMark::Ok,
        SeamStatus::Running => StepMark::Running,
        SeamStatus::Failed => StepMark::Failed,
        SeamStatus::Skipped | SeamStatus::NotRun => StepMark::NotRun,
    }
}

/// Draw one step's state mark centred at `(cx, cy)` from a resolved
/// [`meridian_design::marks::MarkGlyph`] so the DAG, the thin rail and the
/// step list share one mark vocabulary.
fn draw_step_mark(scene: &mut Scene, cx: f64, cy: f64, g: meridian_design::marks::MarkGlyph) {
    let stroke_ink = ink(g.ink);
    let fill_ink = ink(g.fill.unwrap_or(g.ink));
    let r = f64::from(meridian_design::control::STEP_MARK) / 2.0;
    let stroke = Stroke::new(f64::from(meridian_design::control::STEP_MARK_STROKE));
    match g.shape {
        MarkShape::Ring => {
            scene.stroke(
                &stroke,
                Affine::IDENTITY,
                stroke_ink,
                None,
                &Circle::new((cx, cy), r),
            );
        }
        MarkShape::HalfDisc => {
            scene.stroke(
                &stroke,
                Affine::IDENTITY,
                stroke_ink,
                None,
                &Circle::new((cx, cy), r),
            );
            // Right half of the circle, clockwise from top to bottom.
            const STEPS: usize = 16;
            let mut half = BezPath::new();
            for i in 0..=STEPS {
                let a = -std::f64::consts::FRAC_PI_2
                    + std::f64::consts::PI * (i as f64) / (STEPS as f64);
                let pt = (cx + r * a.cos(), cy + r * a.sin());
                if i == 0 {
                    half.move_to(pt);
                } else {
                    half.line_to(pt);
                }
            }
            half.close_path();
            scene.fill(Fill::NonZero, Affine::IDENTITY, stroke_ink, None, &half);
        }
        MarkShape::Disc => {
            let disc_r = f64::from(meridian_design::control::STEP_MARK_DISC_RADIUS);
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                fill_ink,
                None,
                &Circle::new((cx, cy), disc_r),
            );
        }
        MarkShape::Diamond => {
            let d = f64::from(meridian_design::control::STEP_MARK_DIAMOND_REACH);
            let mut diamond = BezPath::new();
            diamond.move_to((cx, cy - d));
            diamond.line_to((cx + d, cy));
            diamond.line_to((cx, cy + d));
            diamond.line_to((cx - d, cy));
            diamond.close_path();
            scene.fill(Fill::NonZero, Affine::IDENTITY, fill_ink, None, &diamond);
        }
        MarkShape::RingWithCentre => {
            scene.stroke(
                &stroke,
                Affine::IDENTITY,
                stroke_ink,
                None,
                &Circle::new((cx, cy), r),
            );
            let dot_r = f64::from(meridian_design::control::STEP_MARK_DOT_RADIUS);
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                stroke_ink,
                None,
                &Circle::new((cx, cy), dot_r),
            );
        }
    }
}

fn draw_hidden_matches_pill(
    scene: &mut Scene,
    right_x: f64,
    y: f64,
    hidden_matches: usize,
    palette: AssetInk,
) -> Option<f64> {
    if hidden_matches == 0 {
        return None;
    }
    let match_label = if hidden_matches == 1 {
        "1 match".to_string()
    } else {
        format!("{hidden_matches} matches")
    };
    let mw = pill_width(&match_label);
    let mx = right_x - mw;
    draw_pill(
        scene,
        (mx, y, mw),
        &match_label,
        PillStyle {
            fill: palette.chip_active_fill,
            border: Some(palette.chip_active_border),
            fg: palette.chip_active_label,
            radius: PILL_HEIGHT / 2.0,
        },
    );
    Some(mx)
}

/// The outline of a card on the chosen step's part. Any other card has none:
/// its fill is its edge.
fn draw_part_outline(
    scene: &mut Scene,
    shape: &impl kurbo::Shape,
    in_part: bool,
    palette: AssetInk,
) {
    if in_part {
        scene.stroke(
            &Stroke::new(1.5),
            Affine::IDENTITY,
            palette.part_border(),
            None,
            shape,
        );
    }
}

/// Draw a card's title row at `title_y`: its leading glyph, then its name. The
/// glyph is its step's state mark, or a plain square for a file or a source no
/// step makes, which has no state to show.
fn draw_card_title(
    scene: &mut Scene,
    node: &AssetNode,
    (x, title_y, w): (f64, f64, f64),
    mark: Option<meridian_design::marks::MarkGlyph>,
    colour: Color,
    palette: AssetInk,
) {
    let cy = title_y + CARD_TITLE_HEIGHT / 2.0;
    let lead = card_lead_width(node);
    let glyph_x = x + CARD_PAD_X + 4.5;
    if let Some(mark) = mark {
        draw_step_mark(scene, glyph_x, cy, mark);
    } else if lead > 0.0 {
        let half = f64::from(meridian_design::control::STEP_MARK) / 2.0;
        let square = RoundedRect::new(glyph_x - half, cy - half, glyph_x + half, cy + half, 1.0);
        scene.fill(Fill::NonZero, Affine::IDENTITY, palette.rule, None, &square);
    }
    let title = fit_label(&node.label, (w - 2.0 * CARD_PAD_X - lead + 12.0).max(20.0));
    draw_text(
        scene,
        &title,
        x + CARD_PAD_X + lead,
        cy + BASELINE_NUDGE,
        LABEL_SIZE,
        colour,
        TextAnchor::Start,
    );
}

/// Draw the stage a card belongs to as a quiet word over its title.
fn draw_stage_word(
    scene: &mut Scene,
    node: &AssetNode,
    (x, y, room): (f64, f64, f64),
    palette: AssetInk,
) {
    if let Some(stage) = &node.stage {
        draw_text(
            scene,
            &fit_text(&stage.display_label(), room + 12.0, PILL_PX_PER_CHAR),
            x,
            y + PILL_HEIGHT / 2.0 + PILL_BASELINE_NUDGE,
            PILL_TEXT_SIZE,
            palette.stage_foreground,
            TextAnchor::Start,
        );
    }
}

fn draw_folded_tile(
    scene: &mut Scene,
    node: &AssetNode,
    rect: &brightfield_protocol::layout::Rect,
    visual: NodeVisual<'_>,
    palette: AssetInk,
) {
    let fill_for = |base: Color| {
        if visual.in_part {
            palette.part_plane(base)
        } else {
            base
        }
    };
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    let fw = w - TILE_STACK_OFFSET;
    let fh = h - TILE_STACK_OFFSET;
    let back = RoundedRect::new(
        x + TILE_STACK_OFFSET,
        y + TILE_STACK_OFFSET,
        x + w,
        y + h,
        5.0,
    );
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        fill_for(palette.under_fill),
        None,
        &back,
    );
    draw_part_outline(scene, &back, visual.in_part, palette);
    let front = RoundedRect::new(x, y, x + fw, y + fh, 5.0);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        fill_for(palette.node_fill),
        None,
        &front,
    );
    draw_part_outline(scene, &front, visual.in_part, palette);

    let eyebrow_y = y + CARD_PAD_Y;
    let stage_room = (fw - 2.0 * CARD_PAD_X - 36.0).max(36.0);
    draw_stage_word(
        scene,
        node,
        (x + CARD_PAD_X, eyebrow_y, stage_room),
        palette,
    );
    let count = node.family_count.unwrap_or(node.tile_steps.len());
    if count > 0 {
        draw_text(
            scene,
            &format!("\u{d7}{count}"),
            x + fw - CARD_PAD_X,
            eyebrow_y + PILL_HEIGHT / 2.0 + PILL_BASELINE_NUDGE,
            PILL_TEXT_SIZE,
            palette.chip_label,
            TextAnchor::End,
        );
    }

    let title_y = eyebrow_y + PILL_HEIGHT + CARD_ROW_GAP;
    draw_card_title(
        scene,
        node,
        (x, title_y, fw),
        visual.mark,
        palette.label,
        palette,
    );

    let meta_y = title_y + CARD_TITLE_HEIGHT + CARD_META_GAP;
    let summary_max_x = draw_hidden_matches_pill(
        scene,
        x + fw - CARD_PAD_X,
        meta_y - 1.0,
        visual.hidden_matches,
        palette,
    )
    .map_or(x + fw - CARD_PAD_X, |mx| {
        (mx - PILL_GAP).max(x + CARD_PAD_X)
    });
    let summary = fit_text(
        &tile_summary(node),
        (summary_max_x - (x + CARD_PAD_X) + 12.0).max(16.0),
        PILL_PX_PER_CHAR,
    );
    draw_text(
        scene,
        &summary,
        x + CARD_PAD_X,
        meta_y + CARD_META_HEIGHT / 2.0 + PILL_BASELINE_NUDGE,
        PILL_TEXT_SIZE,
        palette.muted_label,
        TextAnchor::Start,
    );

    let pills_y = meta_y + CARD_META_HEIGHT + CARD_ROW_GAP;
    let warning_badge = trimmed_warning_badge(visual.warning_badge);
    draw_kind_and_warning_pills(
        scene,
        PillRow {
            start_x: x + CARD_PAD_X,
            max_x: x + fw - CARD_PAD_X,
            y: pills_y,
            kinds: &node.kinds,
            schema_chip: None,
            warning_badge,
        },
        palette,
    );

    if node.issue.is_some() && warning_badge.is_none() {
        draw_issue_badge(scene, x + fw - 2.0, y + 2.0, palette);
    }
    draw_view_chips(scene, visual.chips, visual.showing, palette);
}

fn draw_open_card(
    scene: &mut Scene,
    node: &AssetNode,
    rect: &brightfield_protocol::layout::Rect,
    visual: NodeVisual<'_>,
    palette: AssetInk,
) {
    let fill_for = |base: Color| {
        if visual.in_part {
            palette.part_plane(base)
        } else {
            base
        }
    };
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    let base_fill = match node.kind {
        AssetKind::Opaque => palette.chip_fill,
        _ => palette.node_fill,
    };
    let radius = match node.kind {
        AssetKind::Dataset => 6.0,
        AssetKind::Internal | AssetKind::Opaque => 3.0,
        _ => 4.0,
    };
    let card = RoundedRect::new(x, y, x + w, y + h, radius);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        fill_for(base_fill),
        None,
        &card,
    );

    let fallback_drawer =
        node.plumbing_drawer
            .as_ref()
            .map(|_| brightfield_protocol::layout::Rect {
                x: x + 1.0,
                y: y + h - DRAWER_STRIP_HEIGHT,
                width: (w - 2.0).max(0.0),
                height: DRAWER_STRIP_HEIGHT - 1.0,
            });
    let active_drawer = visual.drawer_rect.or(fallback_drawer.as_ref());
    if let (Some(drawer), Some(d_rect)) = (&node.plumbing_drawer, active_drawer) {
        draw_drawer_footer(scene, d_rect, &drawer.label, visual.in_part, palette);
    }

    if node.kind == AssetKind::Opaque && !visual.in_part {
        let dashed = Stroke::new(1.0).with_dashes(0.0, [3.0, 2.0]);
        scene.stroke(&dashed, Affine::IDENTITY, palette.node_border, None, &card);
    }
    draw_part_outline(scene, &card, visual.in_part, palette);
    if node.kind == AssetKind::Dataset {
        let inner_bottom = active_drawer.map_or(y + h - 3.0, |d| d.y - 3.0);
        if inner_bottom > y + 6.0 {
            let inner = RoundedRect::new(x + 3.0, y + 3.0, x + w - 3.0, inner_bottom, 4.0);
            scene.stroke(
                &Stroke::new(1.0),
                Affine::IDENTITY,
                palette.rule,
                None,
                &inner,
            );
        }
    } else if node.kind == AssetKind::Report {
        let spine_bottom = active_drawer.map_or(y + h - 5.0, |d| d.y - 4.0);
        if spine_bottom > y + 6.0 {
            let mut spine = BezPath::new();
            spine.move_to((x + 3.0, y + 5.0));
            spine.line_to((x + 3.0, spine_bottom));
            scene.stroke(
                &Stroke::new(2.0),
                Affine::IDENTITY,
                palette.rule,
                None,
                &spine,
            );
        }
    }

    let eyebrow_y = y + CARD_PAD_Y;
    draw_stage_word(
        scene,
        node,
        (x + CARD_PAD_X, eyebrow_y, w - 2.0 * CARD_PAD_X),
        palette,
    );

    let title_y = eyebrow_y + PILL_HEIGHT + CARD_ROW_GAP;
    let label_colour = match node.kind {
        AssetKind::Source | AssetKind::Internal | AssetKind::Opaque => palette.muted_label,
        _ => palette.label,
    };
    draw_card_title(
        scene,
        node,
        (x, title_y, w),
        visual.mark,
        label_colour,
        palette,
    );

    let meta_y = title_y + CARD_TITLE_HEIGHT + CARD_META_GAP;
    let meta_max_x = draw_hidden_matches_pill(
        scene,
        x + w - CARD_PAD_X,
        meta_y - 1.0,
        visual.hidden_matches,
        palette,
    )
    .map_or(x + w - CARD_PAD_X, |mx| (mx - PILL_GAP).max(x + CARD_PAD_X));
    let row_meta = visual.row_count.map(format_row_count).or_else(|| {
        visual
            .cte_measurement
            .and_then(CteMeasurement::estimated_rows_label)
    });
    if let Some(meta_text) = row_meta {
        let meta = fit_text(
            &meta_text,
            (meta_max_x - (x + CARD_PAD_X) + 12.0).max(20.0),
            PILL_PX_PER_CHAR,
        );
        draw_text(
            scene,
            &meta,
            x + CARD_PAD_X,
            meta_y + CARD_META_HEIGHT / 2.0 + PILL_BASELINE_NUDGE,
            PILL_TEXT_SIZE,
            palette.muted_label,
            TextAnchor::Start,
        );
    }

    let pills_y = meta_y + CARD_META_HEIGHT + CARD_ROW_GAP;
    let warning_badge = trimmed_warning_badge(visual.warning_badge);
    let schema_chip = visual
        .cte_measurement
        .and_then(CteMeasurement::schema_chip_label);
    draw_kind_and_warning_pills(
        scene,
        PillRow {
            start_x: x + CARD_PAD_X,
            max_x: x + w - CARD_PAD_X,
            y: pills_y,
            kinds: &node.kinds,
            schema_chip: schema_chip.as_deref(),
            warning_badge,
        },
        palette,
    );

    if node.issue.is_some() && warning_badge.is_none() {
        draw_issue_badge(scene, x + w - 2.0, y + 2.0, palette);
    }
    draw_view_chips(scene, visual.chips, visual.showing, palette);
}

fn draw_node(
    scene: &mut Scene,
    node: &AssetNode,
    rect: &brightfield_protocol::layout::Rect,
    visual: NodeVisual<'_>,
    palette: AssetInk,
) {
    if matches!(node.kind, AssetKind::StageTile | AssetKind::GroupTile) {
        draw_folded_tile(scene, node, rect, visual, palette);
        return;
    }
    if is_open_card(node) {
        draw_open_card(scene, node, rect, visual, palette);
        return;
    }
    let NodeVisual {
        chips,
        showing,
        mark,
        in_part,
        hidden_matches,
        warning_badge,
        ..
    } = visual;
    let fill_for = |base: Color| {
        if in_part {
            palette.part_plane(base)
        } else {
            base
        }
    };
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    // **The label is centred in what the chip row leaves, not in the card.**
    // `layout::node_height` grew this card by `VIEW_CHIP_BAND` so the chips
    // would have a foot of their own; centring the label in the whole card
    // would spend that room on moving the label down onto them instead.
    // `the_table_nodes_chips_sit_below_its_label_inside_the_card` reads both
    // out of the scene and holds the label clear of the chip row.
    let band = if chips.is_empty() {
        0.0
    } else {
        brightfield_protocol::layout::VIEW_CHIP_BAND
    };
    let (cx, cy) = (x + w / 2.0, y + (h - band) / 2.0);
    let mut label_colour = palette.label;
    let card = |radius: f64| RoundedRect::new(x, y, x + w, y + h, radius);
    let plane = |scene: &mut Scene, shape: &RoundedRect, fill: Color| {
        scene.fill(Fill::NonZero, Affine::IDENTITY, fill_for(fill), None, shape);
        draw_part_outline(scene, shape, in_part, palette);
    };
    let rule = |scene: &mut Scene, line: &BezPath, width: f64, colour: Color| {
        scene.stroke(&Stroke::new(width), Affine::IDENTITY, colour, None, line);
    };
    match node.kind {
        AssetKind::Source => {
            plane(scene, &card(h / 2.0), palette.node_fill);
            label_colour = palette.muted_label;
        }
        AssetKind::File => {
            // Document silhouette: a rect with a folded top-right corner.
            let fold = 8.0;
            let mut doc = BezPath::new();
            doc.move_to((x, y));
            doc.line_to((x + w - fold, y));
            doc.line_to((x + w, y + fold));
            doc.line_to((x + w, y + h));
            doc.line_to((x, y + h));
            doc.close_path();
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                fill_for(palette.node_fill),
                None,
                &doc,
            );
            draw_part_outline(scene, &doc, in_part, palette);
            let mut crease = BezPath::new();
            crease.move_to((x + w - fold, y));
            crease.line_to((x + w - fold, y + fold));
            crease.line_to((x + w, y + fold));
            rule(scene, &crease, 1.0, palette.node_border);
        }
        AssetKind::Table => plane(scene, &card(4.0), palette.node_fill),
        AssetKind::Internal => {
            plane(scene, &card(3.0), palette.node_fill);
            label_colour = palette.muted_label;
        }
        AssetKind::Dataset => {
            // A ring inside the card: the sink is THE artefact.
            plane(scene, &card(6.0), palette.node_fill);
            let inner = RoundedRect::new(x + 3.0, y + 3.0, x + w - 3.0, y + h - 3.0, 4.0);
            scene.stroke(
                &Stroke::new(1.0),
                Affine::IDENTITY,
                palette.rule,
                None,
                &inner,
            );
        }
        AssetKind::StageTile | AssetKind::GroupTile => unreachable!("handled above"),
        AssetKind::Family => {
            // A stacked back card hints at the collapsed instances.
            let fw = w - TILE_STACK_OFFSET;
            let fh = h - TILE_STACK_OFFSET;
            let back = RoundedRect::new(
                x + TILE_STACK_OFFSET,
                y + TILE_STACK_OFFSET,
                x + w,
                y + h,
                5.0,
            );
            plane(scene, &back, palette.under_fill);
            let front = RoundedRect::new(x, y, x + fw, y + fh, 5.0);
            plane(scene, &front, palette.node_fill);

            // Top eyebrow band: `×N` count on the left, optional `N matches`
            // pill on the right, strictly above the dedicated label band below.
            let (pill_rect, label_rect) =
                family_pill_and_label_rects(rect, "999 matches", !chips.is_empty());
            let mut eyebrow_x = x + CARD_PAD_X;
            if let Some(mark) = mark {
                let cell = f64::from(meridian_design::control::STEP_MARK_CELL);
                draw_step_mark(
                    scene,
                    eyebrow_x + cell / 3.0,
                    pill_rect.y + PILL_HEIGHT / 2.0,
                    mark,
                );
                eyebrow_x += cell;
            }
            if let Some(count) = node.family_count {
                draw_text(
                    scene,
                    &format!("\u{d7}{count}"),
                    eyebrow_x,
                    pill_rect.y + PILL_HEIGHT / 2.0 + PILL_BASELINE_NUDGE,
                    PILL_TEXT_SIZE,
                    palette.chip_label,
                    TextAnchor::Start,
                );
            }
            let _ = draw_hidden_matches_pill(
                scene,
                x + fw - CARD_PAD_X,
                pill_rect.y,
                hidden_matches,
                palette,
            );

            let label = fit_label(&node.label, (label_rect.width + 12.0).max(16.0));
            draw_text(
                scene,
                &label,
                label_rect.x,
                label_rect.y + CARD_TITLE_HEIGHT / 2.0 + BASELINE_NUDGE,
                LABEL_SIZE,
                palette.label,
                TextAnchor::Start,
            );

            if let Some(warn) = trimmed_warning_badge(warning_badge) {
                let warn_rect = family_warning_rect(rect, warn);
                draw_pill(
                    scene,
                    (warn_rect.x, warn_rect.y, warn_rect.width),
                    warn,
                    PillStyle {
                        fill: palette.issue,
                        border: None,
                        fg: palette.badge_glyph,
                        radius: PILL_HEIGHT / 2.0,
                    },
                );
            } else if node.issue.is_some() {
                draw_issue_badge(scene, x + fw - 2.0, y + 2.0, palette);
            }

            // Family draws its own label and returns — draw view chips here too
            // so a family tile that declared views renders its chips.
            draw_view_chips(scene, chips, showing, palette);
            return;
        }
        AssetKind::Opaque => {
            // A chip with a dashed outline; any issue badge is drawn below.
            let chip = card(3.0);
            plane(scene, &chip, palette.chip_fill);
            if !in_part {
                let dashed = Stroke::new(1.0).with_dashes(0.0, [3.0, 2.0]);
                scene.stroke(&dashed, Affine::IDENTITY, palette.node_border, None, &chip);
            }
            label_colour = palette.muted_label;
        }
        AssetKind::Dashboard | AssetKind::Chart => {
            // A dashboard is a page silhouette: a card with a header rule
            // across its top, the band a composed page's panes hang under. A
            // chart is one plot, not a page of panes, so it keeps the card and
            // leaves the band off.
            plane(scene, &card(4.0), palette.node_fill);
            if node.kind == AssetKind::Dashboard {
                let head = 7.0;
                let mut line = BezPath::new();
                line.move_to((x, y + head));
                line.line_to((x + w, y + head));
                rule(scene, &line, 1.0, palette.node_border);
            }
        }
        AssetKind::Report => {
            // Bound document silhouette: a card with a vertical spine rule
            // along its left margin.
            plane(scene, &card(4.0), palette.node_fill);
            let mut spine = BezPath::new();
            spine.move_to((x + 4.0, y + 5.0));
            spine.line_to((x + 4.0, y + h - 5.0));
            rule(scene, &spine, 2.0, palette.rule);
        }
    }
    // Any node that carries an issue (partial SQL lineage, unmaterialised run
    // output, a step mark against the open standard, or a degraded opaque chip)
    // takes the amber issue badge at its top-right corner; a node without an
    // issue draws none, whatever its kind. The inspector's Issue field says
    // what caused it.
    if node.issue.is_some() {
        draw_issue_badge(scene, x + w - 2.0, y + 2.0, palette);
    }
    let mark_pad = if let Some(mark) = mark {
        let mx = x + f64::from(meridian_design::control::STEP_MARK_CELL) / 2.0;
        draw_step_mark(scene, mx, cy, mark);
        f64::from(meridian_design::control::STEP_MARK_CELL) - 4.0
    } else {
        0.0
    };
    let label = fit_label(&node.label, (w - mark_pad).max(16.0));
    let label_cx = if mark_pad > 0.0 {
        x + mark_pad + (w - mark_pad - 4.0).max(0.0) / 2.0
    } else {
        cx
    };
    draw_text(
        scene,
        &label,
        label_cx,
        cy + BASELINE_NUDGE,
        LABEL_SIZE,
        label_colour,
        TextAnchor::Middle,
    );
    draw_view_chips(scene, chips, showing, palette);
}

/// Draw a node's **view chips** into its foot, the one the canvas is showing
/// filled.
///
/// The rectangles are the layout's — `brightfield_protocol::layout`'s
/// [`view_chip_rects`], which is also what the shell hit-tests a click
/// against, so a chip that is drawn is a chip that can be clicked. The
/// treatment is `brightfield_workbench::chrome`'s `chip`, drawn here in vello
/// rather than in egui because a node's foot is inside a rasterised scene:
/// both take the height, the corner radius and the padding from the same
/// design tokens, and neither carries a measure of its own.
///
/// `showing` is the word on the chip whose view the canvas returns to. `None`
/// leaves each chip a hairline, which is what a node whose views are elsewhere
/// looks like.
///
/// [`view_chip_rects`]: brightfield_protocol::layout::view_chip_rects
fn draw_view_chips(
    scene: &mut Scene,
    chips: &[ViewChip],
    showing: Option<&str>,
    palette: AssetInk,
) {
    for chip in chips {
        let r = &chip.rect;
        let box_ = RoundedRect::new(
            r.x,
            r.y,
            r.x + r.width,
            r.y + r.height,
            f64::from(meridian_design::radius::CHIP),
        );
        let on = showing == Some(chip.label.as_str());
        if on {
            scene.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                palette.chip_active_fill,
                None,
                &box_,
            );
        }
        scene.stroke(
            &Stroke::new(1.0),
            Affine::IDENTITY,
            if on {
                palette.chip_active_border
            } else {
                palette.chip_border
            },
            None,
            &box_,
        );
        draw_text(
            scene,
            &chip.label,
            r.x + r.width / 2.0,
            // The chip's own centre plus the same baseline nudge a card's
            // label takes, so a word in a chip sits on the line a word on a
            // card does.
            r.y + r.height / 2.0 + BASELINE_NUDGE,
            LABEL_SIZE,
            if on {
                palette.chip_active_label
            } else {
                palette.chip_label
            },
            TextAnchor::Middle,
        );
    }
}

/// Draw the laid-out asset graph into `scene` with no execution-status tint —
/// the headless / offline (manifest) path, where no run status exists. Seams
/// draw in the quiet edge ink.
///
/// `dark` selects the mode's ink, and it is the same flag
/// [`meridian_design::semantic()`] takes: callers holding a workbench `Mode` pass
/// `mode.is_dark()`.
pub fn render_asset_graph(scene: &mut Scene, layout: &Layout, graph: &AssetGraph, dark: bool) {
    render_asset_graph_with_status(scene, layout, graph, &BTreeMap::new(), None, dark);
}

fn picked_part_nodes<'a>(
    layout: &'a Layout,
    graph: &'a AssetGraph,
    picked_step: Option<&StepId>,
) -> BTreeSet<&'a AssetId> {
    let mut parts = BTreeSet::new();
    let Some(step) = picked_step else {
        return parts;
    };
    for route in &layout.lanes {
        if route.vias.iter().any(|s| s == step) {
            parts.insert(&route.from);
            parts.insert(&route.to);
        }
    }
    for node in graph.nodes.values() {
        if node.step.as_deref() == Some(step.as_str()) {
            parts.insert(&node.id);
        }
    }
    for edge in &graph.edges {
        if edge.via.as_deref() == Some(step.as_str()) {
            parts.insert(&edge.from);
            parts.insert(&edge.to);
        }
    }
    parts
}

/// Draw the laid-out asset graph into `scene`, tinting each seam chevron by its
/// per-step execution status. `status` is keyed by step name
/// (matching a route's `via`); a seam with no entry falls back to
/// [`SeamStatus::NotRun`] — the quiet edge ink, never green. Feed it
/// [`ContractView::seam_statuses`](brightfield_protocol::contract_graph::ContractView::seam_statuses).
///
/// `showing` names the node and the word of the **view chip the canvas returns
/// to**, which draws filled while its siblings draw as hairlines. It is a
/// parameter rather than a field of the [`Layout`] because it moves on a
/// click, and the layout is recomputed on a fold, a drill or a flow change
/// rather than on one.
pub fn render_asset_graph_with_status(
    scene: &mut Scene,
    layout: &Layout,
    graph: &AssetGraph,
    status: &BTreeMap<StepId, SeamStatus>,
    showing: Option<(&AssetId, &str)>,
    dark: bool,
) {
    let step_marks: BTreeMap<StepId, StepMark> = status
        .iter()
        .map(|(step, s)| (step.clone(), seam_status_mark(*s)))
        .collect();
    let graph_marks = GraphMarks {
        status,
        marks: &step_marks,
        showing,
        picked_step: None,
        filter_matches: None,
        row_counts: None,
        cte_measurements: None,
        warning_badges: None,
        path: None,
    };
    render_asset_graph_with_marks(scene, layout, graph, &graph_marks, dark);
}

/// Draw the laid-out asset graph into `scene`, tinting each seam chevron by
/// `marks.status`, drawing each step-produced node's state mark from
/// `marks.marks` via [`meridian_design::marks::glyph`], highlighting any
/// `marks.picked_step` lanes in a second pass along with their part nodes, and
/// fading in place what [`Emphasis`] says is filtered out or off the chosen
/// path.
///
/// A step-produced node whose step has no entry in `marks.marks` falls back to
/// [`StepMark::NotRun`]. Source nodes and unproduced input files carry no step
/// mark. When `marks.picked_step` is `None`, lanes paint in a single rest pass
/// and nodes keep their resting fill and border
/// (`picked_step_highlights_parallel_vias_in_second_pass_without_re_layout`).
pub fn render_asset_graph_with_marks(
    scene: &mut Scene,
    layout: &Layout,
    graph: &AssetGraph,
    marks: &GraphMarks<'_>,
    dark: bool,
) {
    render_asset_graph_with_marks_and_background(
        scene,
        layout,
        graph,
        marks,
        dark,
        CanvasBackground::Opaque,
    );
}

/// Draw the laid-out asset graph into `scene` with an explicit
/// [`CanvasBackground`] policy.
///
/// Passing [`CanvasBackground::Transparent`] omits the canvas backdrop fill so
/// an independent background layer can sit behind the cached graph texture
/// without adding time to the raster cache key.
pub fn render_asset_graph_with_marks_and_background(
    scene: &mut Scene,
    layout: &Layout,
    graph: &AssetGraph,
    marks: &GraphMarks<'_>,
    dark: bool,
    background: CanvasBackground,
) {
    let palette = AssetInk::for_mode(dark);
    if background == CanvasBackground::Opaque {
        let canvas = Rect::new(0.0, 0.0, layout.width, layout.height);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            palette.canvas,
            None,
            &canvas,
        );
    }
    let emphasis = marks.emphasis();
    let part_nodes = picked_part_nodes(layout, graph, marks.picked_step);
    let paint_edge = |scene: &mut Scene, route: &EdgeRoute, picked: bool| {
        let via = route.via.as_ref();
        let status = via
            .and_then(|v| marks.status.get(v))
            .copied()
            .unwrap_or(SeamStatus::NotRun);
        let mark = via.and_then(|v| marks.marks.get(v)).copied();
        let visual = EdgeVisual {
            seam: palette.seam(status, mark, dark),
            picked,
            dormant: emphasis.is_dormant(route),
        };
        let layer = emphasis.edge_fade(route).zip(edge_clip_rect(route));
        if let Some((alpha, clip)) = &layer {
            scene.push_layer(Fill::NonZero, Mix::Normal, *alpha, Affine::IDENTITY, clip);
        }
        draw_edge(scene, route, layout.flow, &visual, palette);
        if layer.is_some() {
            scene.pop_layer();
        }
    };
    for on_top in [false, true] {
        for route in layout
            .lanes
            .iter()
            .filter(|r| emphasis.is_picked(r) == on_top)
        {
            paint_edge(scene, route, on_top);
        }
    }
    for (id, rect) in &layout.positions {
        if let Some(node) = graph.nodes.get(id) {
            let chips = layout.view_chips.get(id).map_or(&[][..], Vec::as_slice);
            let on = marks
                .showing
                .filter(|(node, _)| *node == id)
                .map(|(_, label)| label);
            let mark = detail::shown_mark(node, marks.marks)
                .map(|m| meridian_design::marks::glyph(m, dark));
            let hidden_matches = marks
                .filter_matches
                .filter(|m| m.active)
                .and_then(|m| m.hidden_match_counts.get(id).copied())
                .unwrap_or(0);
            let visual = NodeVisual {
                chips,
                showing: on,
                mark,
                in_part: part_nodes.contains(id),
                drawer_rect: layout.drawer_rects.get(id),
                row_count: marks.row_counts.and_then(|m| m.get(id).copied()),
                cte_measurement: marks.cte_measurements.and_then(|m| m.get(id)),
                warning_badge: marks
                    .warning_badges
                    .and_then(|m| m.get(id).map(String::as_str)),
                hidden_matches,
            };
            let fade = emphasis.node_fade(id);
            if let Some(alpha) = fade {
                scene.push_layer(
                    Fill::NonZero,
                    Mix::Normal,
                    alpha,
                    Affine::IDENTITY,
                    &node_clip_rect(rect),
                );
            }
            draw_node(scene, node, rect, visual, palette);
            if fade.is_some() {
                scene.pop_layer();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use brightfield_protocol::stage::ResolvedStage;

    use super::*;
    use brightfield_protocol::graph::build_graph;
    use brightfield_protocol::layout::{
        layout as compute_layout, view_chip_rects, LayoutConfig, VIEW_CHIP_HEIGHT, VIEW_CHIP_INSET,
    };
    use brightfield_protocol::parse_manifest_str;
    use std::collections::BTreeMap;

    /// every node kind + a shielded edge renders real geometry.
    #[test]
    fn all_node_treatments_render() {
        let yaml = r"
name: mini
steps:
  - name: fetch
    op: http_fetch@1
    with: { url: 'https://example.com/a.csv', out: build/a.csv }
  - name: transform
    sql: models/t.sql
    depends_on: [build/a.csv]
  - name: export
    op: parquet_export@1
    with: { input: t_out, dest: build/t.parquet }
  - name: validate
    op: finetype_validate@1
    with: { parquet: build/t.parquet, schema: schema.json }
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "transform".to_string(),
            Ok(
                "CREATE TABLE staging AS SELECT * FROM read_csv('build/a.csv');\n\
                SELEC deliberately broken;\n\
                CREATE TABLE t_out AS SELECT * FROM staging;"
                    .to_string(),
            ),
        );
        let graph = build_graph(&manifest, &sources);
        let l = compute_layout(&graph, &LayoutConfig::default());

        let mut scene = Scene::new();
        render_asset_graph(&mut scene, &l, &graph, false);
        let tags = scene.encoding().draw_tags.len();
        assert!(
            tags > graph.nodes.len(),
            "each card is several draw ops (fills, strokes, glyphs): {tags} tags for {} nodes",
            graph.nodes.len()
        );

        // An empty graph still paints the canvas and nothing else panics.
        let empty_manifest = parse_manifest_str("name: empty\nsteps: []\n").unwrap();
        let empty = build_graph(&empty_manifest, &BTreeMap::new());
        let le = compute_layout(&empty, &LayoutConfig::default());
        let mut empty_scene = Scene::new();
        render_asset_graph(&mut empty_scene, &le, &empty, false);
        assert_eq!(empty_scene.encoding().draw_tags.len(), 1, "canvas only");
    }

    #[test]
    fn seam_status_tints_the_chevron() {
        use brightfield_protocol::contract_graph::SeamStatus;
        let yaml = r"
name: s
steps:
  - name: fetch
    op: http_fetch@1
    with: { url: 'https://example.com/a.csv', out: build/a.csv }
  - name: transform
    sql: models/t.sql
    depends_on: [build/a.csv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "transform".to_string(),
            Ok("CREATE TABLE t_out AS SELECT * FROM read_csv('build/a.csv');".to_string()),
        );
        let graph = build_graph(&manifest, &sources);
        let l = compute_layout(&graph, &LayoutConfig::default());

        // A run with the `transform` seam FAILED tints its chevron the critical
        // ink; the same graph with no status draws it in the quiet edge ink — so
        // the two encodings must differ. (A skipped seam is its own tint too.)
        let mut failed: BTreeMap<String, SeamStatus> = BTreeMap::new();
        failed.insert("transform".to_string(), SeamStatus::Failed);
        failed.insert("fetch".to_string(), SeamStatus::Ok);

        let mut plain = Scene::new();
        render_asset_graph(&mut plain, &l, &graph, false);
        let mut tinted = Scene::new();
        render_asset_graph_with_status(&mut tinted, &l, &graph, &failed, None, false);

        // Same number of draw ops (only colour changed), different draw data.
        assert_eq!(
            plain.encoding().draw_tags.len(),
            tinted.encoding().draw_tags.len()
        );
        assert_ne!(
            plain.encoding().draw_data.len() + plain.encoding().draw_tags.len(),
            0,
            "something was drawn"
        );
        assert_ne!(
            plain.encoding().draw_data,
            tinted.encoding().draw_data,
            "the status tint changes the seam colour in the draw stream"
        );
    }

    #[test]
    fn pds_fit_label_truncates_with_ellipsis() {
        assert_eq!(fit_label("short", 224.0), "short");
        let long = "a_very_long_relation_name_that_cannot_fit_in_a_card";
        let fitted = fit_label(long, 100.0);
        assert!(fitted.chars().count() < long.chars().count());
        assert!(fitted.ends_with('\u{2026}'));
    }

    #[test]
    fn step_produced_short_and_medium_labels_never_truncate_after_layout() {
        let yaml = r"
name: walk
steps:
  - name: load_airports
    sql: models/load_airports.sql
    depends_on: [data/airports.csv]
  - name: build_raw
    sql: models/build_raw.sql
    depends_on: [airports]
  - name: build_model
    sql: models/build_model.sql
    depends_on: [raw_models]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "load_airports".to_string(),
            Ok("CREATE TABLE airports AS SELECT * FROM read_csv('data/airports.csv');".to_string()),
        );
        sources.insert(
            "build_raw".to_string(),
            Ok("CREATE TABLE raw_models AS SELECT * FROM airports;".to_string()),
        );
        sources.insert(
            "build_model".to_string(),
            Ok("CREATE TABLE model AS SELECT * FROM raw_models;".to_string()),
        );
        let graph = build_graph(&manifest, &sources);
        let laid = compute_layout(&graph, &LayoutConfig::default());
        let mark_pad = f64::from(meridian_design::control::STEP_MARK_CELL) - 4.0;
        for (id, rect) in &laid.positions {
            let node = &graph.nodes[id];
            let has_mark = node.kind != AssetKind::Source && node.step.is_some();
            let avail = if has_mark {
                (rect.width - mark_pad).max(16.0)
            } else {
                rect.width
            };
            assert_eq!(
                fit_label(&node.label, avail),
                node.label,
                "node {} ({:?}) truncated inside layout width {}",
                node.label,
                node.kind,
                rect.width
            );
        }
    }

    #[test]
    fn pds_chevron_sits_on_a_horizontal_run_not_the_vertical() {
        // A row-changing middle segment is drawn H-V-H; the chevron must land
        // on the first horizontal leg (y == a.y, x between a.x and mid_x), never
        // on the vertical run where a right-pointing glyph reads detached.
        let a = (100.0, 40.0);
        let b = (200.0, 120.0); // different row
        let (cx, cy) = route_midpoint(&[a, b], Flow::Horizontal);
        assert_eq!(
            cy, a.1,
            "chevron y is on the horizontal leg, not mid-way up the vertical"
        );
        let mid_x = ((a.0 + b.0) / 2.0).round();
        assert!(
            a.0 <= cx && cx <= mid_x,
            "chevron x is on the first horizontal leg: {cx}"
        );
        // A same-row segment keeps the true midpoint.
        let (hx, hy) = route_midpoint(&[(10.0, 50.0), (30.0, 50.0)], Flow::Horizontal);
        assert_eq!((hx, hy), (20.0, 50.0));
    }

    #[test]
    fn vertical_chevron_sits_on_a_vertical_run_not_the_horizontal() {
        // A column-changing middle segment is drawn V-H-V; the chevron must land
        // on the first vertical leg (x == a.x, y between a.y and mid_y), so a
        // down-pointing glyph reads along the flow.
        let a = (40.0, 100.0);
        let b = (120.0, 200.0); // different column
        let (cx, cy) = route_midpoint(&[a, b], Flow::Vertical);
        assert_eq!(
            cx, a.0,
            "chevron x is on the vertical leg, not mid-way across the horizontal"
        );
        let mid_y = ((a.1 + b.1) / 2.0).round();
        assert!(
            a.1 <= cy && cy <= mid_y,
            "chevron y is on the first vertical leg: {cy}"
        );
        // A same-column segment keeps the true midpoint.
        let (vx, vy) = route_midpoint(&[(50.0, 10.0), (50.0, 30.0)], Flow::Vertical);
        assert_eq!((vx, vy), (50.0, 20.0));
    }

    #[test]
    fn vertical_scene_renders_and_transposes_the_path() {
        // The vertical layout draws real geometry, and rounded_path routes
        // V-H-V (a mid-run at a shared x), never the horizontal H-V-H.
        use brightfield_protocol::layout::Flow;
        let yaml = r"
name: v
steps:
  - name: fetch
    op: http_fetch@1
    with: { url: 'https://example.com/a.csv', out: build/a.csv }
  - name: transform
    sql: models/t.sql
    depends_on: [build/a.csv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "transform".to_string(),
            Ok("CREATE TABLE t_out AS SELECT * FROM read_csv('build/a.csv');".to_string()),
        );
        let graph = build_graph(&manifest, &sources);
        let cfg = LayoutConfig {
            flow: Flow::Vertical,
            ..LayoutConfig::default()
        };
        let l = compute_layout(&graph, &cfg);
        assert_eq!(l.flow, Flow::Vertical);
        let mut scene = Scene::new();
        render_asset_graph(&mut scene, &l, &graph, false);
        assert!(
            scene.encoding().draw_tags.len() > graph.nodes.len(),
            "real geometry drawn"
        );
    }

    #[test]
    fn pds_badge_glyph_is_the_warning_roles_own_foreground() {
        // Amber is the one role whose foreground is dark ink rather than the
        // near-white every other role takes, because near-white on amber step 9
        // measures 2.47:1 and the dark ink 6.45:1. Taking `text.on_solid` here
        // would resolve through the semantic layer and still be wrong, which is
        // the failure this pins. Invariant across modes for the same reason the
        // badge itself is: a solid and the ink chosen for it are both paints.
        let warning_fg = |dark| {
            ink(meridian_design::semantic(dark)
                .role(meridian_design::Role::Warning)
                .foreground
                .base)
        };
        for dark in [false, true] {
            let p = AssetInk::for_mode(dark);
            assert_eq!(p.badge_glyph, warning_fg(dark), "dark={dark}");
            assert_ne!(p.badge_glyph, Color::WHITE);
            assert_ne!(
                p.badge_glyph,
                ink(meridian_design::semantic(dark).text.on_solid),
                "dark={dark}: on_solid is the slot this must NOT take"
            );
        }
    }

    /// The light palette is these tokens, value for value: any of them drifting
    /// is a light baseline that moves.
    #[test]
    fn pds_light_palette_is_these_tokens() {
        use meridian_design::chrome::INK_LIGHT;
        use meridian_design::scales::{AMBER_LIGHT, GRAY_LIGHT};
        let p = AssetInk::for_mode(false);
        assert_eq!(p.canvas, ink(INK_LIGHT.surface), "canvas");
        assert_eq!(p.node_fill, ink(GRAY_LIGHT[1]), "node_fill");
        assert_eq!(p.node_border, ink(GRAY_LIGHT[4]), "node_border");
        assert_eq!(p.rule, ink(INK_LIGHT.ink_secondary), "rule");
        assert_eq!(p.edge, ink(INK_LIGHT.ink_secondary), "edge");
        assert_eq!(p.accent, ink(INK_LIGHT.focus), "accent");
        assert_eq!(p.issue, ink(AMBER_LIGHT[8]), "issue");
        // Not the near-white surface tone, which measures 2.47:1 on amber step
        // 9: the Warning role's own foreground, at 6.45:1.
        assert_ne!(p.badge_glyph, ink(INK_LIGHT.surface), "badge_glyph");
        assert_eq!(p.under_fill, ink(GRAY_LIGHT[2]), "under_fill");
        assert_eq!(p.chip_fill, ink(GRAY_LIGHT[2]), "chip_fill");
        assert_eq!(p.label, ink(INK_LIGHT.ink_primary), "label");
        assert_eq!(p.muted_label, ink(INK_LIGHT.ink_muted), "muted_label");
        assert_eq!(p.skipped, ink(GRAY_LIGHT[8]), "skipped");
    }

    /// Every mode-dependent field actually moves, and `badge_glyph` — the one
    /// field documented as mode-invariant — actually does not.
    ///
    /// A palette that read the mode for *some* fields and kept a hardcoded
    /// light token for the rest is precisely the half-fix this increment
    /// exists to avoid, and it would pass a "the dark scene differs" test.
    #[test]
    fn pds_every_mode_dependent_field_moves_with_the_mode() {
        let l = AssetInk::for_mode(false);
        let d = AssetInk::for_mode(true);
        for (name, a, b) in [
            ("canvas", l.canvas, d.canvas),
            ("node_fill", l.node_fill, d.node_fill),
            ("node_border", l.node_border, d.node_border),
            ("rule", l.rule, d.rule),
            ("edge", l.edge, d.edge),
            ("accent", l.accent, d.accent),
            ("under_fill", l.under_fill, d.under_fill),
            ("chip_fill", l.chip_fill, d.chip_fill),
            ("label", l.label, d.label),
            ("muted_label", l.muted_label, d.muted_label),
            ("skipped", l.skipped, d.skipped),
        ] {
            assert_ne!(a, b, "{name} is the same in both modes");
        }
        // The issue badge is the one *pair* that is mode-invariant, and it was
        // this test failing that established it: Amber step 9 is byte-identical
        // in AMBER_LIGHT and AMBER_DARK (#da950b), because a bright solid is a
        // paint rather than a plane. The glyph on it is invariant for the same
        // reason — and it is the Warning role's own dark foreground, not the
        // near-white every other role takes, because near-white on amber
        // measures 2.47:1 against the dark ink's 6.45:1. Asserted rather than
        // assumed; a contrast gate covers the ratio itself.
        assert_eq!(
            l.issue, d.issue,
            "the Warning solid is one paint, both modes"
        );
        assert_eq!(
            l.badge_glyph, d.badge_glyph,
            "badge_glyph is documented as a paint, not a mode-dependent slot"
        );
    }

    /// The bug, stated as a property: in dark mode the canvas is darker than
    /// the ink on it; in light mode it is lighter. The white-sheet raster
    /// failed this — its canvas was `INK_LIGHT.page` on a dark window.
    #[test]
    fn pds_dark_canvas_is_darker_than_its_ink() {
        // Relative luminance is monotone in each channel, so the plain channel
        // sum orders these tones correctly without a colour-space detour.
        let lum = |c: Color| -> f32 { c.components[0] + c.components[1] + c.components[2] };
        let d = AssetInk::for_mode(true);
        assert!(
            lum(d.canvas) < lum(d.label),
            "dark canvas {:?} is not darker than its primary ink {:?}",
            d.canvas,
            d.label
        );
        assert!(
            lum(d.canvas) < lum(d.node_fill),
            "dark cards must sit above the page, not below it"
        );
        // And the page tone is genuinely dark, not merely darker than white.
        assert!(
            lum(d.canvas) < 0.3,
            "dark canvas is not dark: {:?}",
            d.canvas
        );
        let l = AssetInk::for_mode(false);
        assert!(lum(l.canvas) > lum(l.label), "light canvas must be light");
        assert!(
            lum(l.canvas) > 2.7,
            "light canvas is not light: {:?}",
            l.canvas
        );
    }

    /// End to end: the same graph rastered in the two modes produces two
    /// different draw streams with the same geometry — colour changed, nothing
    /// else. A `dark` flag that never reached the scene would fail this.
    #[test]
    fn pds_the_scene_takes_its_ink_from_the_mode() {
        let yaml = r"
name: m
steps:
  - name: fetch
    op: http_fetch@1
    with: { url: 'https://example.com/a.csv', out: build/a.csv }
  - name: transform
    sql: models/t.sql
    depends_on: [build/a.csv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "transform".to_string(),
            Ok("CREATE TABLE t_out AS SELECT * FROM read_csv('build/a.csv');".to_string()),
        );
        let graph = build_graph(&manifest, &sources);
        let l = compute_layout(&graph, &LayoutConfig::default());

        let mut light = Scene::new();
        render_asset_graph(&mut light, &l, &graph, false);
        let mut dark = Scene::new();
        render_asset_graph(&mut dark, &l, &graph, true);

        assert_eq!(
            light.encoding().draw_tags.len(),
            dark.encoding().draw_tags.len(),
            "the mode changes colour, not geometry"
        );
        assert_eq!(
            light.encoding().path_data,
            dark.encoding().path_data,
            "the mode changes colour, not geometry"
        );
        assert_ne!(
            light.encoding().draw_data,
            dark.encoding().draw_data,
            "the two modes produced the same ink — the flag never reached the scene"
        );
    }

    // -----------------------------------------------------------------------
    // View chips in a node's foot
    // -----------------------------------------------------------------------

    /// The graph a data file opens as, in miniature: a file on disk, one SQL
    /// step that reads it, and the table that step makes.
    fn one_step() -> AssetGraph {
        let yaml = r"
name: housing
steps:
  - name: load
    sql: models/housing.sql
    depends_on: [build/housing.csv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "load".to_string(),
            Ok("CREATE TABLE housing AS SELECT * FROM read_csv('build/housing.csv');".to_string()),
        );
        build_graph(&manifest, &sources)
    }

    /// The id of the one node of `kind` in `graph`, panicking with the list if
    /// there is not exactly one — so a fixture that stopped producing a table
    /// fails naming what it produced instead.
    fn sole(graph: &AssetGraph, kind: AssetKind) -> brightfield_protocol::graph::AssetId {
        let mut found: Vec<_> = graph
            .nodes
            .iter()
            .filter(|(_, node)| node.kind == kind)
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(
            found.len(),
            1,
            "the fixture has {} nodes of kind {kind:?}, not one: {:?}",
            found.len(),
            graph.nodes.keys().collect::<Vec<_>>()
        );
        found.pop().expect("one")
    }

    /// The two words a table node's chips carry, as the shell hands them over.
    fn views() -> Vec<String> {
        vec!["dashboard".to_string(), "grid".to_string()]
    }

    /// A layout of `graph` with `table` carrying [`views`] in its foot.
    fn laid_with_chips(
        graph: &AssetGraph,
        table: &brightfield_protocol::graph::AssetId,
    ) -> brightfield_protocol::layout::Layout {
        let mut cfg = LayoutConfig::default();
        cfg.view_chips.insert(table.clone(), views());
        compute_layout(graph, &cfg)
    }

    /// **Every coordinate pair the scene's path stream holds**, in canvas
    /// coordinates.
    ///
    /// `Encoding::path_data` is a flat run of `f32` bits, two words per point.
    /// On this version of vello it carries shape geometry and nothing else — a
    /// glyph is a run in `resources`, not an outline in here — which is what
    /// makes a filter on a node's rectangle answer for the boxes drawn there
    /// rather than for the letters inside them, and
    /// `a_chip_reads_back_out_of_the_scene_as_the_box_it_was_given` is what
    /// holds that.
    fn points(scene: &Scene) -> Vec<(f64, f64)> {
        scene
            .encoding()
            .path_data
            .chunks_exact(2)
            .map(|pair| {
                (
                    f64::from(f32::from_bits(pair[0])),
                    f64::from(f32::from_bits(pair[1])),
                )
            })
            .collect()
    }

    /// How many times `(x, y)` appears in the scene's path stream.
    ///
    /// A closed `RoundedRect` names its start point twice, so one encoded path
    /// contributes two. That is what tells a **filled** chip from a hairline
    /// one without reading a colour: the filled chip is encoded twice, once for
    /// the fill and once for the stroke over it, and the hairline once.
    fn corner_hits(scene: &Scene, x: f64, y: f64) -> usize {
        points(scene)
            .into_iter()
            .filter(|(px, py)| (px - x).abs() < 0.01 && (py - y).abs() < 0.01)
            .count()
    }

    /// The point on a chip's outline that [`corner_hits`] counts: where a
    /// rounded rectangle's path begins, one corner radius down its leading edge.
    fn corner_of(chip: &brightfield_protocol::layout::ViewChip) -> (f64, f64) {
        (
            chip.rect.x,
            chip.rect.y + f64::from(meridian_design::radius::CHIP),
        )
    }

    /// **A chip reads back out of the scene as the box it was given.**
    ///
    /// The premise every assertion below rests on, held on its own so a change
    /// in how vello encodes a rounded rectangle fails here — naming the reader
    /// — rather than in four tests at once naming the chips.
    #[test]
    fn a_chip_reads_back_out_of_the_scene_as_the_box_it_was_given() {
        let mut scene = Scene::new();
        let box_ = RoundedRect::new(100.0, 200.0, 175.0, 218.0, 3.0);
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            AssetInk::for_mode(false).chip_active_fill,
            None,
            &box_,
        );
        let drawn = points(&scene);
        let xs: Vec<f64> = drawn.iter().map(|(x, _)| *x).collect();
        let ys: Vec<f64> = drawn.iter().map(|(_, y)| *y).collect();
        let lo = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(
            (lo(&xs), hi(&xs), lo(&ys), hi(&ys)),
            (100.0, 175.0, 200.0, 218.0),
            "the path stream does not bound the rectangle that was filled"
        );
        assert_eq!(
            corner_hits(&scene, 100.0, 203.0),
            2,
            "one closed path does not name its start point twice, so the fill \
             count below is measuring something else"
        );

        // …and text adds nothing to it. If it ever did, the filters below would
        // be reading letters as boxes.
        let before = scene.encoding().path_data.len();
        draw_text(
            &mut scene,
            "grid",
            137.0,
            212.0,
            LABEL_SIZE,
            AssetInk::for_mode(false).chip_label,
            TextAnchor::Middle,
        );
        assert_eq!(
            scene.encoding().path_data.len(),
            before,
            "a glyph run reached the path stream, so a chip's box can no longer \
             be told from the word inside it"
        );
        assert_eq!(
            scene.encoding().resources.glyph_runs.len(),
            1,
            "the word was not drawn as a glyph run either, so it was not drawn"
        );
    }

    /// **The table node carries one chip per view and the file node carries
    /// none**, drawn where the layout placed them, the showing one filled.
    ///
    /// Read out of the scene rather than off the layout: the layout is the
    /// arithmetic and the scene is what a reader is shown, and a `draw_node`
    /// that worked the rectangles out and painted them nowhere would satisfy
    /// the first while failing the second.
    #[test]
    fn the_table_node_carries_a_chip_per_view() {
        let graph = one_step();
        let table = sole(&graph, AssetKind::Table);
        let file = sole(&graph, AssetKind::File);
        let l = laid_with_chips(&graph, &table);

        let chips = l.view_chips.get(&table).expect("the table was given chips");
        assert_eq!(
            chips.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
            vec!["dashboard", "grid"],
            "the table's foot holds a different row than the views it was given"
        );
        assert!(
            !l.view_chips.contains_key(&file),
            "the file node was laid out with chips, and a file has no views"
        );

        let mut scene = Scene::new();
        render_asset_graph_with_status(
            &mut scene,
            &l,
            &graph,
            &BTreeMap::new(),
            Some((&table, "dashboard")),
            false,
        );

        for chip in chips {
            let r = &chip.rect;
            let inside: Vec<(f64, f64)> = points(&scene)
                .into_iter()
                .filter(|(x, y)| {
                    *x >= r.x - 0.01
                        && *x <= r.x + r.width + 0.01
                        && *y >= r.y - 0.01
                        && *y <= r.y + r.height + 0.01
                })
                .collect();
            assert!(
                !inside.is_empty(),
                "the scene painted nothing at all where the layout put the {:?} \
                 chip ({r:?})",
                chip.label
            );
            let lo =
                |sel: fn(&(f64, f64)) -> f64| inside.iter().map(sel).fold(f64::INFINITY, f64::min);
            let hi = |sel: fn(&(f64, f64)) -> f64| {
                inside.iter().map(sel).fold(f64::NEG_INFINITY, f64::max)
            };
            assert_eq!(
                (lo(|p| p.0), hi(|p| p.0), lo(|p| p.1), hi(|p| p.1)),
                (r.x, r.x + r.width, r.y, r.y + r.height),
                "what the scene painted at the {:?} chip is not the box the \
                 layout placed there",
                chip.label
            );
        }

        // **The showing chip is filled and its sibling is not** — counted off
        // the encoding rather than off a colour, because a fill and a stroke of
        // one box are two encoded paths and a stroke alone is one.
        let dashboard = corner_of(&chips[0]);
        let grid = corner_of(&chips[1]);
        assert_eq!(
            corner_hits(&scene, dashboard.0, dashboard.1),
            4,
            "the dashboard chip is the view the canvas returns to and is drawn \
             as a hairline, not as a filled box under one"
        );
        assert_eq!(
            corner_hits(&scene, grid.0, grid.1),
            2,
            "the grid chip is filled, though the canvas returns to the dashboard"
        );

        // …and the other way round, so neither count is passing for the shape
        // of the drawing rather than for the state it was handed.
        let mut other = Scene::new();
        render_asset_graph_with_status(
            &mut other,
            &l,
            &graph,
            &BTreeMap::new(),
            Some((&table, "grid")),
            false,
        );
        assert_eq!(corner_hits(&other, dashboard.0, dashboard.1), 2);
        assert_eq!(corner_hits(&other, grid.0, grid.1), 4);

        // **The file node's chip row is not on the page.** The
        // rectangles are worked out for it by the same function that placed the
        // table's, so this asks the scene about the exact page a chip row would
        // have covered — not about a band of the card, which on a `File` also
        // holds the corner fold's crease.
        let file_rect = &l.positions[&file];
        for would_be in view_chip_rects(file_rect, &views()) {
            let r = &would_be.rect;
            let intruders: Vec<(f64, f64)> = points(&scene)
                .into_iter()
                .filter(|(x, y)| {
                    *x >= r.x - 0.01
                        && *x <= r.x + r.width + 0.01
                        && *y >= r.y - 0.01
                        && *y <= r.y + r.height + 0.01
                })
                .collect();
            assert!(
                intruders.is_empty(),
                "the file node has {} painted points at {intruders:?}, where a \
                 {:?} chip would go ({r:?}) — a file has no views and must \
                 carry no chip",
                intruders.len(),
                would_be.label
            );
        }
    }

    /// **A node's chips sit inside its card and below the last line of text on
    /// it.**
    ///
    /// The reason the card grew: a chip row painted into a card sized without
    /// one lands on the label. Both halves are read out of the scene — the boxes
    /// from the path stream, the label's baseline from the glyph run that drew
    /// it — so a `draw_node` that kept centring the label in the whole card
    /// fails here with each rectangle still where the layout put it.
    #[test]
    fn the_table_nodes_chips_sit_below_its_label_inside_the_card() {
        let graph = one_step();
        let table = sole(&graph, AssetKind::Table);
        let l = laid_with_chips(&graph, &table);
        let card = &l.positions[&table];
        let chips = l.view_chips.get(&table).expect("the table was given chips");

        for chip in chips {
            let r = &chip.rect;
            assert!(
                r.x >= card.x
                    && r.x + r.width <= card.x + card.width
                    && r.y >= card.y
                    && r.y + r.height <= card.y + card.height,
                "the {:?} chip ({r:?}) is not inside the card it belongs to \
                 ({card:?})",
                chip.label
            );
        }
        let top = chips
            .iter()
            .map(|chip| chip.rect.y)
            .fold(f64::INFINITY, f64::min);
        assert!(
            (card.y + card.height - top - VIEW_CHIP_INSET - VIEW_CHIP_HEIGHT).abs() < 0.01,
            "the chip row's top is {top} against a card ending at {}",
            card.y + card.height
        );

        let mut scene = Scene::new();
        render_asset_graph_with_status(
            &mut scene,
            &l,
            &graph,
            &BTreeMap::new(),
            Some((&table, "dashboard")),
            false,
        );

        // The runs that landed on this card: the card's own label, and one per
        // chip. Identified by where they were drawn, not by what they say —
        // a glyph run carries glyph ids and a transform, and the ids are the
        // font's rather than the alphabet's.
        let runs: Vec<f64> = scene
            .encoding()
            .resources
            .glyph_runs
            .iter()
            .map(|run| {
                let t = run.transform.translation;
                (f64::from(t[0]), f64::from(t[1]))
            })
            .filter(|(x, y)| {
                *x >= card.x
                    && *x <= card.x + card.width
                    && *y >= card.y
                    && *y <= card.y + card.height
            })
            .map(|(_, y)| y)
            .collect();
        assert_eq!(
            runs.len(),
            3,
            "the card was drawn with {} text runs on it, not its label and its \
             two chips' words",
            runs.len()
        );

        // The card's own label is the one run that is not inside a chip.
        let label_baseline = runs
            .iter()
            .copied()
            .filter(|y| {
                !chips
                    .iter()
                    .any(|chip| *y >= chip.rect.y && *y <= chip.rect.y + chip.rect.height)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            label_baseline.len(),
            1,
            "the card's label was not drawn outside the chip row"
        );
        // The label's em box, taken as `LABEL_SIZE` centred on the visual centre
        // the baseline was nudged from. A generous bound on the descent — Inter
        // descends about a quarter of an em — and it still has to clear the row.
        let centre = label_baseline[0] - BASELINE_NUDGE;
        assert!(
            centre + f64::from(LABEL_SIZE) / 2.0 <= top + 0.01,
            "the card's label is centred at {centre} and its em box reaches \
             {}, which is past the chip row's top at {top} — the chips are \
             being drawn over the label",
            centre + f64::from(LABEL_SIZE) / 2.0
        );
    }

    #[test]
    fn node_marks_read_every_step_mark_from_marks_glyph() {
        let graph = one_step();
        let l = compute_layout(&graph, &LayoutConfig::default());
        for dark in [false, true] {
            let mut encodings = Vec::new();
            for mark in meridian_design::marks::STEP_MARKS {
                let mut marks = BTreeMap::new();
                marks.insert("load".to_string(), mark);
                let mut scene = Scene::new();
                let empty_status = BTreeMap::new();
                let graph_marks = GraphMarks {
                    status: &empty_status,
                    marks: &marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: None,
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                };
                render_asset_graph_with_marks(&mut scene, &l, &graph, &graph_marks, dark);
                let enc = scene.encoding();
                encodings.push((enc.path_data.clone(), enc.draw_data.clone()));
            }
            for i in 0..encodings.len() {
                for j in (i + 1)..encodings.len() {
                    assert_ne!(
                        encodings[i],
                        encodings[j],
                        "{:?} and {:?} produced identical draw data (dark={dark})",
                        meridian_design::marks::STEP_MARKS[i],
                        meridian_design::marks::STEP_MARKS[j]
                    );
                }
            }
        }
    }

    #[test]
    fn report_node_draws_distinct_silhouette_and_issue_badge() {
        let single = |kind: AssetKind, issue: Option<&str>| {
            let id = "node.demo.item".to_string();
            let mut nodes = BTreeMap::new();
            nodes.insert(
                id.clone(),
                AssetNode {
                    id,
                    kind,
                    label: "brief".to_string(),
                    step: None,
                    family_count: None,
                    issue: issue.map(str::to_string),
                    stage: None,
                    group: None,
                    kinds: Vec::new(),
                    plumbing_drawer: None,
                    tile_steps: Vec::new(),
                    tile_group_count: None,
                },
            );
            AssetGraph {
                protocol: "demo".to_string(),
                nodes,
                seams: BTreeMap::new(),
                edges: Vec::new(),
                first_producers: BTreeMap::new(),
            }
        };
        let render = |kind: AssetKind, issue: Option<&str>, dark: bool| {
            let g = single(kind, issue);
            let l = compute_layout(&g, &LayoutConfig::default());
            let mut scene = Scene::new();
            render_asset_graph_with_status(&mut scene, &l, &g, &BTreeMap::new(), None, dark);
            scene
        };

        let report_light = render(AssetKind::Report, None, false);
        let report_dark = render(AssetKind::Report, None, true);
        assert_eq!(
            report_light.encoding().path_data,
            report_dark.encoding().path_data,
            "mode changes colour rather than card silhouette"
        );
        assert_ne!(
            report_light.encoding().draw_data,
            report_dark.encoding().draw_data,
            "Report node resolves colours through AssetInk per mode"
        );

        for peer in [
            AssetKind::File,
            AssetKind::Table,
            AssetKind::Chart,
            AssetKind::Dashboard,
        ] {
            let peer_scene = render(peer, None, false);
            assert_ne!(
                (
                    &report_light.encoding().path_data,
                    &report_light.encoding().draw_data
                ),
                (
                    &peer_scene.encoding().path_data,
                    &peer_scene.encoding().draw_data
                ),
                "Report silhouette must differ visually from {peer:?}"
            );
        }

        let badged = render(AssetKind::Report, Some("parse error"), false);
        assert!(
            badged.encoding().path_data.len() > report_light.encoding().path_data.len(),
            "degraded Report node draws its amber issue badge"
        );
        assert!(
            badged.encoding().resources.glyph_runs.len()
                > report_light.encoding().resources.glyph_runs.len(),
            "degraded Report node draws the '!' glyph inside the badge"
        );
    }

    fn packed(colour: Color) -> u32 {
        colour.premultiply().to_rgba8().to_u32()
    }

    #[test]
    fn asset_ink_part_and_pick_states_resolve_in_light_and_dark() {
        for dark in [false, true] {
            let p = AssetInk::for_mode(dark);
            assert_eq!(p.part_border(), p.accent, "part_border dark={dark}");
            assert_eq!(p.pick_edge(), p.accent, "pick_edge dark={dark}");
            let plane = p.part_plane(p.node_fill);
            assert_ne!(
                plane, p.node_fill,
                "part_plane must tint node_fill toward accent (dark={dark})"
            );
            for c in 0..3 {
                let expected = p.node_fill.components[c]
                    + (p.accent.components[c] - p.node_fill.components[c]) * 0.10;
                assert!(
                    (plane.components[c] - expected).abs() < 1e-6,
                    "part_plane channel {c} mismatch (dark={dark}): got {}, expected {expected}",
                    plane.components[c]
                );
            }
            assert!(
                (plane.components[3] - p.node_fill.components[3]).abs() < 1e-6,
                "part_plane must preserve base alpha (dark={dark})"
            );
        }
    }

    #[test]
    fn picked_step_highlights_parallel_vias_in_second_pass_without_re_layout() {
        use brightfield_protocol::graph::Edge;
        let node = |id: &str, kind: AssetKind, label: &str, step: Option<&str>| AssetNode {
            id: id.to_string(),
            kind,
            label: label.to_string(),
            step: step.map(str::to_string),
            family_count: None,
            issue: None,
            stage: None,
            group: None,
            kinds: Vec::new(),
            plumbing_drawer: None,
            tile_steps: Vec::new(),
            tile_group_count: None,
        };
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "file.a".to_string(),
            node("file.a", AssetKind::File, "a.csv", None),
        );
        nodes.insert(
            "table.shared".to_string(),
            node("table.shared", AssetKind::Table, "shared", Some("step_a")),
        );
        nodes.insert(
            "file.u".to_string(),
            node("file.u", AssetKind::File, "u.csv", None),
        );
        nodes.insert(
            "table.other".to_string(),
            node("table.other", AssetKind::Table, "other", Some("step_u")),
        );
        let graph = AssetGraph {
            protocol: "pick_demo".to_string(),
            nodes,
            seams: BTreeMap::new(),
            edges: vec![
                Edge {
                    from: "file.a".to_string(),
                    to: "table.shared".to_string(),
                    via: Some("step_a".to_string()),
                    shield: false,
                },
                Edge {
                    from: "file.a".to_string(),
                    to: "table.shared".to_string(),
                    via: Some("step_b".to_string()),
                    shield: false,
                },
                Edge {
                    from: "file.u".to_string(),
                    to: "table.other".to_string(),
                    via: Some("step_u".to_string()),
                    shield: false,
                },
                Edge {
                    from: "table.other".to_string(),
                    to: "table.other".to_string(),
                    via: Some("check_only".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let layout = compute_layout(&graph, &LayoutConfig::default());
        let layout_before = layout.clone();
        assert_eq!(layout.lanes.len(), 2, "two routed lanes");
        let shared_idx = layout
            .lanes
            .iter()
            .position(|r| r.from == "file.a" && r.to == "table.shared")
            .expect("shared lane");
        let other_idx = layout
            .lanes
            .iter()
            .position(|r| r.from == "file.u" && r.to == "table.other")
            .expect("other lane");
        assert!(
            shared_idx < other_idx,
            "shared lane precedes other lane in rest order"
        );
        let shared_lane = &layout.lanes[shared_idx];
        let other_lane = &layout.lanes[other_idx];
        assert_eq!(shared_lane.via.as_deref(), Some("step_a"));
        assert_eq!(shared_lane.vias, vec!["step_a", "step_b"]);

        let empty_status = BTreeMap::new();
        let empty_marks = BTreeMap::new();
        let mut legacy_scene = Scene::new();
        render_asset_graph(&mut legacy_scene, &layout, &graph, false);

        let mut rest_scene = Scene::new();
        let rest_marks = GraphMarks {
            status: &empty_status,
            marks: &empty_marks,
            showing: None,
            picked_step: None,
            filter_matches: None,
            row_counts: None,
            cte_measurements: None,
            warning_badges: None,
            path: None,
        };
        render_asset_graph_with_marks(&mut rest_scene, &layout, &graph, &rest_marks, false);
        assert_eq!(
            rest_scene.encoding().path_data,
            legacy_scene.encoding().path_data,
            "picked_step=None must preserve path_data byte-for-byte"
        );
        assert_eq!(
            rest_scene.encoding().draw_data,
            legacy_scene.encoding().draw_data,
            "picked_step=None must preserve draw_data byte-for-byte"
        );
        assert!(
            rest_scene.encoding().draw_tags == legacy_scene.encoding().draw_tags,
            "picked_step=None must preserve draw_tags byte-for-byte"
        );

        let picked = "step_b".to_string();
        let mut picked_scene = Scene::new();
        let picked_marks = GraphMarks {
            status: &empty_status,
            marks: &empty_marks,
            showing: None,
            picked_step: Some(&picked),
            filter_matches: None,
            row_counts: None,
            cte_measurements: None,
            warning_badges: None,
            path: None,
        };
        render_asset_graph_with_marks(&mut picked_scene, &layout, &graph, &picked_marks, false);
        assert_eq!(layout, layout_before, "picking must not alter layout");

        let palette = AssetInk::for_mode(false);
        let rest_data = &rest_scene.encoding().draw_data;
        let picked_data = &picked_scene.encoding().draw_data;
        let count_u32 = |data: &[u32], val: u32| data.iter().filter(|&&w| w == val).count();

        let part_plane_px = packed(palette.part_plane(palette.node_fill));
        let node_fill_px = packed(palette.node_fill);
        let pick_edge_px = packed(palette.pick_edge());
        let edge_px = packed(palette.edge);

        assert_eq!(count_u32(rest_data, part_plane_px), 0);
        assert_eq!(
            count_u32(picked_data, part_plane_px),
            2,
            "file.a and table.shared get part_plane fill"
        );
        assert_eq!(count_u32(rest_data, node_fill_px), 4);
        assert_eq!(
            count_u32(picked_data, node_fill_px),
            2,
            "file.u and table.other stay at rest fill"
        );
        assert_eq!(count_u32(rest_data, pick_edge_px), 0);
        assert_eq!(
            count_u32(picked_data, pick_edge_px),
            6,
            "picked lane (line, arrowhead, two chevron strokes) + file and table outlines use pick/part ink"
        );
        assert_eq!(count_u32(rest_data, edge_px), 8);
        assert_eq!(
            count_u32(picked_data, edge_px),
            4,
            "only the unpicked lane (line, arrowhead, two chevron strokes) stays at resting edge ink"
        );

        let count_stroke_width = |scene: &Scene, width: f32| {
            scene
                .encoding()
                .styles
                .iter()
                .filter(|s| {
                    // Style::FLAGS_STYLE_BIT (bit 31) marks strokes as opposed to fills.
                    s.flags_and_miter_limit & 0x8000_0000 != 0
                        && (s.line_width - width).abs() < 1e-4
                })
                .count()
        };
        assert_eq!(count_stroke_width(&rest_scene, 2.0), 0);
        assert!(
            count_stroke_width(&picked_scene, 2.0) >= 1,
            "picked lane emits stroke width 2.0 (vello deduplicates consecutive identical styles)"
        );
        let rest_w15 = count_stroke_width(&rest_scene, 1.5);
        assert!(
            count_stroke_width(&picked_scene, 1.5) > rest_w15,
            "part nodes emit border stroke width 1.5 beyond the {rest_w15} rest step-mark strokes"
        );

        let first_pos = |scene: &Scene, target: (f64, f64)| {
            points(scene)
                .into_iter()
                .position(|(x, y)| (x - target.0).abs() < 0.01 && (y - target.1).abs() < 0.01)
                .expect("lane start point in scene")
        };
        assert!(
            first_pos(&rest_scene, shared_lane.points[0])
                < first_pos(&rest_scene, other_lane.points[0]),
            "rest pass draws shared lane before other lane"
        );
        assert!(
            first_pos(&picked_scene, other_lane.points[0])
                < first_pos(&picked_scene, shared_lane.points[0]),
            "second pass draws picked lane after non-picked lane"
        );

        // Step-only edge (no routed lane carries `check_only` in `vias`) still highlights its endpoint.
        let check_step = "check_only".to_string();
        let mut check_scene = Scene::new();
        let check_marks = GraphMarks {
            status: &empty_status,
            marks: &empty_marks,
            showing: None,
            picked_step: Some(&check_step),
            filter_matches: None,
            row_counts: None,
            cte_measurements: None,
            warning_badges: None,
            path: None,
        };
        render_asset_graph_with_marks(&mut check_scene, &layout, &graph, &check_marks, false);
        assert_eq!(
            count_u32(&check_scene.encoding().draw_data, part_plane_px),
            1,
            "table.other gets part_plane from check_only graph edge"
        );
        assert_eq!(
            count_u32(&check_scene.encoding().draw_data, node_fill_px),
            3,
            "the other three nodes stay at rest"
        );
    }

    /// A four-node path (`in.csv` to `raw` to `kept`, and `raw` to `aside`) with
    /// one node of each kind that used to be told apart by blue beside it.
    fn small_path() -> AssetGraph {
        use brightfield_protocol::graph::Edge;
        let node = |id: &str, kind: AssetKind, step: Option<&str>| {
            let node = AssetNode {
                id: id.to_string(),
                kind,
                label: id.to_string(),
                step: step.map(str::to_string),
                family_count: (kind == AssetKind::Family).then_some(3),
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            };
            (id.to_string(), node)
        };
        let edge = |from: &str, to: &str, step: &str| Edge {
            from: from.to_string(),
            to: to.to_string(),
            via: Some(step.to_string()),
            shield: step == "keep",
        };
        AssetGraph {
            protocol: "demo".to_string(),
            nodes: [
                node("in.csv", AssetKind::File, None),
                node("raw", AssetKind::Table, Some("load")),
                node("kept", AssetKind::Dataset, Some("keep")),
                node("aside", AssetKind::Table, Some("set_aside")),
                node("brief", AssetKind::Report, None),
                node("parts", AssetKind::Family, None),
            ]
            .into(),
            seams: BTreeMap::new(),
            edges: vec![
                edge("in.csv", "raw", "load"),
                edge("raw", "kept", "keep"),
                edge("raw", "aside", "set_aside"),
            ],
            first_producers: BTreeMap::new(),
        }
    }

    /// `small_path` drawn at `scale` with each step marked as `marks` says.
    fn draw_small_path(
        path: Option<&GraphPath>,
        filter: Option<&FilterMatches>,
        marks: &[(&str, StepMark)],
        scale: f32,
        dark: bool,
    ) -> Scene {
        let graph = small_path();
        let layout = compute_layout(&graph, &LayoutConfig::default());
        let marks = marks.iter().map(|(s, m)| (s.to_string(), *m)).collect();
        let mut scene = Scene::new();
        detail::render_asset_graph_at_scale(
            &mut scene,
            &layout,
            &graph,
            &GraphMarks {
                status: &BTreeMap::new(),
                marks: &marks,
                showing: None,
                picked_step: None,
                filter_matches: filter,
                row_counts: None,
                cte_measurements: None,
                warning_badges: None,
                path,
            },
            &[],
            scale,
            dark,
        );
        scene
    }

    /// How many draws in `scene` carry `word`.
    fn draws(scene: &Scene, word: u32) -> usize {
        let data = &scene.encoding().draw_data;
        data.iter().filter(|&&w| w == word).count()
    }

    #[test]
    fn a_graph_at_rest_has_no_colour_until_a_step_has_a_state() {
        for dark in [false, true] {
            let p = AssetInk::for_mode(dark);
            let coloured = |scene: &Scene| {
                [p.accent, p.issue, STATUS_OK, STATUS_FAILED]
                    .into_iter()
                    .chain(
                        [StepMark::Ok, StepMark::Stale, StepMark::Failed]
                            .map(|m| ink(meridian_design::marks::glyph(m, dark).ink)),
                    )
                    .map(|c| draws(scene, packed(c)))
                    .sum::<usize>()
            };
            let unrun = draw_small_path(None, None, &[], 1.0, dark);
            assert_eq!(coloured(&unrun), 0, "dark={dark}: colour with no state");
            let edited = [("load", StepMark::Ok), ("keep", StepMark::Stale)];
            let ran = draw_small_path(None, None, &edited, 1.0, dark);
            assert!(coloured(&ran) > 0, "dark={dark}: the states drew no colour");
            assert_eq!(draws(&ran, packed(p.accent)), 0, "dark={dark}: blue");
        }
    }

    /// A step edited since a good run: the run's own status still says it went
    /// well, and the card's mark says it changed. The chevron goes by the mark.
    #[test]
    fn a_chevron_takes_the_ink_of_the_mark_it_leads_to() {
        for dark in [false, true] {
            let p = AssetInk::for_mode(dark);
            let of = |m| ink(meridian_design::marks::glyph(m, dark).ink);
            let ok = SeamStatus::Ok;
            assert_eq!(p.seam(ok, Some(StepMark::Stale), dark), of(StepMark::Stale));
            assert_eq!(p.seam(ok, Some(StepMark::NotRun), dark), p.edge);
            let skipped = SeamStatus::Skipped;
            assert_eq!(p.seam(skipped, Some(StepMark::Ok), dark), of(StepMark::Ok));
            assert_eq!(p.seam(skipped, Some(StepMark::NotRun), dark), p.skipped);
            assert_eq!(p.seam(SeamStatus::NotRun, None, dark), p.edge);
        }
    }

    #[test]
    fn what_is_off_the_chosen_path_is_faded_in_each_drawing() {
        let graph = small_path();
        let resting = GraphPath::default();
        let chosen = GraphPath::default().through_node(&graph, &"kept".to_string());
        // `aside` and its edge, `brief` and `parts`.
        let full = draw_small_path(Some(&chosen), None, &[], 1.0, false);
        assert_eq!(draws(&full, PATH_DIM_ALPHA.to_bits()), 4);
        let rest = draw_small_path(Some(&resting), None, &[], 1.0, false);
        assert_eq!(draws(&rest, PATH_DIM_ALPHA.to_bits()), 0);
        // The smaller drawing fades an edge's ink in place of a layer.
        let names = draw_small_path(Some(&chosen), None, &[], 0.5, false);
        assert_eq!(draws(&names, PATH_DIM_ALPHA.to_bits()), 3);

        // A filter decides alone: its match is in full though off the path.
        let filter = FilterMatches {
            active: true,
            visible_matches: BTreeSet::from(["aside".to_string()]),
            ..FilterMatches::default()
        };
        let filtered = draw_small_path(Some(&chosen), Some(&filter), &[], 1.0, false);
        assert_eq!(draws(&filtered, PATH_DIM_ALPHA.to_bits()), 0);
        assert_eq!(
            draws(&filtered, FILTER_DIM_ALPHA.to_bits()),
            graph.nodes.len() - 1 + graph.edges.len()
        );
    }

    #[test]
    fn an_edge_no_data_came_along_is_dashed() {
        let taken = rounded_path(&[(0.0, 0.0), (90.0, 0.0)], Flow::Horizontal, 6.0);
        assert_eq!(taken.segments().count(), 1);
        assert!(edge_stroke(1.0, false).dash_pattern.is_empty());
        assert!(!edge_stroke(1.0, true).dash_pattern.is_empty());
        let dormant = GraphPath::resting(["set_aside".to_string()].into());
        for scale in [1.0, 0.5] {
            let solid = draw_small_path(None, None, &[], scale, false);
            let dashed = draw_small_path(Some(&dormant), None, &[], scale, false);
            assert!(
                dashed.encoding().path_data.len() > solid.encoding().path_data.len(),
                "at {scale}: the skipped step's edge is drawn solid"
            );
        }
    }

    #[test]
    fn a_fork_turns_its_corners_and_ends_where_the_route_does() {
        use kurbo::{ParamCurve, PathSeg, Point};
        let points = [(0.0, 0.0), (64.0, 40.0)];
        for flow in [Flow::Horizontal, Flow::Vertical] {
            let path = rounded_path(&points, flow, motion::EDGE_BEND_RADIUS);
            let segments: Vec<PathSeg> = path.segments().collect();
            let turns = segments.iter().filter(|s| matches!(s, PathSeg::Quad(_)));
            assert_eq!(turns.count(), 2, "{flow:?}");
            assert_eq!(segments[0].start(), Point::new(0.0, 0.0));
            assert_eq!(segments.last().unwrap().end(), Point::new(64.0, 40.0));
        }
    }

    #[test]
    fn render_folded_tiles_open_stage_cards_and_dimmed_filter_in_both_modes() {
        use brightfield_protocol::filter::FilterMatches;
        use brightfield_protocol::graph::Edge;
        use brightfield_protocol::stage::{KindBadge, PlumbingDrawer, PlumbingKind};

        let stage_id = "stage.demo.acquire".to_string();
        let group_id = "group.demo.shape.clean".to_string();
        let open_id = "asset.demo.entities".to_string();
        let dim_id = "asset.demo.unrelated".to_string();

        let mut nodes = BTreeMap::new();
        nodes.insert(
            stage_id.clone(),
            AssetNode {
                id: stage_id.clone(),
                kind: AssetKind::StageTile,
                label: "Acquire".to_string(),
                step: None,
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Acquire),
                group: None,
                kinds: vec![
                    KindBadge::Http,
                    KindBadge::Zip,
                    KindBadge::Csv,
                    KindBadge::Dlt,
                ],
                plumbing_drawer: None,
                tile_steps: vec![
                    "fetch_a".to_string(),
                    "extract_a".to_string(),
                    "load_a".to_string(),
                ],
                tile_group_count: Some(2),
            },
        );
        nodes.insert(
            group_id.clone(),
            AssetNode {
                id: group_id.clone(),
                kind: AssetKind::GroupTile,
                label: "clean".to_string(),
                step: None,
                family_count: None,
                issue: Some("1 step warned".to_string()),
                stage: Some(ResolvedStage::Shape),
                group: Some("clean".to_string()),
                kinds: vec![KindBadge::Sql, KindBadge::Python],
                plumbing_drawer: None,
                tile_steps: vec!["clean_a".to_string(), "clean_b".to_string()],
                tile_group_count: None,
            },
        );
        nodes.insert(
            open_id.clone(),
            AssetNode {
                id: open_id.clone(),
                kind: AssetKind::Table,
                label: "entities".to_string(),
                step: Some("silver_entities".to_string()),
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Model),
                group: None,
                kinds: vec![KindBadge::Sql, KindBadge::Parquet, KindBadge::FineType],
                plumbing_drawer: Some(PlumbingDrawer {
                    anchor: open_id.clone(),
                    kind: PlumbingKind::Ingest,
                    label: "3 ingest steps".to_string(),
                    steps: vec![
                        "load_entities".to_string(),
                        "silver_entities".to_string(),
                        "failed_entities".to_string(),
                    ],
                    hidden_nodes: vec!["asset.demo.raw_entities".to_string()],
                    kinds: vec![KindBadge::Csv, KindBadge::Sql],
                }),
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        nodes.insert(
            dim_id.clone(),
            AssetNode {
                id: dim_id.clone(),
                kind: AssetKind::Dataset,
                label: "unrelated".to_string(),
                step: Some("export_unrelated".to_string()),
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Publish),
                group: None,
                kinds: vec![KindBadge::Parquet],
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );

        let graph = AssetGraph {
            protocol: "demo".to_string(),
            nodes,
            seams: BTreeMap::new(),
            edges: vec![
                Edge {
                    from: stage_id.clone(),
                    to: group_id.clone(),
                    via: None,
                    shield: false,
                },
                Edge {
                    from: group_id.clone(),
                    to: open_id.clone(),
                    via: Some("silver_entities".to_string()),
                    shield: true,
                },
                Edge {
                    from: open_id.clone(),
                    to: dim_id.clone(),
                    via: Some("export_unrelated".to_string()),
                    shield: false,
                },
            ],
            first_producers: BTreeMap::new(),
        };

        let layout = compute_layout(&graph, &LayoutConfig::default());
        let mut status = BTreeMap::new();
        status.insert("silver_entities".to_string(), SeamStatus::Ok);
        let mut step_marks = BTreeMap::new();
        step_marks.insert("silver_entities".to_string(), StepMark::Ok);
        let mut row_counts = BTreeMap::new();
        row_counts.insert(open_id.clone(), 42_500);
        let mut warning_badges = BTreeMap::new();
        warning_badges.insert(open_id.clone(), "12 quarantined".to_string());
        let mut visible_matches = BTreeSet::new();
        visible_matches.insert(stage_id.clone());
        visible_matches.insert(group_id.clone());
        visible_matches.insert(open_id.clone());
        let mut hidden_match_counts = BTreeMap::new();
        hidden_match_counts.insert(stage_id.clone(), 2);
        let filter = FilterMatches {
            active: true,
            visible_matches,
            hidden_match_counts,
            ..FilterMatches::default()
        };

        for dark in [false, true] {
            let mut unfiltered = Scene::new();
            let unfiltered_marks = GraphMarks {
                status: &status,
                marks: &step_marks,
                showing: None,
                picked_step: None,
                filter_matches: None,
                row_counts: Some(&row_counts),
                cte_measurements: None,
                warning_badges: Some(&warning_badges),
                path: None,
            };
            render_asset_graph_with_marks(
                &mut unfiltered,
                &layout,
                &graph,
                &unfiltered_marks,
                dark,
            );

            let mut filtered = Scene::new();
            let filtered_marks = GraphMarks {
                status: &status,
                marks: &step_marks,
                showing: None,
                picked_step: None,
                filter_matches: Some(&filter),
                row_counts: Some(&row_counts),
                cte_measurements: None,
                warning_badges: Some(&warning_badges),
                path: None,
            };
            render_asset_graph_with_marks(&mut filtered, &layout, &graph, &filtered_marks, dark);

            assert!(
                filtered.encoding().draw_tags.len() > graph.nodes.len() * 4,
                "dark={dark}: expected rich tile/card/pill/drawer geometry"
            );
            assert!(
                filtered.encoding().resources.glyph_runs.len()
                    > unfiltered.encoding().resources.glyph_runs.len(),
                "dark={dark}: hidden match pill adds glyph run on collapsed StageTile"
            );
            assert_ne!(
                filtered.encoding().draw_data,
                unfiltered.encoding().draw_data,
                "dark={dark}: active filter dims non-matching node and incident edge"
            );

            let p = AssetInk::for_mode(dark);
            assert!(
                filtered.encoding().draw_data.contains(&packed(p.issue)),
                "dark={dark}: amber warning badge painted"
            );
            // Active filter emits opacity layer(s) for dimmed non-matching node and incident edge.
            assert!(
                filtered
                    .encoding()
                    .draw_data
                    .contains(&FILTER_DIM_ALPHA.to_bits()),
                "dark={dark}: dimmed layer alpha encoded"
            );
            assert!(
                !unfiltered
                    .encoding()
                    .draw_data
                    .contains(&FILTER_DIM_ALPHA.to_bits()),
                "dark={dark}: unfiltered render emits no dimmed layer"
            );
        }
    }

    #[test]
    fn hidden_match_pill_renders_on_drawer_anchor_and_family_tile() {
        use brightfield_protocol::stage::{PlumbingDrawer, PlumbingKind};

        let anchor_id = "asset.demo.orders".to_string();
        let family_id = "family.demo.fetch_ncen".to_string();
        let mut nodes = BTreeMap::new();
        nodes.insert(
            anchor_id.clone(),
            AssetNode {
                id: anchor_id.clone(),
                kind: AssetKind::Table,
                label: "orders".to_string(),
                step: Some("silver_orders".to_string()),
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Shape),
                group: None,
                kinds: vec![KindBadge::Csv, KindBadge::Sql],
                plumbing_drawer: Some(PlumbingDrawer {
                    anchor: anchor_id.clone(),
                    kind: PlumbingKind::Ingest,
                    label: "3 ingest steps".to_string(),
                    steps: vec![
                        "load_orders".to_string(),
                        "silver_orders".to_string(),
                        "failed_orders".to_string(),
                    ],
                    hidden_nodes: vec!["asset.demo.raw_orders".to_string()],
                    kinds: vec![KindBadge::Csv, KindBadge::Sql],
                }),
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        nodes.insert(
            family_id.clone(),
            AssetNode {
                id: family_id.clone(),
                kind: AssetKind::Family,
                label: "ncen_{year}".to_string(),
                step: None,
                family_count: Some(4),
                issue: None,
                stage: Some(ResolvedStage::Acquire),
                group: None,
                kinds: vec![KindBadge::Http],
                plumbing_drawer: None,
                tile_steps: vec!["fetch_ncen_2022".to_string(), "fetch_ncen_2023".to_string()],
                tile_group_count: None,
            },
        );
        let graph = AssetGraph {
            protocol: "demo".to_string(),
            nodes,
            seams: BTreeMap::new(),
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let layout = compute_layout(&graph, &LayoutConfig::default());
        let status = BTreeMap::new();
        let step_marks = BTreeMap::new();

        let mut visible_matches = BTreeSet::new();
        visible_matches.insert(anchor_id.clone());
        visible_matches.insert(family_id.clone());
        let mut hidden_match_counts = BTreeMap::new();
        hidden_match_counts.insert(anchor_id, 1);
        hidden_match_counts.insert(family_id, 3);
        let filter = FilterMatches {
            active: true,
            visible_matches,
            hidden_match_counts,
            ..FilterMatches::default()
        };

        let mut base = Scene::new();
        render_asset_graph_with_marks(
            &mut base,
            &layout,
            &graph,
            &GraphMarks {
                status: &status,
                marks: &step_marks,
                showing: None,
                picked_step: None,
                filter_matches: None,
                row_counts: None,
                cte_measurements: None,
                warning_badges: None,
                path: None,
            },
            false,
        );

        let mut with_pills = Scene::new();
        render_asset_graph_with_marks(
            &mut with_pills,
            &layout,
            &graph,
            &GraphMarks {
                status: &status,
                marks: &step_marks,
                showing: None,
                picked_step: None,
                filter_matches: Some(&filter),
                row_counts: None,
                cte_measurements: None,
                warning_badges: None,
                path: None,
            },
            false,
        );

        // Verify the drawer anchor's own rect gains the `"1 match"` pill glyph run.
        let anchor_rect = &layout.positions["asset.demo.orders"];
        let runs_in =
            |scene: &Scene, bounds: &brightfield_protocol::layout::Rect| -> Vec<(f64, f64)> {
                scene
                    .encoding()
                    .resources
                    .glyph_runs
                    .iter()
                    .map(|run| {
                        let t = run.transform.translation;
                        (f64::from(t[0]), f64::from(t[1]))
                    })
                    .filter(|(x, y)| {
                        *x >= bounds.x
                            && *x <= bounds.x + bounds.width
                            && *y >= bounds.y
                            && *y <= bounds.y + bounds.height
                    })
                    .collect()
            };
        let base_anchor_runs = runs_in(&base, anchor_rect);
        let pill_anchor_runs = runs_in(&with_pills, anchor_rect);
        assert_eq!(
            pill_anchor_runs.len(),
            base_anchor_runs.len() + 1,
            "filtered drawer anchor must add its hidden_matches pill run: {} vs {}",
            pill_anchor_runs.len(),
            base_anchor_runs.len()
        );

        // Read rendered glyph-run baselines directly off the Vello scene to
        // verify the Family tile's eyebrow (`×4` + `3 matches` pill) and label
        // sit on distinct non-overlapping vertical bands with horizontal separation.
        let fam_rect = &layout.positions["family.demo.fetch_ncen"];
        let base_fam_runs = runs_in(&base, fam_rect);
        let pill_fam_runs = runs_in(&with_pills, fam_rect);
        assert_eq!(
            base_fam_runs.len(),
            2,
            "unfiltered Family tile draws count and label: {base_fam_runs:?}"
        );
        assert_eq!(
            pill_fam_runs.len(),
            3,
            "filtered Family tile adds hidden_matches pill run: {pill_fam_runs:?}"
        );
        let mut by_y = pill_fam_runs.clone();
        by_y.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)));
        let (eyebrow_left, eyebrow_right, label_run) = (by_y[0], by_y[1], by_y[2]);
        assert!(
            (eyebrow_left.1 - eyebrow_right.1).abs() < 1.0,
            "count and hidden_matches pill share the eyebrow band: {by_y:?}"
        );
        assert!(
            eyebrow_right.0 - eyebrow_left.0 > 12.0,
            "count and hidden_matches pill are horizontally separated: {by_y:?}"
        );
        assert!(
            label_run.1 - eyebrow_right.1 >= PILL_HEIGHT,
            "Family label baseline ({}) must sit strictly below eyebrow pill ({}): {by_y:?}",
            label_run.1,
            eyebrow_right.1
        );
    }

    #[test]
    fn family_tile_renders_warning_badge_below_label_without_overlap() {
        let family_id = "family.demo.fetch_ncen".to_string();
        let mut nodes = BTreeMap::new();
        nodes.insert(
            family_id.clone(),
            AssetNode {
                id: family_id.clone(),
                kind: AssetKind::Family,
                label: "ncen_{year}".to_string(),
                step: None,
                family_count: Some(4),
                issue: None,
                stage: Some(ResolvedStage::Acquire),
                group: None,
                kinds: vec![KindBadge::Http],
                plumbing_drawer: None,
                tile_steps: vec!["fetch_ncen_2022".to_string(), "fetch_ncen_2023".to_string()],
                tile_group_count: None,
            },
        );
        let graph = AssetGraph {
            protocol: "demo".to_string(),
            nodes,
            seams: BTreeMap::new(),
            edges: Vec::new(),
            first_producers: BTreeMap::new(),
        };
        let layout = compute_layout(&graph, &LayoutConfig::default());
        let status = BTreeMap::new();
        let step_marks = BTreeMap::new();
        let mut visible_matches = BTreeSet::new();
        visible_matches.insert(family_id.clone());
        let mut hidden_match_counts = BTreeMap::new();
        hidden_match_counts.insert(family_id.clone(), 3);
        let filter = FilterMatches {
            active: true,
            visible_matches,
            hidden_match_counts,
            ..FilterMatches::default()
        };
        let mut warning_badges = BTreeMap::new();
        warning_badges.insert(family_id.clone(), "2 warnings".to_string());

        let fam_rect = &layout.positions[&family_id];
        let runs_in =
            |scene: &Scene, bounds: &brightfield_protocol::layout::Rect| -> Vec<(f64, f64)> {
                scene
                    .encoding()
                    .resources
                    .glyph_runs
                    .iter()
                    .map(|run| {
                        let t = run.transform.translation;
                        (f64::from(t[0]), f64::from(t[1]))
                    })
                    .filter(|(x, y)| {
                        *x >= bounds.x
                            && *x <= bounds.x + bounds.width
                            && *y >= bounds.y
                            && *y <= bounds.y + bounds.height
                    })
                    .collect()
            };

        for dark in [false, true] {
            let mut plain = Scene::new();
            render_asset_graph_with_marks(
                &mut plain,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&filter),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                dark,
            );

            let mut warned = Scene::new();
            render_asset_graph_with_marks(
                &mut warned,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&filter),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: Some(&warning_badges),
                    path: None,
                },
                dark,
            );

            let p = AssetInk::for_mode(dark);
            assert!(
                warned.encoding().draw_data.contains(&packed(p.issue)),
                "dark={dark}: Family tile warning badge must paint palette.issue ink"
            );
            assert!(
                !plain.encoding().draw_data.contains(&packed(p.issue)),
                "dark={dark}: unwarned Family tile paints no issue ink"
            );

            let plain_runs = runs_in(&plain, fam_rect);
            let warned_runs = runs_in(&warned, fam_rect);
            assert_eq!(
                warned_runs.len(),
                plain_runs.len() + 1,
                "dark={dark}: Family warning badge adds one glyph run: {warned_runs:?}"
            );
            let mut by_y = warned_runs;
            by_y.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)));
            let (eyebrow_left, eyebrow_right, label_run, warn_run) =
                (by_y[0], by_y[1], by_y[2], by_y[3]);
            assert!(
                (eyebrow_left.1 - eyebrow_right.1).abs() < 1.0
                    && eyebrow_right.0 - eyebrow_left.0 > 12.0,
                "dark={dark}: count and hidden_matches pill sit separated on eyebrow row: {by_y:?}"
            );
            assert!(
                label_run.1 - eyebrow_right.1 >= PILL_HEIGHT,
                "dark={dark}: label sits strictly below eyebrow: {by_y:?}"
            );
            assert!(
                warn_run.1 - label_run.1 >= CARD_TITLE_HEIGHT,
                "dark={dark}: warning pill baseline ({}) sits strictly below label ({}): {by_y:?}",
                warn_run.1,
                label_run.1
            );
        }
    }

    #[test]
    fn plan_kind_pills_counts_early_stopped_pills_in_overflow() {
        let kinds = [KindBadge::Parquet, KindBadge::FineType, KindBadge::Check];
        // Wide enough for all three pills: zero overflow.
        let (drawn_wide, overflow_wide) = plan_kind_pills(&kinds, 0.0, 240.0);
        assert_eq!((drawn_wide, overflow_wide), (3, 0));

        // Narrow row (as when a warning pill such as "12 failed" takes space):
        // enough for Parquet + "+2" but not Parquet + FineType + "+1".
        let parquet_w = pill_width(KindBadge::Parquet.label());
        let plus2_w = pill_width("+2");
        let narrow_limit = parquet_w + PILL_GAP + plus2_w + 1.0;
        let (drawn_narrow, overflow_narrow) = plan_kind_pills(&kinds, 0.0, narrow_limit);
        assert_eq!(
            (drawn_narrow, overflow_narrow),
            (1, 2),
            "stopping early must count all undrawn kinds in +N and keep room for +N"
        );
        assert!(
            parquet_w + PILL_GAP + plus2_w <= narrow_limit + 0.5,
            "+2 pill fits inside kind_limit_x"
        );
    }

    #[test]
    fn cte_card_draws_estimated_row_count_and_schema_chip_on_separate_rows() {
        use brightfield_protocol::cte_measure::CteColumn;
        use brightfield_protocol::{cte_id, fold_graph, ClassificationInput, FoldState};
        use std::collections::BTreeSet;

        let yaml = r"
name: cte_render
steps:
  - name: seed
    sql: models/seed.sql
  - name: shape
    sql: models/shape.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "seed".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT 1 AS id, 'a' AS region;".to_string()),
        );
        sources.insert(
            "shape".to_string(),
            Ok("CREATE TABLE summary AS \
                 WITH filtered AS (SELECT id, region FROM raw_orders) \
                 SELECT * FROM filtered;"
                .to_string()),
        );
        let graph_full = build_graph(&manifest, &sources);
        let sql_sources = brightfield_protocol::manifest_sql(&sources);
        let source_steps = BTreeSet::new();
        let class_input = ClassificationInput {
            sql_sources: &sql_sources,
            source_steps: &source_steps,
        };
        let mut fold_state = FoldState::default_for(&graph_full, &class_input);
        fold_state.cte_expanded.insert("shape".to_string());
        let folded = fold_graph(&graph_full, &class_input, &fold_state);
        let cte_node_id = cte_id("cte_render", "summary", "filtered");
        let cte_node = folded
            .graph
            .nodes
            .get(&cte_node_id)
            .expect("expanded CTE node present");
        assert!(
            is_open_card(cte_node),
            "classified CTE renders as open card"
        );

        let layout = compute_layout(&folded.graph, &LayoutConfig::default());
        let cte_rect = &layout.positions[&cte_node_id];

        let mut cte_measurements = BTreeMap::new();
        cte_measurements.insert(
            cte_node_id.clone(),
            CteMeasurement {
                columns: vec![
                    CteColumn {
                        name: "id".to_string(),
                        data_type: "BIGINT".to_string(),
                    },
                    CteColumn {
                        name: "region".to_string(),
                        data_type: "VARCHAR".to_string(),
                    },
                ],
                estimated_rows: Some(20),
            },
        );
        assert_ne!(
            cte_measurements[&cte_node_id]
                .estimated_rows_label()
                .as_deref(),
            Some(format_row_count(20).as_str()),
            "estimated row count must be visibly marked as an estimate"
        );

        let status = BTreeMap::new();
        let step_marks = BTreeMap::new();
        let runs_in =
            |scene: &Scene, bounds: &brightfield_protocol::layout::Rect| -> Vec<(f64, f64)> {
                scene
                    .encoding()
                    .resources
                    .glyph_runs
                    .iter()
                    .map(|run| {
                        let t = run.transform.translation;
                        (f64::from(t[0]), f64::from(t[1]))
                    })
                    .filter(|(x, y)| {
                        *x >= bounds.x
                            && *x <= bounds.x + bounds.width
                            && *y >= bounds.y
                            && *y <= bounds.y + bounds.height
                    })
                    .collect()
            };

        for dark in [false, true] {
            let mut unmeasured = Scene::new();
            render_asset_graph_with_marks(
                &mut unmeasured,
                &layout,
                &folded.graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: None,
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                dark,
            );

            let mut measured = Scene::new();
            render_asset_graph_with_marks(
                &mut measured,
                &layout,
                &folded.graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: None,
                    row_counts: None,
                    cte_measurements: Some(&cte_measurements),
                    warning_badges: None,
                    path: None,
                },
                dark,
            );

            let plain_runs = runs_in(&unmeasured, cte_rect);
            let measured_runs = runs_in(&measured, cte_rect);
            assert_eq!(
                measured_runs.len(),
                plain_runs.len() + 2,
                "dark={dark}: CTE measurement adds both estimated row count and schema chip glyph runs: plain={plain_runs:?}, measured={measured_runs:?}"
            );
            // Verify the two added runs sit on the meta row (above) and pills row (below)
            // without overlapping horizontally or vertically.
            let mut sorted = measured_runs;
            sorted.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)));
            // Expected rows inside CTE open card:
            // 0: stage pill, 1: title, 2: estimated row count, 3 & 4: SQL kind pill + schema chip
            assert_eq!(
                sorted.len(),
                5,
                "dark={dark}: unexpected run count {sorted:?}"
            );
            let (meta_run, kind_run, schema_run) = (sorted[2], sorted[3], sorted[4]);
            assert!(
                kind_run.1 - meta_run.1 >= CARD_META_HEIGHT,
                "dark={dark}: schema/kind row ({}) sits strictly below estimated row count ({})",
                kind_run.1,
                meta_run.1
            );
            assert!(
                (kind_run.1 - schema_run.1).abs() < 1.0 && schema_run.0 - kind_run.0 > 20.0,
                "dark={dark}: schema chip sits to the right of the SQL pill on the same row: kind={kind_run:?}, schema={schema_run:?}"
            );
        }
    }

    #[test]
    fn operator_and_shield_matches_keep_marked_edges_full_ink_at_full_and_scaled_detail() {
        use brightfield_protocol::graph::{Edge, Seam, SeamKind};

        let src_id = "file.demo.in.parquet".to_string();
        let mid_id = "file.demo.resolved.parquet".to_string();
        let sink_id = "file.demo.out.parquet".to_string();
        let mut nodes = BTreeMap::new();
        nodes.insert(
            src_id.clone(),
            AssetNode {
                id: src_id.clone(),
                kind: AssetKind::File,
                label: "in.parquet".to_string(),
                step: Some("fetch".to_string()),
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Acquire),
                group: None,
                kinds: vec![KindBadge::Http],
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        nodes.insert(
            mid_id.clone(),
            AssetNode {
                id: mid_id.clone(),
                kind: AssetKind::File,
                label: "resolved.parquet".to_string(),
                step: Some("resolve".to_string()),
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Model),
                group: None,
                kinds: vec![KindBadge::Splink],
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        nodes.insert(
            sink_id.clone(),
            AssetNode {
                id: sink_id.clone(),
                kind: AssetKind::Dataset,
                label: "out.parquet".to_string(),
                step: Some("export".to_string()),
                family_count: None,
                issue: None,
                stage: Some(ResolvedStage::Publish),
                group: None,
                kinds: vec![KindBadge::Parquet],
                plumbing_drawer: None,
                tile_steps: Vec::new(),
                tile_group_count: None,
            },
        );
        let mut seams = BTreeMap::new();
        seams.insert(
            "resolve".to_string(),
            Seam {
                step: "resolve".to_string(),
                index: 1,
                kind: SeamKind::Op {
                    name: "splink".to_string(),
                    version: "1".to_string(),
                },
                gate: false,
                description: None,
                stage: Some("model".to_string()),
                stage_authored: true,
                group: None,
                tags: Vec::new(),
                gate_target: None,
                command: None,
            },
        );
        seams.insert(
            "export".to_string(),
            Seam {
                step: "export".to_string(),
                index: 2,
                kind: SeamKind::Op {
                    name: "parquet_export".to_string(),
                    version: "1".to_string(),
                },
                gate: false,
                description: None,
                stage: Some("publish".to_string()),
                stage_authored: true,
                group: None,
                tags: Vec::new(),
                gate_target: None,
                command: None,
            },
        );
        let graph = AssetGraph {
            protocol: "demo".to_string(),
            nodes,
            seams,
            edges: vec![
                Edge {
                    from: src_id.clone(),
                    to: mid_id.clone(),
                    via: Some("resolve".to_string()),
                    shield: false,
                },
                Edge {
                    from: mid_id.clone(),
                    to: sink_id.clone(),
                    via: Some("export".to_string()),
                    shield: true,
                },
            ],
            first_producers: BTreeMap::new(),
        };
        let layout = compute_layout(&graph, &LayoutConfig::default());
        let status = BTreeMap::new();
        let step_marks = BTreeMap::new();

        let dim_count = |scene: &Scene| -> usize {
            scene
                .encoding()
                .draw_data
                .iter()
                .filter(|&&word| word == FILTER_DIM_ALPHA.to_bits())
                .count()
        };

        for dark in [false, true] {
            // Node-only filter on `mid` dims both edges and both other nodes (4 dimmed layers).
            let node_only = FilterMatches {
                active: true,
                visible_matches: BTreeSet::from([mid_id.clone()]),
                ..FilterMatches::default()
            };
            // `op:splink` keeps `resolve`'s marked edge full ink (3 dimmed layers).
            let op_match = FilterMatches {
                active: true,
                visible_matches: BTreeSet::from([mid_id.clone()]),
                matched_edge_steps: BTreeSet::from(["resolve".to_string()]),
                ..FilterMatches::default()
            };
            let mut s_node = Scene::new();
            render_asset_graph_with_marks(
                &mut s_node,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&node_only),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                dark,
            );
            let mut s_op = Scene::new();
            render_asset_graph_with_marks(
                &mut s_op,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&op_match),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                dark,
            );
            assert_eq!(
                dim_count(&s_op) + 1,
                dim_count(&s_node),
                "dark={dark}: matched operator edge must emit one fewer dimmed layer"
            );

            // Shield match on `sink` keeps the shielded `mid -> sink` edge full ink.
            let sink_only = FilterMatches {
                active: true,
                visible_matches: BTreeSet::from([sink_id.clone()]),
                ..FilterMatches::default()
            };
            let shield_match = FilterMatches {
                active: true,
                visible_matches: BTreeSet::from([sink_id.clone()]),
                matched_shield_targets: BTreeSet::from([sink_id.clone()]),
                ..FilterMatches::default()
            };
            let mut s_sink = Scene::new();
            render_asset_graph_with_marks(
                &mut s_sink,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&sink_only),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                dark,
            );
            let mut s_shield = Scene::new();
            render_asset_graph_with_marks(
                &mut s_shield,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&shield_match),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                dark,
            );
            assert_eq!(
                dim_count(&s_shield) + 1,
                dim_count(&s_sink),
                "dark={dark}: matched shield edge must emit one fewer dimmed layer"
            );

            // Scaled Names detail (`0.4`) also keeps matched operator edge at full ink.
            let mut scaled_node = Scene::new();
            detail::render_asset_graph_at_scale(
                &mut scaled_node,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&node_only),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                &[],
                0.4,
                dark,
            );
            let mut scaled_op = Scene::new();
            detail::render_asset_graph_at_scale(
                &mut scaled_op,
                &layout,
                &graph,
                &GraphMarks {
                    status: &status,
                    marks: &step_marks,
                    showing: None,
                    picked_step: None,
                    filter_matches: Some(&op_match),
                    row_counts: None,
                    cte_measurements: None,
                    warning_badges: None,
                    path: None,
                },
                &[],
                0.4,
                dark,
            );
            assert_ne!(
                scaled_op.encoding().draw_data,
                scaled_node.encoding().draw_data,
                "dark={dark}: scaled Names detail must paint matched operator edge at full ink"
            );
        }
    }

    #[test]
    fn table_and_internal_nodes_show_issue_badge_in_light_and_dark_and_none_without() {
        let single_graph = |kind: AssetKind, stage: Option<ResolvedStage>, issue: Option<&str>| {
            let id = "node.demo.item".to_string();
            let mut nodes = BTreeMap::new();
            nodes.insert(
                id.clone(),
                AssetNode {
                    id,
                    kind,
                    label: "orders".to_string(),
                    step: Some("shape".to_string()),
                    family_count: None,
                    issue: issue.map(str::to_string),
                    stage,
                    group: None,
                    kinds: Vec::new(),
                    plumbing_drawer: None,
                    tile_steps: Vec::new(),
                    tile_group_count: None,
                },
            );
            AssetGraph {
                protocol: "demo".to_string(),
                nodes,
                seams: BTreeMap::new(),
                edges: Vec::new(),
                first_producers: BTreeMap::new(),
            }
        };
        let render =
            |graph: &AssetGraph, warning_badges: Option<&BTreeMap<AssetId, String>>, dark: bool| {
                let layout = compute_layout(graph, &LayoutConfig::default());
                let mut scene = Scene::new();
                let empty_status = BTreeMap::new();
                let empty_marks = BTreeMap::new();
                render_asset_graph_with_marks(
                    &mut scene,
                    &layout,
                    graph,
                    &GraphMarks {
                        status: &empty_status,
                        marks: &empty_marks,
                        showing: None,
                        picked_step: None,
                        filter_matches: None,
                        row_counts: None,
                        cte_measurements: None,
                        warning_badges,
                        path: None,
                    },
                    dark,
                );
                (layout, scene)
            };
        let has_corner_badge_run = |scene: &Scene, rect: &brightfield_protocol::layout::Rect| {
            let (bx, by) = (rect.x + rect.width - 2.0, rect.y + 5.5);
            scene.encoding().resources.glyph_runs.iter().any(|run| {
                let t = run.transform.translation;
                (f64::from(t[0]) - bx).abs() < 4.0 && (f64::from(t[1]) - by).abs() < 1.5
            })
        };

        for kind in [AssetKind::Table, AssetKind::Internal, AssetKind::Opaque] {
            for stage in [None, Some(ResolvedStage::Shape)] {
                let healthy_graph = single_graph(kind, stage.clone(), None);
                let degraded_graph =
                    single_graph(kind, stage.clone(), Some("partial lineage: malformed CTE"));

                for dark in [false, true] {
                    let p = AssetInk::for_mode(dark);
                    let (healthy_layout, healthy_scene) = render(&healthy_graph, None, dark);
                    let (degraded_layout, degraded_scene) = render(&degraded_graph, None, dark);
                    let rect = &degraded_layout.positions["node.demo.item"];
                    let healthy_rect = &healthy_layout.positions["node.demo.item"];

                    assert!(
                        !healthy_scene.encoding().draw_data.contains(&packed(p.issue)),
                        "kind={kind:?} stage={stage:?} dark={dark}: healthy node must paint no issue ink"
                    );
                    assert!(
                        !has_corner_badge_run(&healthy_scene, healthy_rect),
                        "kind={kind:?} stage={stage:?} dark={dark}: healthy node must draw no corner badge glyph"
                    );
                    assert!(
                        degraded_scene
                            .encoding()
                            .draw_data
                            .contains(&packed(p.issue)),
                        "kind={kind:?} stage={stage:?} dark={dark}: degraded node must paint issue ink"
                    );
                    assert!(
                        degraded_scene
                            .encoding()
                            .draw_data
                            .contains(&packed(p.badge_glyph)),
                        "kind={kind:?} stage={stage:?} dark={dark}: degraded node must paint badge glyph ink"
                    );
                    assert!(
                        degraded_scene.encoding().path_data.len()
                            > healthy_scene.encoding().path_data.len(),
                        "kind={kind:?} stage={stage:?} dark={dark}: degraded node adds badge geometry"
                    );
                    assert_eq!(
                        degraded_scene.encoding().resources.glyph_runs.len(),
                        healthy_scene.encoding().resources.glyph_runs.len() + 1,
                        "kind={kind:?} stage={stage:?} dark={dark}: degraded node adds one '!' glyph run"
                    );
                    assert!(
                        has_corner_badge_run(&degraded_scene, rect),
                        "kind={kind:?} stage={stage:?} dark={dark}: degraded node places '!' badge at top-right corner"
                    );

                    // On open cards, a non-empty warning pill replaces the corner badge,
                    // while a blank/whitespace warning_badge falls back to the corner badge.
                    if stage.is_some() {
                        let non_empty =
                            BTreeMap::from([("node.demo.item".to_string(), "1 warn".to_string())]);
                        let (_, pill_scene) = render(&degraded_graph, Some(&non_empty), dark);
                        assert!(
                            pill_scene.encoding().draw_data.contains(&packed(p.issue)),
                            "kind={kind:?} dark={dark}: warning pill paints issue ink"
                        );
                        assert!(
                            !has_corner_badge_run(&pill_scene, rect),
                            "kind={kind:?} dark={dark}: non-empty warning pill avoids doubling corner badge"
                        );
                        assert_eq!(
                            pill_scene.encoding().resources.glyph_runs.len(),
                            healthy_scene.encoding().resources.glyph_runs.len() + 1,
                            "kind={kind:?} dark={dark}: warning pill adds one glyph run"
                        );

                        let blank =
                            BTreeMap::from([("node.demo.item".to_string(), "   ".to_string())]);
                        let (_, blank_scene) = render(&degraded_graph, Some(&blank), dark);
                        assert!(
                            blank_scene.encoding().draw_data.contains(&packed(p.issue)),
                            "kind={kind:?} dark={dark}: blank warning_badge falls back to corner badge"
                        );
                        assert!(
                            has_corner_badge_run(&blank_scene, rect),
                            "kind={kind:?} dark={dark}: blank warning_badge draws corner '!' badge"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn partially_parsed_sql_badges_table_and_internal_keeps_chips_and_inspector_issue() {
        use brightfield_protocol::panel::inspector_for;

        let yaml = r"
name: partial_demo
steps:
  - name: broken
    sql: models/broken.sql
  - name: clean
    sql: models/clean.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "broken".to_string(),
            Ok(
                "CREATE TABLE staged AS WITH good AS (SELECT * FROM raw_a), \
                 bad AS (SELEC broken FORM here) SELECT * FROM good, bad;\n\
                 CREATE TABLE final_out AS WITH good AS (SELECT * FROM staged), \
                 bad AS (SELEC broken FORM here) SELECT * FROM good, bad;"
                    .to_string(),
            ),
        );
        sources.insert(
            "clean".to_string(),
            Ok("CREATE TABLE clean_staged AS SELECT * FROM raw_b;\n\
                 CREATE TABLE clean_out AS SELECT * FROM clean_staged;"
                .to_string()),
        );
        let graph = build_graph(&manifest, &sources);

        let degraded_internal_id = "stmt.partial_demo.broken#0".to_string();
        let degraded_table_id = "asset.partial_demo.final_out".to_string();
        let chip_internal_id = "stmt.partial_demo.broken#0!partial".to_string();
        let chip_table_id = "stmt.partial_demo.broken#1!partial".to_string();
        let healthy_internal_id = "stmt.partial_demo.clean#0".to_string();
        let healthy_table_id = "asset.partial_demo.clean_out".to_string();

        assert_eq!(graph.nodes[&degraded_internal_id].kind, AssetKind::Internal);
        assert_eq!(graph.nodes[&degraded_table_id].kind, AssetKind::Table);
        assert_eq!(graph.nodes[&chip_internal_id].kind, AssetKind::Opaque);
        assert_eq!(graph.nodes[&chip_table_id].kind, AssetKind::Opaque);
        assert_eq!(graph.nodes[&healthy_internal_id].kind, AssetKind::Internal);
        assert_eq!(graph.nodes[&healthy_table_id].kind, AssetKind::Table);

        // Compensating chips stay wired into their degraded Internal and Table targets.
        assert!(graph
            .edges
            .iter()
            .any(|e| e.from == chip_internal_id && e.to == degraded_internal_id));
        assert!(graph
            .edges
            .iter()
            .any(|e| e.from == chip_table_id && e.to == degraded_table_id));

        // Inspector facts keep the issue text on both degraded nodes and compensating chips,
        // and carry none on the healthy Table and Internal nodes.
        let empty_assets = BTreeMap::new();
        let empty_steps = BTreeMap::new();
        let empty_statuses = BTreeMap::new();
        for id in [
            &degraded_internal_id,
            &degraded_table_id,
            &chip_internal_id,
            &chip_table_id,
        ] {
            let facts = inspector_for(
                &graph,
                &empty_assets,
                &empty_steps,
                &empty_statuses,
                Some(id),
            );
            assert!(
                facts
                    .issue
                    .as_deref()
                    .is_some_and(|i| i.starts_with("partial lineage:")),
                "{id}: inspector must carry partial lineage issue text, got {:?}",
                facts.issue
            );
        }
        for id in [&healthy_internal_id, &healthy_table_id] {
            let facts = inspector_for(
                &graph,
                &empty_assets,
                &empty_steps,
                &empty_statuses,
                Some(id),
            );
            assert_eq!(facts.issue, None, "{id}: healthy node has no issue");
        }

        // Render both compact and open-card forms in light and dark mode and verify
        // the corner '!' badge is drawn on the degraded Table, degraded Internal,
        // and compensating chips, and absent on the healthy Table and Internal nodes.
        let mut classified = graph.clone();
        for node in classified.nodes.values_mut() {
            node.stage = Some(ResolvedStage::Shape);
        }
        for (variant, g) in [("compact", &graph), ("open_card", &classified)] {
            let layout = compute_layout(g, &LayoutConfig::default());
            for dark in [false, true] {
                let mut scene = Scene::new();
                render_asset_graph(&mut scene, &layout, g, dark);
                let has_corner_badge = |id: &AssetId| {
                    let rect = &layout.positions[id];
                    let (bx, by) = (rect.x + rect.width - 2.0, rect.y + 5.5);
                    scene.encoding().resources.glyph_runs.iter().any(|run| {
                        let t = run.transform.translation;
                        (f64::from(t[0]) - bx).abs() < 4.0 && (f64::from(t[1]) - by).abs() < 1.5
                    })
                };
                for id in [
                    &degraded_internal_id,
                    &degraded_table_id,
                    &chip_internal_id,
                    &chip_table_id,
                ] {
                    assert!(
                        has_corner_badge(id),
                        "{variant} dark={dark}: {id} must draw its top-right issue badge"
                    );
                }
                for id in [&healthy_internal_id, &healthy_table_id] {
                    assert!(
                        !has_corner_badge(id),
                        "{variant} dark={dark}: healthy {id} must draw no issue badge"
                    );
                }
            }
        }
    }
}
