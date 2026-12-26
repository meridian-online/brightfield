//! Graph canvas quick-chip filter header, 1-click contextual lineage strip, and
//! compact Spine filter strip (when the canvas holds a view other than Graph).
//!
//! Colours, radii, heights, and gaps come from `meridian_design::semantic`
//! (`stages.custom`, `Role::Warning`, `surfaces`, `borders`, `text`, `tabs`) and
//! the spacing/control ladders. Layouts stay bounded within their available
//! width without registering off-screen hit rects
//! (`narrow_viewports_bound_filter_bar_and_spine_filter_strip_without_overflow`).

use std::collections::BTreeSet;

use brightfield_protocol::filter::{
    evaluate_filter, step_matches_filter, FilterState, LineageDirection,
};
use brightfield_protocol::graph::AssetId;
use brightfield_protocol::stage::{KindBadge, ResolvedStage};
use brightfield_workbench::chrome::{self, NamedControl};
use meridian_design::{control, radius, semantic, spacing, Role};

use crate::design::Mode;

use super::{caption_font, ProtocolDoc, ProtocolInputs, ProtocolModel};

/// Minimum width required to mount the single-line search input cleanly.
pub(crate) const MIN_SEARCH_WIDTH: f32 = 60.0;

/// Maximum width of the search input in the Graph filter header.
const MAX_SEARCH_WIDTH: f32 = 200.0;

/// Minimum chip width allowed before suppressing a clipped chip at ultra-narrow widths.
const MIN_CHIP_WIDTH: f32 = 16.0;

/// Hover tooltip on the Graph and Spine filter inputs explaining selector syntax.
const SELECTOR_SEARCH_HOVER: &str = "Filter by name, or use selectors: +name+ (lineage), N+name+M (hops), @name, op:name, step:, stage:, group:, tag:, kind:, status:, * wildcards, space (union), comma (intersection).";

/// Stable egui widget id for the Graph canvas filter search input.
#[must_use]
pub(crate) fn graph_filter_search_id() -> egui::Id {
    egui::Id::new("protocol-graph-filter-search")
}

/// Stable egui widget id for the compact Spine filter search input.
#[must_use]
pub(crate) fn spine_filter_search_id() -> egui::Id {
    egui::Id::new("protocol-spine-filter-search")
}

/// Drawn geometry and controls of the Graph canvas filter header on the last frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterBarDrawn {
    /// Overall bounding rect of the filter header band.
    pub rect: egui::Rect,
    /// Search input rect, when mounted (`None` if width was too narrow).
    pub search_rect: Option<egui::Rect>,
    /// Stage quick-chip rects in draw order: `(stage_opt, label, rect)` where `None` is `"All"`.
    pub stage_chips: Vec<(Option<ResolvedStage>, String, egui::Rect)>,
    /// Warnings / failures toggle chip label and rect, when drawn.
    pub warnings_chip: Option<(String, egui::Rect)>,
    /// Whether Row 2 (Kind chips) was rendered (`false` when `<= 1` distinct `KindBadge`).
    pub kind_row_shown: bool,
    /// Kind quick-chip rects in draw order: `(kind_opt, label, rect)` where `None` is `"All"`.
    pub kind_chips: Vec<(Option<KindBadge>, String, egui::Rect)>,
    /// Whether the contextual lineage strip was rendered.
    pub lineage_strip_shown: bool,
    /// Selected (or lineage-anchored) node label shown in the lineage strip.
    pub lineage_target_label: Option<String>,
    /// Lineage focus buttons in draw order: `Upstream`, `Downstream`, `Both`, `Show all`.
    pub lineage_buttons: Vec<(Option<LineageDirection>, String, egui::Rect)>,
    /// Clear button rect, when drawn.
    pub clear_button: Option<egui::Rect>,
    /// Inline warning notice drawn for an invalid or unresolvable selector, when shown.
    pub selector_notice: Option<(String, egui::Rect)>,
    /// Interactive click controls rendered inside the filter bar, for `named_controls`.
    pub controls: Vec<NamedControl>,
}

/// Drawn geometry of the compact Spine filter toggle and inline filter strip
/// (shown in the Spine header when `CanvasHolds::Graph` is not active).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpineFilterDrawn {
    /// Rect of the compact `"Filter"` toggle chip in the Spine header, when drawn.
    pub toggle_chip: Option<egui::Rect>,
    /// Whether the compact Spine filter strip is currently expanded.
    pub expanded: bool,
    /// Search input rect inside the expanded Spine filter strip, when mounted.
    pub search_rect: Option<egui::Rect>,
    /// Stage quick chips inside the expanded Spine filter strip.
    pub stage_chips: Vec<(Option<ResolvedStage>, String, egui::Rect)>,
    /// Kind quick chips inside the expanded Spine filter strip (empty when `<= 1` kind).
    pub kind_chips: Vec<(Option<KindBadge>, String, egui::Rect)>,
    /// Warnings toggle chip label and rect inside the expanded Spine filter strip.
    pub warnings_chip: Option<(String, egui::Rect)>,
    /// Clear button rect, when drawn.
    pub clear_button: Option<egui::Rect>,
    /// Inline warning notice drawn for an invalid or unresolvable selector, when shown.
    pub selector_notice: Option<(String, egui::Rect)>,
    /// Interactive click controls rendered by the Spine filter toggle/strip, for `named_controls`.
    pub controls: Vec<NamedControl>,
}

/// Distinct stages present in `doc.model.folded.bands`, preserving the
/// Protocol's topological band order (deduplicated on first appearance).
fn present_stages(doc: &ProtocolDoc) -> Vec<ResolvedStage> {
    let mut seen: BTreeSet<ResolvedStage> = BTreeSet::new();
    let mut ordered = Vec::new();
    for band in &doc.model.folded.bands {
        if seen.insert(band.stage.clone()) {
            ordered.push(band.stage.clone());
        }
    }
    ordered
}

/// Distinct `KindBadge`s present across nodes and steps of the Protocol, in canonical order.
fn present_kinds(doc: &ProtocolDoc) -> Vec<KindBadge> {
    let mut set: BTreeSet<KindBadge> = BTreeSet::new();
    for kinds in doc.model.folded.classification.node_kinds.values() {
        set.extend(kinds.iter().copied());
    }
    for kinds in doc.model.folded.classification.step_kinds.values() {
        set.extend(kinds.iter().copied());
    }
    set.into_iter().collect()
}

/// Count of distinct items highlighted when the `Warnings` filter is enabled:
/// matched full-graph asset nodes plus each matching nodeless warning or failed
/// step whose warned item, target node or drawer anchor is not already matched
/// in `matched_full_nodes`, so no item is counted twice.
pub(super) fn warning_count(model: &ProtocolModel) -> usize {
    let maps = model.filter_signal_maps();
    let signals = maps.signals(&model.statuses);
    let filter = FilterState {
        warnings_only: true,
        ..FilterState::default()
    };
    let graph = model.full_graph();
    let matches = evaluate_filter(graph, &model.folded, &signals, &filter);

    let mut mapped_steps: BTreeSet<&str> = BTreeSet::new();
    for (nid, node) in &graph.nodes {
        if let Some(step) = node.step.as_deref() {
            mapped_steps.insert(step);
        }
        if let Some(step) = graph.earliest_producer(nid) {
            mapped_steps.insert(step);
        }
    }
    let unmapped_nodeless = graph
        .seams
        .iter()
        .filter(|(step_id, seam)| {
            if mapped_steps.contains(step_id.as_str()) {
                return false;
            }
            if !step_matches_filter(graph, &model.folded, &signals, &filter, &matches, step_id) {
                return false;
            }
            if let Some(items) = signals.only_one_item_warnings(step_id) {
                return items.is_disjoint(&matches.matched_full_nodes);
            }
            let mapped_to_node = seam
                .gate_target
                .as_ref()
                .is_some_and(|t| matches.matched_full_nodes.contains(t))
                || model
                    .folded
                    .classification
                    .step_to_drawer_anchor
                    .get(step_id.as_str())
                    .is_some_and(|a| matches.matched_full_nodes.contains(a))
                || graph.edges.iter().any(|e| {
                    e.via.as_deref() == Some(step_id.as_str())
                        && matches.matched_full_nodes.contains(&e.from)
                });
            !mapped_to_node
        })
        .count();

    matches.matched_full_nodes.len() + unmapped_nodeless
}

/// Exact non-wrapping height of the Graph canvas filter header at boot for
/// `inputs`, used by [`crate::window::Boot::window_size`] so the window fits
/// the resting DAG below the header without scrolling.
#[must_use]
pub fn graph_filter_header_boot_height(inputs: &ProtocolInputs) -> f32 {
    let folded = inputs.resting_folded_graph();
    let mut kinds: BTreeSet<KindBadge> = BTreeSet::new();
    for ks in folded.classification.node_kinds.values() {
        kinds.extend(ks.iter().copied());
    }
    for ks in folded.classification.step_kinds.values() {
        kinds.extend(ks.iter().copied());
    }
    let has_kind_row = kinds.len() > 1;
    // Manifest Protocols boot with the first nav cursor selected, which opens
    // the contextual lineage strip; single-file drops boot with `pick = None`.
    let has_lineage_row = inputs.source.is_none() && !folded.graph.nodes.is_empty();
    let bands = 1usize + usize::from(has_kind_row) + usize::from(has_lineage_row);
    2.0 * spacing::SPACE_2
        + (bands as f32) * control::HEIGHT_XS
        + (bands.saturating_sub(1) as f32) * spacing::SPACE_2
}

#[derive(Clone, Copy)]
struct ChipStyle {
    fill: Option<egui::Color32>,
    border: egui::Color32,
    text: egui::Color32,
}

fn neutral_chip_style(active: bool, mode: Mode) -> ChipStyle {
    let sem = semantic(mode.is_dark());
    if active {
        ChipStyle {
            fill: Some(chrome::colour(sem.tabs.active_background)),
            border: chrome::colour(sem.borders.default_),
            text: chrome::colour(sem.tabs.active_foreground),
        }
    } else {
        ChipStyle {
            fill: None,
            border: chrome::colour(sem.borders.subtle),
            text: chrome::colour(sem.tabs.foreground),
        }
    }
}

fn stage_chip_style(active: bool, mode: Mode) -> ChipStyle {
    let sem = semantic(mode.is_dark());
    let token = sem.stages.custom;
    if active {
        ChipStyle {
            fill: Some(chrome::colour(token.background)),
            border: chrome::colour(sem.borders.default_),
            text: chrome::colour(token.foreground),
        }
    } else {
        ChipStyle {
            fill: None,
            border: chrome::colour(token.border),
            text: chrome::colour(sem.tabs.foreground),
        }
    }
}

fn warning_chip_style(active: bool, has_warnings: bool, mode: Mode) -> ChipStyle {
    let sem = semantic(mode.is_dark());
    let warn = sem.role(Role::Warning);
    if active {
        ChipStyle {
            fill: Some(chrome::colour(warn.background.base)),
            border: chrome::colour(warn.border.base),
            text: chrome::colour(warn.foreground.base),
        }
    } else if has_warnings {
        ChipStyle {
            fill: None,
            border: chrome::colour(warn.border.base),
            text: chrome::colour(sem.text.primary),
        }
    } else {
        ChipStyle {
            fill: None,
            border: chrome::colour(sem.borders.subtle),
            text: chrome::colour(sem.tabs.foreground),
        }
    }
}

/// Wrapping cursor for placing chips inside a bounded horizontal strip without
/// ever overflowing `right` or registering clipped off-screen hit rects.
struct ChipPlacer {
    left: f32,
    right: f32,
    cursor_x: f32,
    cursor_y: f32,
    row_h: f32,
    gap_x: f32,
    gap_y: f32,
}

impl ChipPlacer {
    fn new(left: f32, right: f32, top: f32) -> Self {
        Self {
            left,
            right,
            cursor_x: left,
            cursor_y: top,
            row_h: control::HEIGHT_XS,
            gap_x: spacing::SPACE_2,
            gap_y: spacing::SPACE_1,
        }
    }

    fn next_rect(&mut self, width: f32) -> Option<egui::Rect> {
        let avail_total = (self.right - self.left).max(0.0);
        if avail_total < MIN_CHIP_WIDTH {
            return None;
        }
        let clamped_w = width.min(avail_total);
        if self.cursor_x > self.left && self.cursor_x + clamped_w > self.right + 0.5 {
            self.cursor_x = self.left;
            self.cursor_y += self.row_h + self.gap_y;
        }
        let rect = egui::Rect::from_min_size(
            egui::pos2(self.cursor_x, self.cursor_y),
            egui::vec2(clamped_w, self.row_h),
        );
        self.cursor_x = rect.right() + self.gap_x;
        Some(rect)
    }

    fn bottom(&self) -> f32 {
        self.cursor_y + self.row_h
    }
}

struct ChipSpec<'a> {
    id: egui::Id,
    rect: egui::Rect,
    label: &'a str,
    style: ChipStyle,
    hover: &'a str,
}

fn paint_chip(
    ui: &mut egui::Ui,
    spec: ChipSpec<'_>,
    controls: &mut Vec<NamedControl>,
) -> Option<(egui::Rect, bool)> {
    let clip = ui.clip_rect();
    if spec.rect.width() < MIN_CHIP_WIDTH || !clip.intersects(spec.rect) {
        return None;
    }
    let resp = ui
        .interact(spec.rect, spec.id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(spec.hover);
    if !resp.interact_rect.is_positive() {
        return None;
    }
    let painter = ui.painter();
    if let Some(fill) = spec.style.fill {
        painter.rect_filled(spec.rect, radius::CHIP, fill);
    }
    painter.rect_stroke(
        spec.rect,
        radius::CHIP,
        egui::Stroke::new(control::HAIRLINE, spec.style.border),
        egui::StrokeKind::Inside,
    );
    let clipped_painter = painter.with_clip_rect(spec.rect.intersect(clip));
    clipped_painter.text(
        spec.rect.center(),
        egui::Align2::CENTER_CENTER,
        spec.label,
        caption_font(),
        spec.style.text,
    );
    controls.push(NamedControl::labelled(resp.interact_rect, spec.label));
    Some((resp.interact_rect, resp.clicked()))
}

fn measure_text_width(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
        .size()
        .x
        .ceil()
}

/// Paint a bounded inline warning notice inside `rect` for an invalid or
/// unresolvable selector, clipping cleanly at narrow viewports and showing the
/// full message on hover.
fn paint_selector_notice(
    ui: &mut egui::Ui,
    id: egui::Id,
    rect: egui::Rect,
    message: &str,
    mode: Mode,
) -> Option<egui::Rect> {
    let clip = ui.clip_rect();
    if rect.width() < MIN_CHIP_WIDTH || !clip.intersects(rect) {
        return None;
    }
    let visible = rect.intersect(clip);
    if !visible.is_positive() {
        return None;
    }
    let sem = semantic(mode.is_dark());
    let warn = sem.role(Role::Warning);
    let _ = ui
        .interact(visible, id, egui::Sense::hover())
        .on_hover_text(message);
    let painter = ui.painter();
    painter.rect_filled(rect, radius::CONTROL, chrome::colour(warn.background.base));
    painter.rect_stroke(
        rect,
        radius::CONTROL,
        egui::Stroke::new(control::HAIRLINE, chrome::colour(warn.border.base)),
        egui::StrokeKind::Inside,
    );
    let text_clip = rect
        .shrink2(egui::vec2(spacing::SPACE_2, 0.0))
        .intersect(clip);
    if text_clip.is_positive() {
        painter.with_clip_rect(text_clip).text(
            egui::pos2(text_clip.left(), rect.center().y),
            egui::Align2::LEFT_CENTER,
            message,
            caption_font(),
            chrome::colour(warn.foreground.base),
        );
    }
    Some(visible)
}

/// Draw a single non-wrapping horizontal row of chips inside `row_rect`,
/// scrolling horizontally if the chips exceed `row_rect.width()` so the header
/// height stays constant and clipped chips register no off-screen hit rects
/// (`narrow_viewports_bound_filter_bar_and_spine_filter_strip_without_overflow`).
fn horizontal_chip_band(
    ui: &mut egui::Ui,
    id_salt: &str,
    row_rect: egui::Rect,
    content_width: f32,
    draw: impl FnOnce(&mut egui::Ui, egui::Rect),
) {
    if row_rect.width() < MIN_CHIP_WIDTH || !ui.clip_rect().intersects(row_rect) {
        return;
    }
    let mut band_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    band_ui.shrink_clip_rect(row_rect);
    egui::ScrollArea::horizontal()
        .id_salt(id_salt)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .show(&mut band_ui, |ui| {
            let w = content_width.max(row_rect.width());
            let (inner_rect, _) =
                ui.allocate_exact_size(egui::vec2(w, row_rect.height()), egui::Sense::hover());
            draw(ui, inner_rect);
        });
}

/// Draw the Graph canvas quick-chip filter header directly inside the Graph
/// canvas top band, recording drawn geometry on `doc.filter_bar_drawn` and
/// returning the exact vertical height consumed in logical points.
pub(crate) fn draw_graph_filter_header(
    ui: &mut egui::Ui,
    doc: &mut ProtocolDoc,
    mode: Mode,
) -> f32 {
    let search_id = graph_filter_search_id();
    let max_rect = ui.max_rect();
    let pad_x = spacing::SPACE_4;
    let pad_y = spacing::SPACE_2;
    let row_h = control::HEIGHT_XS;
    let gap_x = spacing::SPACE_2;
    let inner_left = max_rect.left() + pad_x;
    let inner_right = (max_rect.right() - pad_x).max(inner_left);
    let inner_w = inner_right - inner_left;

    // When the canvas is too narrow to mount the search input cleanly, clear
    // search focus so bare keys are never swallowed by a hidden field.
    if inner_w < MIN_SEARCH_WIDTH {
        doc.model.filter_search_focused = false;
        if ui.ctx().memory(|m| m.has_focus(search_id)) {
            ui.ctx().memory_mut(|m| m.surrender_focus(search_id));
        }
        doc.filter_bar_drawn = None;
        return 0.0;
    }

    let sem = semantic(mode.is_dark());
    let font = caption_font();
    let stages = present_stages(doc);
    let kinds = present_kinds(doc);
    let show_kind_row = kinds.len() > 1;
    let warn_count = warning_count(&doc.model);

    let lineage_target: Option<AssetId> = doc
        .model
        .selected()
        .cloned()
        .or_else(|| doc.model.filter.lineage_anchor.clone());
    let lineage_label = lineage_target
        .as_ref()
        .map(|id| doc.model.label_of(id).unwrap_or(id).to_string());

    let mut drawn = FilterBarDrawn {
        rect: egui::Rect::NOTHING,
        search_rect: None,
        stage_chips: Vec::new(),
        warnings_chip: None,
        kind_row_shown: show_kind_row,
        kind_chips: Vec::new(),
        lineage_strip_shown: lineage_target.is_some(),
        lineage_target_label: lineage_label.clone(),
        lineage_buttons: Vec::new(),
        clear_button: None,
        selector_notice: None,
        controls: Vec::new(),
    };

    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let mut y = max_rect.top() + pad_y;

    // ---- Row 1: Search input + Stage quick chips + Warnings / failures chip ----
    let search_w = (inner_w * 0.28)
        .clamp(MIN_SEARCH_WIDTH, MAX_SEARCH_WIDTH)
        .min(inner_w);
    let search_rect =
        egui::Rect::from_min_size(egui::pos2(inner_left, y), egui::vec2(search_w, row_h));
    if ui.clip_rect().intersects(search_rect) {
        let mut query = doc.model.filter.query.clone();
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(search_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.set_clip_rect(search_rect.intersect(ui.clip_rect()));
        let resp = child
            .add(
                egui::TextEdit::singleline(&mut query)
                    .id(search_id)
                    .font(font.clone())
                    .hint_text("Find step or table...")
                    .desired_width(search_rect.width()),
            )
            .on_hover_text(SELECTOR_SEARCH_HOVER);
        if doc.model.filter_matches.selector_issue.is_some() {
            let warn = sem.role(Role::Warning);
            ui.painter().rect_stroke(
                search_rect,
                radius::CONTROL,
                egui::Stroke::new(control::HAIRLINE, chrome::colour(warn.border.base)),
                egui::StrokeKind::Inside,
            );
        }
        if resp.lost_focus() {
            doc.model.filter_search_focused = false;
        } else if resp.gained_focus() {
            doc.model.filter_search_focused = true;
        } else if doc.model.filter_search_focused && !resp.has_focus() {
            resp.request_focus();
        } else if !doc.model.filter_search_focused && resp.has_focus() {
            resp.surrender_focus();
        }
        if resp.changed() {
            doc.model.set_filter_query(query);
            ui.ctx().request_repaint();
        }
        drawn.search_rect = Some(search_rect);
    } else {
        doc.model.filter_search_focused = false;
        if ui.ctx().memory(|m| m.has_focus(search_id)) {
            ui.ctx().memory_mut(|m| m.surrender_focus(search_id));
        }
    }

    let warn_label = if warn_count > 0 {
        format!("Warnings ({warn_count})")
    } else {
        "Warnings".to_string()
    };
    let show_row1_clear = lineage_target.is_none() && doc.model.has_active_filter();
    let all_stage_w = chrome::chip_width(ui, "All", font.clone());
    let stage_items: Vec<(ResolvedStage, String, f32)> = stages
        .iter()
        .map(|s| {
            let label = s.display_label().into_owned();
            let w = chrome::chip_width(ui, &label, font.clone());
            (s.clone(), label, w)
        })
        .collect();
    let warn_w = chrome::chip_width(ui, &warn_label, font.clone());
    let clear_w = chrome::chip_width(ui, "Clear", font.clone());

    let mut row1_content_w = all_stage_w + gap_x + warn_w;
    for (_, _, w) in &stage_items {
        row1_content_w += *w + gap_x;
    }
    if show_row1_clear {
        row1_content_w += clear_w + gap_x;
    }

    let mut next_stage: Option<Option<ResolvedStage>> = None;
    let mut toggle_warnings = false;
    let mut clear_clicked = false;
    let chips_left = (search_rect.right() + gap_x).min(inner_right);
    let row1_chips_rect = egui::Rect::from_min_max(
        egui::pos2(chips_left, y),
        egui::pos2(inner_right, y + row_h),
    );
    let active_stage = doc.model.filter.stage.clone();
    let warnings_only = doc.model.filter.warnings_only;
    horizontal_chip_band(
        ui,
        "graph-filter-row1",
        row1_chips_rect,
        row1_content_w,
        |ui, inner| {
            let mut x = inner.left();
            let rect = egui::Rect::from_min_size(
                egui::pos2(x, inner.top()),
                egui::vec2(all_stage_w, row_h),
            );
            if let Some((hit, clicked)) = paint_chip(
                ui,
                ChipSpec {
                    id: ui.id().with("graph-stage-all"),
                    rect,
                    label: "All",
                    style: neutral_chip_style(active_stage.is_none(), mode),
                    hover: "Show all stages",
                },
                &mut drawn.controls,
            ) {
                drawn.stage_chips.push((None, "All".to_string(), hit));
                if clicked {
                    next_stage = Some(None);
                }
            }
            x += all_stage_w + gap_x;

            for (stage, label, w) in &stage_items {
                let rect =
                    egui::Rect::from_min_size(egui::pos2(x, inner.top()), egui::vec2(*w, row_h));
                let active = active_stage.as_ref() == Some(stage);
                let hover = format!("Filter to the {label} stage");
                if let Some((hit, clicked)) = paint_chip(
                    ui,
                    ChipSpec {
                        id: ui.id().with(("graph-stage", stage.palette_key())),
                        rect,
                        label,
                        style: stage_chip_style(active, mode),
                        hover: &hover,
                    },
                    &mut drawn.controls,
                ) {
                    drawn
                        .stage_chips
                        .push((Some(stage.clone()), label.clone(), hit));
                    if clicked {
                        next_stage = Some(if active { None } else { Some(stage.clone()) });
                    }
                }
                x += *w + gap_x;
            }

            let rect =
                egui::Rect::from_min_size(egui::pos2(x, inner.top()), egui::vec2(warn_w, row_h));
            if let Some((hit, clicked)) = paint_chip(
                ui,
                ChipSpec {
                    id: ui.id().with("graph-filter-warnings"),
                    rect,
                    label: &warn_label,
                    style: warning_chip_style(warnings_only, warn_count > 0, mode),
                    hover:
                        "Show only steps and assets with warnings, failures, or quarantined rows",
                },
                &mut drawn.controls,
            ) {
                drawn.warnings_chip = Some((warn_label.clone(), hit));
                if clicked {
                    toggle_warnings = true;
                }
            }
            x += warn_w + gap_x;

            if show_row1_clear {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(x, inner.top()),
                    egui::vec2(clear_w, row_h),
                );
                if let Some((hit, clicked)) = paint_chip(
                    ui,
                    ChipSpec {
                        id: ui.id().with("graph-filter-clear-row1"),
                        rect,
                        label: "Clear",
                        style: neutral_chip_style(false, mode),
                        hover: "Clear all active graph filters",
                    },
                    &mut drawn.controls,
                ) {
                    drawn.clear_button = Some(hit);
                    if clicked {
                        clear_clicked = true;
                    }
                }
            }
        },
    );
    y += row_h;

    // ---- Row 2: Kind quick chips (hidden when <= 1 distinct KindBadge) ----
    let mut next_kind: Option<Option<KindBadge>> = None;
    if show_kind_row {
        y += spacing::SPACE_2;
        let all_kind_w = chrome::chip_width(ui, "All kinds", font.clone());
        let kind_items: Vec<(KindBadge, &'static str, f32)> = kinds
            .iter()
            .map(|&k| {
                let label = k.label();
                (k, label, chrome::chip_width(ui, label, font.clone()))
            })
            .collect();
        let mut row2_content_w = all_kind_w;
        for (_, _, w) in &kind_items {
            row2_content_w += gap_x + *w;
        }
        let row2_rect = egui::Rect::from_min_max(
            egui::pos2(inner_left, y),
            egui::pos2(inner_right, y + row_h),
        );
        let active_kind = doc.model.filter.kind;
        horizontal_chip_band(
            ui,
            "graph-filter-row2",
            row2_rect,
            row2_content_w,
            |ui, inner| {
                let mut x = inner.left();
                let rect = egui::Rect::from_min_size(
                    egui::pos2(x, inner.top()),
                    egui::vec2(all_kind_w, row_h),
                );
                if let Some((hit, clicked)) = paint_chip(
                    ui,
                    ChipSpec {
                        id: ui.id().with("graph-kind-all"),
                        rect,
                        label: "All kinds",
                        style: neutral_chip_style(active_kind.is_none(), mode),
                        hover: "Show all asset and operator kinds",
                    },
                    &mut drawn.controls,
                ) {
                    drawn.kind_chips.push((None, "All kinds".to_string(), hit));
                    if clicked {
                        next_kind = Some(None);
                    }
                }
                x += all_kind_w + gap_x;

                for (kind, label, w) in &kind_items {
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(x, inner.top()),
                        egui::vec2(*w, row_h),
                    );
                    let active = active_kind == Some(*kind);
                    let hover = format!("Filter to {label} steps and assets");
                    if let Some((hit, clicked)) = paint_chip(
                        ui,
                        ChipSpec {
                            id: ui.id().with(("graph-kind", *label)),
                            rect,
                            label,
                            style: neutral_chip_style(active, mode),
                            hover: &hover,
                        },
                        &mut drawn.controls,
                    ) {
                        drawn
                            .kind_chips
                            .push((Some(*kind), (*label).to_string(), hit));
                        if clicked {
                            next_kind = Some(if active { None } else { Some(*kind) });
                        }
                    }
                    x += *w + gap_x;
                }
            },
        );
        y += row_h;
    }

    // ---- Contextual lineage strip (when a node is selected or anchored) ----
    let mut next_lineage: Option<(Option<AssetId>, Option<LineageDirection>)> = None;
    if let (Some(target_id), Some(target_name)) = (&lineage_target, &lineage_label) {
        y += spacing::SPACE_2;
        let prefix = format!("Selected: {target_name} \u{b7} Lineage focus:");
        let prefix_w = measure_text_width(ui, &prefix, font.clone());
        let buttons: [(Option<LineageDirection>, &str, &str); 4] = [
            (
                Some(LineageDirection::Upstream),
                "Upstream",
                "Highlight upstream ancestors feeding the selected node",
            ),
            (
                Some(LineageDirection::Downstream),
                "Downstream",
                "Highlight downstream descendants fed by the selected node",
            ),
            (
                Some(LineageDirection::Both),
                "Both",
                "Highlight both upstream ancestors and downstream descendants",
            ),
            (
                None,
                "Show all",
                "Clear lineage focus while keeping other filters",
            ),
        ];
        let btn_items: Vec<(Option<LineageDirection>, &str, &str, f32)> = buttons
            .into_iter()
            .map(|(dir, label, hover)| {
                (
                    dir,
                    label,
                    hover,
                    chrome::chip_width(ui, label, font.clone()),
                )
            })
            .collect();
        let has_active_filter = doc.model.has_active_filter();
        let mut row3_content_w = prefix_w;
        for (_, _, _, w) in &btn_items {
            row3_content_w += gap_x + *w;
        }
        if has_active_filter {
            row3_content_w += gap_x + clear_w;
        }
        let row3_rect = egui::Rect::from_min_max(
            egui::pos2(inner_left, y),
            egui::pos2(inner_right, y + row_h),
        );
        let anchored_here = doc.model.filter.lineage_anchor.as_ref() == Some(target_id);
        let lineage_dir = doc.model.filter.lineage_dir;
        let lineage_anchor_none = doc.model.filter.lineage_anchor.is_none();
        horizontal_chip_band(
            ui,
            "graph-filter-lineage",
            row3_rect,
            row3_content_w,
            |ui, inner| {
                let mut x = inner.left();
                let label_rect = egui::Rect::from_min_size(
                    egui::pos2(x, inner.top()),
                    egui::vec2(prefix_w, row_h),
                );
                let clip = label_rect.intersect(ui.clip_rect());
                if clip.is_positive() {
                    ui.painter().with_clip_rect(clip).text(
                        egui::pos2(label_rect.left(), label_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &prefix,
                        font.clone(),
                        chrome::colour(sem.text.secondary),
                    );
                }
                x += prefix_w + gap_x;

                for (dir, label, hover, w) in &btn_items {
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(x, inner.top()),
                        egui::vec2(*w, row_h),
                    );
                    let active = match dir {
                        Some(LineageDirection::Upstream) => {
                            anchored_here && lineage_dir == Some(LineageDirection::Upstream)
                        }
                        Some(LineageDirection::Downstream) => {
                            anchored_here && lineage_dir == Some(LineageDirection::Downstream)
                        }
                        Some(LineageDirection::Both) => {
                            anchored_here
                                && matches!(lineage_dir, Some(LineageDirection::Both) | None)
                        }
                        None => lineage_anchor_none,
                    };
                    if let Some((hit, clicked)) = paint_chip(
                        ui,
                        ChipSpec {
                            id: ui.id().with(("graph-lineage", *label)),
                            rect,
                            label,
                            style: neutral_chip_style(active, mode),
                            hover,
                        },
                        &mut drawn.controls,
                    ) {
                        drawn
                            .lineage_buttons
                            .push((*dir, (*label).to_string(), hit));
                        if clicked {
                            next_lineage = match dir {
                                Some(d) => Some((Some(target_id.clone()), Some(*d))),
                                None => Some((None, None)),
                            };
                        }
                    }
                    x += *w + gap_x;
                }

                if has_active_filter {
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(x, inner.top()),
                        egui::vec2(clear_w, row_h),
                    );
                    if let Some((hit, clicked)) = paint_chip(
                        ui,
                        ChipSpec {
                            id: ui.id().with("graph-filter-clear"),
                            rect,
                            label: "Clear",
                            style: neutral_chip_style(false, mode),
                            hover: "Clear search, chips, and lineage focus",
                        },
                        &mut drawn.controls,
                    ) {
                        drawn.clear_button = Some(hit);
                        if clicked {
                            clear_clicked = true;
                        }
                    }
                }
            },
        );
        y += row_h;
    }

    if let Some(issue) = doc.model.filter_matches.selector_issue.as_ref() {
        y += spacing::SPACE_2;
        let notice_rect =
            egui::Rect::from_min_size(egui::pos2(inner_left, y), egui::vec2(inner_w, row_h));
        if let Some(hit) = paint_selector_notice(
            ui,
            ui.id().with("graph-filter-selector-notice"),
            notice_rect,
            issue.message(),
            mode,
        ) {
            drawn.selector_notice = Some((issue.message().to_string(), hit));
        }
        y += row_h;
    }

    let total_h = (y + pad_y - max_rect.top()).max(0.0);
    let band_rect = egui::Rect::from_min_size(max_rect.min, egui::vec2(max_rect.width(), total_h));
    ui.painter().set(
        bg_idx,
        egui::Shape::rect_filled(band_rect, radius::NONE, chrome::colour(sem.surfaces.header)),
    );
    ui.painter().line_segment(
        [band_rect.left_bottom(), band_rect.right_bottom()],
        egui::Stroke::new(control::HAIRLINE, chrome::colour(sem.borders.subtle)),
    );
    drawn.rect = band_rect;

    // Apply interactions after painting.
    let mut changed = false;
    if let Some(stage) = next_stage {
        doc.model.set_filter_stage(stage);
        changed = true;
    }
    if let Some(kind) = next_kind {
        doc.model.set_filter_kind(kind);
        changed = true;
    }
    if toggle_warnings {
        doc.model.toggle_filter_warnings();
        changed = true;
    }
    if let Some((anchor, dir)) = next_lineage {
        doc.model.set_lineage_focus(anchor, dir);
        changed = true;
    }
    if clear_clicked {
        doc.model.clear_filters();
        doc.model.filter_search_focused = false;
        changed = true;
    }
    if changed {
        ui.ctx().request_repaint();
    }

    doc.filter_bar_drawn = Some(drawn);
    total_h
}

/// Draw the compact toggleable Spine filter strip inside the Spine header when
/// `CanvasHolds::Graph` is not currently open. Returns `true` when any filter
/// or toggle state changed and asks for a repaint.
pub(crate) fn draw_spine_filter_strip(
    ui: &mut egui::Ui,
    doc: &mut ProtocolDoc,
    mode: Mode,
) -> bool {
    let sem = semantic(mode.is_dark());
    let font = caption_font();
    let avail_w = ui.available_width();
    let outer = if avail_w >= 180.0 {
        spacing::SPACE_2
    } else {
        spacing::SPACE_1
    };

    let mut drawn = SpineFilterDrawn {
        expanded: doc.model.spine_filter_open,
        ..SpineFilterDrawn::default()
    };
    let mut changed = false;

    // Compact toggle row (`Filter` chip + optional `Clear` chip when a filter is active).
    let b = control::binding(spacing::ROW_DENSE);
    let (toggle_row, _) = ui.allocate_exact_size(egui::vec2(avail_w, b.row), egui::Sense::hover());
    let left = toggle_row.left() + outer;
    let right = (toggle_row.right() - outer).max(left);
    let chip_y = toggle_row.center().y - control::HEIGHT_XS / 2.0;

    let filter_active = doc.model.has_active_filter();
    let toggle_label = if filter_active {
        "Filter \u{b7} on"
    } else {
        "Filter"
    };
    let toggle_w = chrome::chip_width(ui, toggle_label, font.clone()).min((right - left).max(0.0));
    let toggle_rect = egui::Rect::from_min_size(
        egui::pos2(left, chip_y),
        egui::vec2(toggle_w, control::HEIGHT_XS),
    );
    if let Some((hit, clicked)) = paint_chip(
        ui,
        ChipSpec {
            id: ui.id().with("spine-filter-toggle"),
            rect: toggle_rect,
            label: toggle_label,
            style: neutral_chip_style(doc.model.spine_filter_open || filter_active, mode),
            hover: "Toggle compact Spine filters",
        },
        &mut drawn.controls,
    ) {
        drawn.toggle_chip = Some(hit);
        if clicked {
            doc.model.spine_filter_open = !doc.model.spine_filter_open;
            changed = true;
        }
    }

    if filter_active {
        let clear_w = chrome::chip_width(ui, "Clear", font.clone());
        let clear_x = toggle_rect.right() + spacing::SPACE_1;
        if clear_x + clear_w <= right + 0.5 {
            let clear_rect = egui::Rect::from_min_size(
                egui::pos2(clear_x, chip_y),
                egui::vec2(clear_w, control::HEIGHT_XS),
            );
            if let Some((hit, clicked)) = paint_chip(
                ui,
                ChipSpec {
                    id: ui.id().with("spine-filter-clear-top"),
                    rect: clear_rect,
                    label: "Clear",
                    style: neutral_chip_style(false, mode),
                    hover: "Clear active Spine filters",
                },
                &mut drawn.controls,
            ) {
                drawn.clear_button = Some(hit);
                if clicked {
                    doc.model.clear_filters();
                    changed = true;
                }
            }
        }
    }

    // Expanded inline compact filter strip bounded strictly to the rail width.
    if doc.model.spine_filter_open {
        let stages = present_stages(doc);
        let kinds = present_kinds(doc);
        let warn_count = warning_count(&doc.model);

        let top = ui.cursor().top();
        let strip_left = ui.max_rect().left() + outer;
        let strip_right = (ui.max_rect().right() - outer).max(strip_left);
        let inner_w = strip_right - strip_left;
        let bg_idx = ui.painter().add(egui::Shape::Noop);
        let mut cur_y = top + spacing::SPACE_2;

        // Compact search input when width allows.
        let search_id = spine_filter_search_id();
        let search_avail = inner_w - 2.0 * spacing::SPACE_1;
        if search_avail >= MIN_SEARCH_WIDTH {
            let search_rect = egui::Rect::from_min_size(
                egui::pos2(strip_left + spacing::SPACE_1, cur_y),
                egui::vec2(search_avail, control::HEIGHT_XS),
            );
            if ui.clip_rect().intersects(search_rect) {
                let mut query = doc.model.filter.query.clone();
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(search_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                child.set_clip_rect(search_rect.intersect(ui.clip_rect()));
                let resp = child
                    .add(
                        egui::TextEdit::singleline(&mut query)
                            .id(search_id)
                            .font(font.clone())
                            .hint_text("Find step or table...")
                            .desired_width(search_rect.width()),
                    )
                    .on_hover_text(SELECTOR_SEARCH_HOVER);
                if doc.model.filter_matches.selector_issue.is_some() {
                    let warn = sem.role(Role::Warning);
                    ui.painter().rect_stroke(
                        search_rect,
                        radius::CONTROL,
                        egui::Stroke::new(control::HAIRLINE, chrome::colour(warn.border.base)),
                        egui::StrokeKind::Inside,
                    );
                }
                if resp.lost_focus() {
                    doc.model.filter_search_focused = false;
                } else if resp.gained_focus() {
                    doc.model.filter_search_focused = true;
                } else if doc.model.filter_search_focused && !resp.has_focus() {
                    resp.request_focus();
                } else if !doc.model.filter_search_focused && resp.has_focus() {
                    resp.surrender_focus();
                }
                if resp.changed() {
                    doc.model.set_filter_query(query);
                    changed = true;
                }
                drawn.search_rect = Some(search_rect);
            } else {
                doc.model.filter_search_focused = false;
                if ui.ctx().memory(|m| m.has_focus(search_id)) {
                    ui.ctx().memory_mut(|m| m.surrender_focus(search_id));
                }
            }
            cur_y += control::HEIGHT_XS + spacing::SPACE_2;
            if let Some(issue) = doc.model.filter_matches.selector_issue.as_ref() {
                let notice_rect = egui::Rect::from_min_size(
                    egui::pos2(strip_left + spacing::SPACE_1, cur_y),
                    egui::vec2(search_avail, control::HEIGHT_XS),
                );
                if let Some(hit) = paint_selector_notice(
                    ui,
                    ui.id().with("spine-filter-selector-notice"),
                    notice_rect,
                    issue.message(),
                    mode,
                ) {
                    drawn.selector_notice = Some((issue.message().to_string(), hit));
                }
                cur_y += control::HEIGHT_XS + spacing::SPACE_2;
            }
        } else {
            doc.model.filter_search_focused = false;
            if ui.ctx().memory(|m| m.has_focus(search_id)) {
                ui.ctx().memory_mut(|m| m.surrender_focus(search_id));
            }
        }

        // Stage chips + Warnings chip wrapping within rail bounds.
        let chip_left = strip_left + spacing::SPACE_1;
        let chip_right = (strip_right - spacing::SPACE_1).max(chip_left);
        let mut placer = ChipPlacer::new(chip_left, chip_right, cur_y);

        let mut next_stage: Option<Option<ResolvedStage>> = None;
        let all_w = chrome::chip_width(ui, "All", font.clone());
        if let Some(rect) = placer.next_rect(all_w) {
            let active = doc.model.filter.stage.is_none();
            if let Some((hit, clicked)) = paint_chip(
                ui,
                ChipSpec {
                    id: ui.id().with("spine-stage-all"),
                    rect,
                    label: "All",
                    style: neutral_chip_style(active, mode),
                    hover: "Show all stages",
                },
                &mut drawn.controls,
            ) {
                drawn.stage_chips.push((None, "All".to_string(), hit));
                if clicked {
                    next_stage = Some(None);
                }
            }
        }
        for stage in &stages {
            let label = stage.display_label().into_owned();
            let w = chrome::chip_width(ui, &label, font.clone());
            if let Some(rect) = placer.next_rect(w) {
                let active = doc.model.filter.stage.as_ref() == Some(stage);
                let hover = format!("Filter Spine to the {label} stage");
                if let Some((hit, clicked)) = paint_chip(
                    ui,
                    ChipSpec {
                        id: ui.id().with(("spine-stage", stage.palette_key())),
                        rect,
                        label: &label,
                        style: stage_chip_style(active, mode),
                        hover: &hover,
                    },
                    &mut drawn.controls,
                ) {
                    drawn
                        .stage_chips
                        .push((Some(stage.clone()), label.clone(), hit));
                    if clicked {
                        next_stage = Some(if active { None } else { Some(stage.clone()) });
                    }
                }
            }
        }

        let warn_label = if warn_count > 0 {
            format!("Warnings ({warn_count})")
        } else {
            "Warnings".to_string()
        };
        let mut toggle_warnings = false;
        let warn_w = chrome::chip_width(ui, &warn_label, font.clone());
        if let Some(rect) = placer.next_rect(warn_w) {
            let active = doc.model.filter.warnings_only;
            if let Some((hit, clicked)) = paint_chip(
                ui,
                ChipSpec {
                    id: ui.id().with("spine-filter-warnings"),
                    rect,
                    label: &warn_label,
                    style: warning_chip_style(active, warn_count > 0, mode),
                    hover:
                        "Show only steps and assets with warnings, failures, or quarantined rows",
                },
                &mut drawn.controls,
            ) {
                drawn.warnings_chip = Some((warn_label.clone(), hit));
                if clicked {
                    toggle_warnings = true;
                }
            }
        }
        cur_y = placer.bottom();

        // Kind chips (hidden when <= 1 distinct KindBadge).
        let mut next_kind: Option<Option<KindBadge>> = None;
        if kinds.len() > 1 {
            cur_y += spacing::SPACE_1;
            let mut kind_placer = ChipPlacer::new(chip_left, chip_right, cur_y);
            for kind in &kinds {
                let label = kind.label();
                let w = chrome::chip_width(ui, label, font.clone());
                if let Some(rect) = kind_placer.next_rect(w) {
                    let active = doc.model.filter.kind == Some(*kind);
                    let hover = format!("Filter Spine to {label} steps and assets");
                    if let Some((hit, clicked)) = paint_chip(
                        ui,
                        ChipSpec {
                            id: ui.id().with(("spine-kind", label)),
                            rect,
                            label,
                            style: neutral_chip_style(active, mode),
                            hover: &hover,
                        },
                        &mut drawn.controls,
                    ) {
                        drawn.kind_chips.push((Some(*kind), label.to_string(), hit));
                        if clicked {
                            next_kind = Some(if active { None } else { Some(*kind) });
                        }
                    }
                }
            }
            cur_y = kind_placer.bottom();
        }

        let total_h = (cur_y + spacing::SPACE_2 - top).max(0.0);
        let strip_rect =
            egui::Rect::from_min_size(egui::pos2(strip_left, top), egui::vec2(inner_w, total_h));
        ui.painter().set(
            bg_idx,
            egui::Shape::rect_filled(
                strip_rect,
                radius::CONTROL,
                chrome::colour(sem.surfaces.sunken),
            ),
        );
        ui.painter().rect_stroke(
            strip_rect,
            radius::CONTROL,
            egui::Stroke::new(control::HAIRLINE, chrome::colour(sem.borders.subtle)),
            egui::StrokeKind::Inside,
        );
        let _ = ui.allocate_exact_size(
            egui::vec2(avail_w, total_h + spacing::SPACE_1),
            egui::Sense::hover(),
        );

        if let Some(stage) = next_stage {
            doc.model.set_filter_stage(stage);
            changed = true;
        }
        if let Some(kind) = next_kind {
            doc.model.set_filter_kind(kind);
            changed = true;
        }
        if toggle_warnings {
            doc.model.toggle_filter_warnings();
            changed = true;
        }
    } else {
        doc.model.filter_search_focused = false;
        let search_id = spine_filter_search_id();
        if ui.ctx().memory(|m| m.has_focus(search_id)) {
            ui.ctx().memory_mut(|m| m.surrender_focus(search_id));
        }
    }

    if changed {
        ui.ctx().request_repaint();
    }
    doc.spine_filter_drawn = Some(drawn);
    changed
}
