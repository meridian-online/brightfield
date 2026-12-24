//! The ribbon in the window: its keys and verbs, the commands its selected tab
//! lists and what the contextual tab is named for, its command row and the
//! dropdown of a collapsed ribbon, and the sentence a greyed command or a
//! refused key says, with where it is anchored.

use brightfield_workbench::chrome;
use meridian_egui::{Severity, Toast};

use super::{consume_token, CanvasHolds, MeridianApp, ModelDoc, RUN_PROTOCOL};

/// What the ribbon's command row drew.
pub(super) struct RibbonRowDrawn {
    /// Each command, with its name, where it was drawn, and whether it takes a click.
    pub(super) commands: Vec<(&'static str, String, egui::Rect, bool)>,
    /// The command clicked; never a greyed one.
    pub(super) clicked: Option<&'static str>,
    /// A greyed command under the pointer: where, its sentence and its key.
    pub(super) pointed: Option<(egui::Rect, String, Option<String>)>,
    /// The whole row's band.
    pub(super) band: egui::Rect,
    /// How many buttons `meridian_egui::ribbon_row` collapsed to icon-only.
    pub(super) icon_only_count: usize,
    /// The `More (N)` overflow button when the tab's commands exceeded the band
    /// width: its label, its rect, and whether it was clicked this frame.
    pub(super) overflow_button: Option<(String, egui::Rect, bool)>,
    /// The commands moved into the `More (N)` overflow menu, preserving groups.
    pub(super) overflow_views: Vec<Vec<crate::ribbon::CommandView>>,
}

impl Default for RibbonRowDrawn {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            clicked: None,
            pointed: None,
            band: egui::Rect::NOTHING,
            icon_only_count: 0,
            overflow_button: None,
            overflow_views: Vec::new(),
        }
    }
}

/// Natural width of one labelled ribbon command button, matching
/// `meridian_egui::button::button_size(..., false)` with `with_lead(t.space[3])`.
fn ribbon_button_width(ui: &egui::Ui, view: &crate::ribbon::CommandView) -> f32 {
    use meridian_egui::MeridianUi;
    let t = ui.tokens();
    let gap = t.icon_label_gap;
    let lead = t.space[3];
    let mut parts_w = 0.0f32;
    let mut part_count = 0usize;
    if meridian_egui::Icon::by_name(view.icon).is_some() {
        parts_w += meridian_design::control::ICON_SM;
        part_count += 1;
    }
    let label_w = ui
        .painter()
        .layout_no_wrap(
            view.label.clone(),
            egui::FontId::proportional(meridian_design::typography::UI_SIZE),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x;
    parts_w += label_w;
    part_count += 1;
    let trailing = if let Some(key) = view.keycap.as_deref() {
        let key_job = egui::WidgetText::from(
            egui::RichText::new(key)
                .font(egui::FontId::new(
                    meridian_design::typography::CHART_LABEL_SIZE,
                    egui::FontFamily::Monospace,
                ))
                .color(egui::Color32::PLACEHOLDER),
        )
        .into_layout_job(ui.style(), egui::FontSelection::Default, egui::Align::Min);
        let key_w = ui
            .painter()
            .layout_job(std::sync::Arc::unwrap_or_clone(key_job))
            .size()
            .x
            + 2.0 * (t.space[2] + 1.0);
        parts_w += key_w;
        part_count += 1;
        t.keycap_inset_in_control
    } else {
        t.space[4]
    };
    let gaps = gap * part_count.saturating_sub(1) as f32;
    lead + parts_w + gaps + trailing
}

/// Total width `meridian_egui::ribbon_row` needs to draw `groups` with each
/// button keeping its full label (including band leading and trailing insets).
fn ribbon_groups_width(ui: &egui::Ui, groups: &[Vec<crate::ribbon::CommandView>]) -> f32 {
    use meridian_egui::MeridianUi;
    let t = ui.tokens();
    let divider_w = 2.0 * t.space[3] + 1.0;
    let mut width = 2.0 * t.space[4];
    let mut started = false;
    for group in groups {
        if group.is_empty() {
            continue;
        }
        if started {
            width += divider_w;
        }
        started = true;
        for (i, view) in group.iter().enumerate() {
            if i > 0 {
                width += t.space[1];
            }
            width += ribbon_button_width(ui, view);
        }
    }
    width
}

/// Width of the trailing `More (N)` quiet button slot (divider + button +
/// trailing band margin).
fn overflow_slot_width(ui: &egui::Ui, label: &str) -> f32 {
    use meridian_egui::MeridianUi;
    let t = ui.tokens();
    let gap = t.icon_label_gap;
    let pad = t.space[4];
    let label_w = ui
        .painter()
        .layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(meridian_design::typography::UI_SIZE),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let icon_w = if meridian_egui::Icon::by_name("chevron-down").is_some() {
        meridian_design::control::ICON_SM + gap
    } else {
        0.0
    };
    let btn_w = pad + icon_w + label_w + pad;
    // Left divider (`space[3]` + 1px + `space[3]`), button, right margin (`space[4]`).
    (2.0 * t.space[3] + 1.0) + btn_w + t.space[4]
}

/// Partition `views` into `(visible_groups, overflow_groups)` so commands
/// passed to `meridian_egui::ribbon_row` fit with their full labels and keycaps
/// inside `available_width`, moving excess commands to the `More (N)` menu
/// (`shape_and_model_ribbons_keep_every_visible_command_labelled_at_1440x900`).
///
/// When `views` has multiple groups (such as a stage's operation forms in
/// group 0 followed by compact stage taxonomy commands in groups 1..), keep
/// the trailing stage groups on the row whenever doing so still leaves room
/// for at least two leading commands of group 0; otherwise fill greedily left
/// to right across all groups.
fn partition_ribbon_views(
    ui: &egui::Ui,
    views: &[Vec<crate::ribbon::CommandView>],
    available_width: f32,
) -> (
    Vec<Vec<crate::ribbon::CommandView>>,
    Vec<Vec<crate::ribbon::CommandView>>,
    f32,
) {
    use meridian_egui::MeridianUi;
    const SLACK: f32 = 2.0;
    if ribbon_groups_width(ui, views) + SLACK <= available_width {
        return (views.to_vec(), Vec::new(), 0.0);
    }
    let total_cmds: usize = views.iter().map(Vec::len).sum();
    let t = ui.tokens();
    let divider_w = 2.0 * t.space[3] + 1.0;

    // Reserve width for the `More (N)` slot using the worst-case digit count so
    // the visible partition is monotonic as commands move into overflow.
    let reserve_label = format!("More ({total_cmds})");
    let slot_w = overflow_slot_width(ui, &reserve_label).min(available_width);
    let left_budget = (available_width - slot_w - SLACK).max(0.0);

    // Measure every button once.
    let widths: Vec<Vec<f32>> = views
        .iter()
        .map(|g| g.iter().map(|v| ribbon_button_width(ui, v)).collect())
        .collect();

    // Strategy 1: preserve trailing taxonomy groups (`views[1..]`) when `views`
    // has more than one non-empty group and at least two leading commands of
    // group 0 fit alongside them.
    if views.len() > 1 && views[0].len() >= 2 {
        let mut tail_w = 0.0f32;
        let mut tail_groups = 0usize;
        for gw in widths.iter().skip(1) {
            if gw.is_empty() {
                continue;
            }
            if tail_groups > 0 {
                tail_w += divider_w;
            }
            tail_groups += 1;
            for (i, &w) in gw.iter().enumerate() {
                if i > 0 {
                    tail_w += t.space[1];
                }
                tail_w += w;
            }
        }
        if tail_groups > 0 {
            let mut g0_w = 2.0 * t.space[4];
            let mut keep_g0 = 0usize;
            for (i, &w) in widths[0].iter().enumerate() {
                let next = if i == 0 {
                    g0_w + w
                } else {
                    g0_w + t.space[1] + w
                };
                if next + divider_w + tail_w <= left_budget {
                    g0_w = next;
                    keep_g0 = i + 1;
                } else {
                    break;
                }
            }
            if keep_g0 >= 2 && keep_g0 < views[0].len() {
                let mut visible = Vec::with_capacity(views.len());
                visible.push(views[0][..keep_g0].to_vec());
                for g in views.iter().skip(1) {
                    if !g.is_empty() {
                        visible.push(g.clone());
                    }
                }
                let overflow = vec![views[0][keep_g0..].to_vec()];
                let actual_label = format!("More ({})", overflow[0].len());
                let actual_slot_w = overflow_slot_width(ui, &actual_label).min(available_width);
                return (visible, overflow, actual_slot_w);
            }
        }
    }

    // Strategy 2: greedy left-to-right across all groups.
    let mut visible: Vec<Vec<crate::ribbon::CommandView>> = Vec::new();
    let mut overflow: Vec<Vec<crate::ribbon::CommandView>> = Vec::new();
    let mut used = 2.0 * t.space[4];
    let mut started = false;
    let mut spilling = false;
    for (g, group) in views.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        if spilling {
            overflow.push(group.clone());
            continue;
        }
        let mut vis_g = Vec::new();
        let mut ovf_g = Vec::new();
        for (i, view) in group.iter().enumerate() {
            if spilling {
                ovf_g.push(view.clone());
                continue;
            }
            let w = widths[g][i];
            let add = if vis_g.is_empty() {
                if started {
                    divider_w + w
                } else {
                    w
                }
            } else {
                t.space[1] + w
            };
            if used + add <= left_budget {
                used += add;
                started = true;
                vis_g.push(view.clone());
            } else {
                spilling = true;
                ovf_g.push(view.clone());
            }
        }
        if !vis_g.is_empty() {
            visible.push(vis_g);
        }
        if !ovf_g.is_empty() {
            overflow.push(ovf_g);
        }
    }
    let overflow_count: usize = overflow.iter().map(Vec::len).sum();
    let actual_slot_w = if overflow_count > 0 {
        let actual_label = format!("More ({overflow_count})");
        overflow_slot_width(ui, &actual_label).min(available_width)
    } else {
        0.0
    };
    (visible, overflow, actual_slot_w)
}

/// Draw the ribbon's command row: `views`' groups of quiet buttons, a greyed one carrying its
/// sentence. Excess commands that would otherwise collapse into unlabelled icons move into a
/// trailing `More (N)` button and popover menu.
pub(super) fn ribbon_row_ui(
    ui: &mut egui::Ui,
    views: &[Vec<crate::ribbon::CommandView>],
    key_tips: bool,
) -> RibbonRowDrawn {
    use meridian_egui::MeridianUi;
    let avail_w = ui.available_width().max(0.0);
    let (visible_views, overflow_views, overflow_slot_w) =
        partition_ribbon_views(ui, views, avail_w);
    let overflow_count: usize = overflow_views.iter().map(Vec::len).sum();

    let icons: Vec<Vec<Option<meridian_egui::Icon>>> = visible_views
        .iter()
        .map(|group| {
            group
                .iter()
                .map(|view| meridian_egui::Icon::by_name(view.icon))
                .collect()
        })
        .collect();
    let buttons: Vec<Vec<meridian_egui::Button<'_>>> = visible_views
        .iter()
        .zip(&icons)
        .map(|(group, icons)| {
            group
                .iter()
                .zip(icons)
                .map(|(view, icon)| {
                    let mut button = meridian_egui::Button::new(view.label.as_str());
                    if let Some(icon) = icon {
                        button = button.icon(icon);
                    }
                    if let Some(key) = view.keycap.as_deref() {
                        button = button.keystroke(key);
                    }
                    if let Some(reason) = view.unavailable.as_deref() {
                        button = button.unavailable(reason);
                    }
                    button
                })
                .collect()
        })
        .collect();
    let groups: Vec<&[meridian_egui::Button<'_>]> = buttons.iter().map(Vec::as_slice).collect();

    if overflow_count == 0 {
        let response = meridian_egui::ribbon_row(
            ui,
            meridian_egui::RibbonRow::new(&groups).key_tips(key_tips),
        );
        let view_at = |at: meridian_egui::CommandAt| &visible_views[at.group][at.index];
        return RibbonRowDrawn {
            commands: response
                .rects
                .iter()
                .filter_map(|(at, rect)| {
                    let shown = rect.intersect(response.response.rect);
                    let view = view_at(*at);
                    shown.is_positive().then(|| {
                        (
                            view.longname,
                            view.label.clone(),
                            shown,
                            view.unavailable.is_none(),
                        )
                    })
                })
                .collect(),
            clicked: response.clicked.map(|at| view_at(at).longname),
            pointed: response.pointed_unavailable.and_then(|(at, rect)| {
                let view = view_at(at);
                Some((rect, view.unavailable.clone()?, view.keycap.clone()))
            }),
            band: response.response.rect,
            icon_only_count: response.icon_only.len(),
            overflow_button: None,
            overflow_views: Vec::new(),
        };
    }

    let band_h = brightfield_workbench::arrangement::RIBBON_BAND_HEIGHT;
    let (band, _) = ui.allocate_exact_size(egui::vec2(avail_w, band_h), egui::Sense::hover());
    let t = ui.tokens();
    let sem = meridian_design::semantic(ui.visuals().dark_mode);
    if ui.is_rect_visible(band) {
        let painter = ui.painter();
        painter.rect_filled(
            band,
            egui::CornerRadius::ZERO,
            chrome::colour(sem.surfaces.raised),
        );
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(band.left(), band.bottom() - 1.0), band.max),
            egui::CornerRadius::ZERO,
            chrome::colour(sem.borders.subtle),
        );
    }

    let left_w = (band.width() - overflow_slot_w).max(0.0);
    let left_rect =
        egui::Rect::from_min_max(band.min, egui::pos2(band.left() + left_w, band.bottom()));
    let mut left_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("ribbon-row-left", band.left() as i32, band.top() as i32))
            .max_rect(left_rect),
    );
    left_ui.shrink_clip_rect(left_rect);
    let response = meridian_egui::ribbon_row(
        &mut left_ui,
        meridian_egui::RibbonRow::new(&groups).key_tips(key_tips),
    );

    // Draw the vertical divider and `More (N)` button in the trailing slot.
    let divider_x = left_rect.right() + t.space[3];
    if ui.is_rect_visible(band) && divider_x + 1.0 <= band.right() {
        ui.painter().rect_filled(
            egui::Rect::from_center_size(
                egui::pos2(divider_x + 0.5, band.center().y),
                egui::vec2(1.0, t.space[6]),
            ),
            egui::CornerRadius::ZERO,
            chrome::colour(sem.borders.subtle),
        );
    }
    let more_label = format!("More ({overflow_count})");
    let more_left = (divider_x + 1.0 + t.space[3]).min(band.right());
    let right_rect = egui::Rect::from_min_max(
        egui::pos2(more_left, band.top()),
        egui::pos2((band.right() - t.space[4]).max(more_left), band.bottom()),
    );
    let mut right_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("ribbon-row-more", band.left() as i32, band.top() as i32))
            .max_rect(right_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    right_ui.shrink_clip_rect(right_rect);
    let chevron = meridian_egui::Icon::by_name("chevron-down");
    let mut more_btn =
        meridian_egui::Button::new(more_label.as_str()).weight(meridian_egui::Weight::Quiet);
    if let Some(icon) = chevron.as_ref() {
        more_btn = more_btn.icon(icon);
    }
    let more_resp = meridian_egui::button(&mut right_ui, more_btn);
    let more_shown = more_resp.response.rect.intersect(band);
    let overflow_button =
        more_shown
            .is_positive()
            .then_some((more_label, more_shown, more_resp.clicked));

    let view_at = |at: meridian_egui::CommandAt| &visible_views[at.group][at.index];
    RibbonRowDrawn {
        commands: response
            .rects
            .iter()
            .filter_map(|(at, rect)| {
                let shown = rect.intersect(left_rect);
                let view = view_at(*at);
                shown.is_positive().then(|| {
                    (
                        view.longname,
                        view.label.clone(),
                        shown,
                        view.unavailable.is_none(),
                    )
                })
            })
            .collect(),
        clicked: response.clicked.map(|at| view_at(at).longname),
        pointed: response.pointed_unavailable.and_then(|(at, rect)| {
            let view = view_at(at);
            Some((rect, view.unavailable.clone()?, view.keycap.clone()))
        }),
        band,
        icon_only_count: response.icon_only.len(),
        overflow_button,
        overflow_views,
    }
}

/// What the ribbon's `More (N)` overflow menu popover drew.
pub(super) struct RibbonOverflowDrawn {
    /// The command clicked inside the overflow menu; never a greyed one.
    pub(super) clicked: Option<&'static str>,
    /// A greyed command under the pointer: its visible rect, sentence, and key.
    pub(super) pointed: Option<(egui::Rect, String, Option<String>)>,
    /// The overflow menu card's screen rect.
    pub(super) menu_rect: egui::Rect,
    /// Whether the popover was dismissed by Escape or an outside click.
    pub(super) dismissed: bool,
}

/// Draw the scrollable `More (N)` overflow popover anchored below `anchor`.
pub(super) fn ribbon_overflow_menu_ui(
    ctx: &egui::Context,
    anchor: egui::Rect,
    overflow_views: &[Vec<crate::ribbon::CommandView>],
) -> RibbonOverflowDrawn {
    let max_h = (ctx.content_rect().bottom() - anchor.bottom() - 24.0).clamp(160.0, 420.0);
    let shown = meridian_egui::Popover::show_menu(
        ctx,
        "ribbon-overflow-menu",
        anchor,
        meridian_egui::Anchor::Below,
        |ui| {
            let mut clicked = None;
            let mut pointed = None;
            let scroll = egui::ScrollArea::vertical()
                .id_salt("ribbon-overflow-scroll")
                .max_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut first_group = true;
                    for group in overflow_views {
                        if group.is_empty() {
                            continue;
                        }
                        if !first_group {
                            meridian_egui::menu_separator(ui);
                        }
                        first_group = false;
                        for view in group {
                            let mut item = meridian_egui::MenuItem::new(view.label.as_str());
                            if let Some(key) = view.keycap.as_deref() {
                                item = item.keystroke(key);
                            }
                            if let Some(reason) = view.unavailable.as_deref() {
                                item = item.unavailable(reason);
                            }
                            let resp = meridian_egui::menu_item(ui, item);
                            if resp.clicked {
                                clicked = Some(view.longname);
                            }
                            if let Some(rect) = resp.pointed_unavailable {
                                let visible = rect.intersect(ui.clip_rect());
                                if visible.is_positive() {
                                    if let Some(reason) = view.unavailable.as_ref() {
                                        pointed =
                                            Some((visible, reason.clone(), view.keycap.clone()));
                                    }
                                }
                            }
                        }
                    }
                });
            (clicked, pointed, scroll.inner_rect)
        },
    );
    let (clicked, pointed, body_rect) = shown.inner;
    RibbonOverflowDrawn {
        clicked,
        pointed,
        menu_rect: body_rect.expand(6.0),
        dismissed: shown.dismissed,
    }
}

impl MeridianApp {
    /// Select a ribbon tab, or collapse or open the ribbon, if one of the
    /// ribbon verbs' keystrokes is down this frame. Gated exactly as
    /// [`Self::home_key`] is, so ⌥ typed into a text field stays the field's.
    /// The key is taken wherever it fires; the ribbon moves only where the verb
    /// is available, over an open Protocol.
    pub(super) fn ribbon_keys(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        for (token, longname) in self.ribbon_bindings {
            if token.is_some_and(|t| consume_token(ctx, t)) && !self.refuse_key(ctx, longname) {
                self.answered(longname);
                self.perform_ribbon_verb(ctx, longname);
            }
        }
    }

    /// Move the ribbon by `verb` where it is available. Answers whether it
    /// moved.
    pub(super) fn perform_ribbon_verb(&mut self, ctx: &egui::Context, verb: &str) -> bool {
        if !matches!(
            self.availability_of(verb),
            Some(brightfield_keys::Availability::Available)
        ) {
            return false;
        }
        let prev_selected = self.ribbon.selected;
        let moved = self.ribbon.perform(verb);
        if moved {
            self.ribbon_overflow_tab = None;
            if let crate::ribbon::RibbonPick::Stage(stage) = self.ribbon.selected {
                if self.ribbon.selected != prev_selected {
                    self.telemetry
                        .record(crate::telemetry::events::UsageEvent::StageOpened {
                            stage: crate::telemetry::events::StageName::from_ribbon_stage(stage),
                        });
                }
            }
            // The collapse is the window's, so the layout file keeps it; an unchanged value
            // leaves the tracker clean.
            self.layout.live_mut().ribbon_collapsed = self.ribbon.collapsed;
            ctx.request_repaint();
        }
        moved
    }

    /// Whether the ribbon shows its key tips this frame.
    #[must_use]
    pub fn key_tips(&self) -> bool {
        self.key_tips
    }

    /// The ribbon's selected tab and collapse.
    #[must_use]
    pub fn ribbon(&self) -> crate::ribbon::RibbonState {
        self.ribbon
    }

    /// The groups of commands the selected ribbon tab lists: a stage's, or the
    /// contextual tab's for what the canvas holds. Nothing when the canvas
    /// holds nothing a contextual tab is named for.
    pub(super) fn ribbon_groups(&self) -> Vec<Vec<brightfield_keys::ribbon::RibbonEntry>> {
        match self.ribbon.selected {
            crate::ribbon::RibbonPick::Stage(stage) => crate::ribbon::stage_commands(stage),
            crate::ribbon::RibbonPick::Context => self
                .ribbon_context()
                .map(|(context, _)| crate::ribbon::context_commands(context))
                .unwrap_or_default(),
        }
    }

    /// **What the contextual tab is named for**: what the canvas holds, and
    /// the label of the node it holds, empty where it holds no one node. The
    /// model pane gives the model, the graph the graph, a node's grid the grid,
    /// and a dashboard or a chart the chart. `None` on the front door.
    #[must_use]
    pub fn ribbon_context(&self) -> Option<(brightfield_keys::ribbon::Context, String)> {
        use brightfield_keys::ribbon::Context;
        if self.front_door_is_live() {
            return None;
        }
        if self.model.as_ref().is_some_and(ModelDoc::shown) {
            return Some((Context::Model, String::new()));
        }
        let model = &self.protocol.doc.model;
        let context = match &self.canvas_holds {
            CanvasHolds::Graph => {
                let node = model
                    .selected()
                    .and_then(|node| model.label_of(node))
                    .unwrap_or_default()
                    .to_owned();
                return Some((Context::Graph, node));
            }
            CanvasHolds::Report { node } => {
                let label = model.node_label(node).to_owned();
                return Some((Context::Graph, label));
            }
            CanvasHolds::Step { step } => {
                return Some((Context::Step, step.clone()));
            }
            CanvasHolds::View { .. } => Context::Grid,
            // A draft is a chart, named by the draft's own name.
            CanvasHolds::Dashboard { .. } | CanvasHolds::Draft { .. } | CanvasHolds::Chart => {
                Context::Chart
            }
        };
        let node = self
            .header_crumb_line()
            .pop()
            .map(|crumb| crumb.label)
            .unwrap_or_default();
        Some((context, node))
    }

    /// **Refuse a key whose command cannot act here**, saying why. True when
    /// `longname`'s declared needs are not met, and then its sentence is shown:
    /// under the command when the window drew it (on the ribbon's row, or Run
    /// in the title band), under its stage's tab when only that is drawn, and
    /// in an Info toast when neither is. A handler that is refused leaves its
    /// verb out of [`Self::keys_answered`]
    /// (`every_global_key_of_a_greyed_command_says_its_sentence`).
    pub(super) fn refuse_key(&mut self, ctx: &egui::Context, longname: &'static str) -> bool {
        let Some(brightfield_keys::Availability::Missing(sentence)) =
            self.availability_of(longname)
        else {
            return false;
        };
        self.record_telemetry_command_refused(longname);
        self.menu_said = Some(sentence.clone());
        if self.reason_anchor(longname).is_some() {
            self.ribbon_reason = Some(crate::ribbon::ReasonShown {
                longname,
                sentence,
                until: ctx.input(|i| i.time) + crate::ribbon::REASON_SHOWN_FOR,
            });
        } else {
            self.ribbon_reason = None;
            self.toasts.push(Toast::new(Severity::Info, sentence));
        }
        ctx.request_repaint();
        true
    }

    /// Where a refused command's sentence is anchored, read off what the last
    /// frame drew: the command itself, or its stage's tab.
    fn reason_anchor(&self, longname: &str) -> Option<egui::Rect> {
        // During a run the progress readout stands where Run does, and a refused Run key's
        // sentence is shown under it.
        if longname == RUN_PROTOCOL {
            if let Some(run) = self.run_rect.or(self.activity_rect) {
                return Some(run);
            }
        }
        if longname == crate::share_menu::SHARE {
            if let Some(share) = self.share_rect {
                return Some(share);
            }
        }
        if let Some((_, rect)) = self
            .ribbon_command_rects
            .iter()
            .find(|(name, _)| *name == longname)
        {
            return Some(*rect);
        }
        let stage = crate::ribbon::stage_listing(longname)?;
        self.ribbon_tab_rects
            .iter()
            .find(|(pick, _)| *pick == crate::ribbon::RibbonPick::Stage(stage))
            .map(|(_, rect)| *rect)
    }

    /// Draw a collapsed ribbon's selected tab's commands as a row dropped
    /// under the title band, the window's width, in the design system's
    /// popover. Escape or a press outside it puts it away, and so does choosing
    /// a command, which is performed as one chosen from the open row is.
    /// Answers what the row drew: the command chosen, the greyed command
    /// under the pointer, and where the row lies over the window.
    pub(super) fn ribbon_dropdown(
        &mut self,
        ctx: &egui::Context,
        title: egui::Rect,
        controls: &mut Vec<chrome::NamedControl>,
    ) -> RibbonRowDrawn {
        let views = crate::ribbon::ribbon_views(
            &self.ribbon_groups(),
            &self.situation(),
            self.dispatch_context(),
            brightfield_keys::KeyPlatform::host(),
        );
        // Anchored to the whole strip of tabs, so a press on another tab moves the row to its
        // commands rather than putting it away; the card is the window's width, so it is
        // clamped to the window's left edge whatever the anchor's. Its body is that less the
        // card's 1-point rule on either side.
        let strip = self
            .ribbon_tab_rects
            .iter()
            .map(|(_, rect)| *rect)
            .reduce(|a, b| a.union(b))
            .unwrap_or(title);
        let width = ctx.content_rect().width() - 2.0;
        let key_tips = self.key_tips;
        let shown = meridian_egui::Popover::show(
            ctx,
            "ribbon-dropdown",
            strip,
            meridian_egui::Anchor::Below,
            |ui| {
                ui.set_width(width);
                ribbon_row_ui(ui, &views, key_tips)
            },
        );
        let row = shown.inner;
        for (longname, label, rect, live) in &row.commands {
            if *live {
                controls.push(chrome::NamedControl::labelled(*rect, label.clone()));
            }
            self.ribbon_command_rects.push((longname, *rect));
        }
        if shown.dismissed || row.clicked.is_some() {
            self.ribbon.close_dropdown();
            self.ribbon_overflow_tab = None;
            ctx.request_repaint();
        }
        row
    }

    /// Show a greyed command's sentence: the one the pointer is over on the
    /// ribbon's row, or else the one a refused key put up, until its time runs
    /// out.
    pub(super) fn show_ribbon_reason(
        &mut self,
        ctx: &egui::Context,
        pointed: Option<(egui::Rect, String, Option<String>)>,
    ) {
        self.ribbon_reason_rect = None;
        let now = ctx.input(|i| i.time);
        if self.ribbon_reason.as_ref().is_some_and(|r| r.until <= now) {
            self.ribbon_reason = None;
        }
        let shown = match pointed {
            Some(pointed) => Some(pointed),
            None => self.ribbon_reason.as_ref().and_then(|reason| {
                let anchor = self.reason_anchor(reason.longname)?;
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                    (reason.until - now).max(0.0),
                ));
                Some((
                    anchor,
                    reason.sentence.clone(),
                    self.keycap_of(reason.longname),
                ))
            }),
        };
        if let Some((anchor, sentence, keycap)) = shown {
            let response = meridian_egui::Popover::show_reason(
                ctx,
                "ribbon-reason",
                anchor,
                &sentence,
                keycap.as_deref(),
            );
            self.ribbon_reason_rect = Some(response.rect);
        }
    }

    /// The greyed command's sentence a refused key put up, while it is up.
    #[must_use]
    pub fn ribbon_reason(&self) -> Option<&crate::ribbon::ReasonShown> {
        self.ribbon_reason.as_ref()
    }

    /// Where the last frame drew a greyed command's sentence, when it drew one.
    #[must_use]
    pub fn ribbon_reason_rect(&self) -> Option<egui::Rect> {
        self.ribbon_reason_rect
    }

    /// Where the last frame drew each ribbon tab, in the title band.
    #[must_use]
    pub fn ribbon_tab_rects(&self) -> &[(crate::ribbon::RibbonPick, egui::Rect)] {
        &self.ribbon_tab_rects
    }

    /// Whether the last frame's title band had less room than its tabs take, so the last of
    /// them was drawn cut.
    #[must_use]
    pub const fn ribbon_tabs_cut(&self) -> bool {
        self.ribbon_tabs_cut
    }

    /// Where the last frame drew each command of the ribbon's row.
    #[must_use]
    pub fn ribbon_command_rects(&self) -> &[(&'static str, egui::Rect)] {
        &self.ribbon_command_rects
    }

    /// Where the last frame drew the ribbon's `More (N)` overflow button, when
    /// the selected tab overflowed the band width.
    #[must_use]
    pub fn ribbon_overflow_rect(&self) -> Option<egui::Rect> {
        self.ribbon_overflow_rect
    }

    /// Where the last frame drew the open ribbon overflow menu popover, if any.
    #[must_use]
    pub fn ribbon_overflow_menu_rect(&self) -> Option<egui::Rect> {
        self.ribbon_overflow_menu_rect
    }

    /// Whether the ribbon's `More (N)` overflow menu is currently open.
    #[must_use]
    pub fn ribbon_overflow_open(&self) -> bool {
        self.ribbon_overflow_tab == Some(self.ribbon.selected)
    }

    /// How many ribbon commands collapsed to icon-only on the last frame.
    #[must_use]
    pub fn ribbon_icon_only_count(&self) -> usize {
        self.ribbon_icon_only_count
    }
}
