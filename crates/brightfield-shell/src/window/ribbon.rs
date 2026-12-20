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
}

impl Default for RibbonRowDrawn {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            clicked: None,
            pointed: None,
            band: egui::Rect::NOTHING,
        }
    }
}

/// Draw the ribbon's command row: `views`' groups of quiet buttons, a greyed one carrying its
/// sentence.
pub(super) fn ribbon_row_ui(
    ui: &mut egui::Ui,
    views: &[Vec<crate::ribbon::CommandView>],
    key_tips: bool,
) -> RibbonRowDrawn {
    let icons: Vec<Vec<Option<meridian_egui::Icon>>> = views
        .iter()
        .map(|group| {
            group
                .iter()
                .map(|view| meridian_egui::Icon::by_name(view.icon))
                .collect()
        })
        .collect();
    let buttons: Vec<Vec<meridian_egui::Button<'_>>> = views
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
    let response = meridian_egui::ribbon_row(
        ui,
        meridian_egui::RibbonRow::new(&groups).key_tips(key_tips),
    );
    let view_at = |at: meridian_egui::CommandAt| &views[at.group][at.index];
    RibbonRowDrawn {
        // What the band shows of each command: one the row clips away at its edge is not
        // recorded.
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
        if longname == RUN_PROTOCOL {
            if let Some(run) = self.run_rect {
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

    /// Where the last frame drew each command of the ribbon's row.
    #[must_use]
    pub fn ribbon_command_rects(&self) -> &[(&'static str, egui::Rect)] {
        &self.ribbon_command_rects
    }
}
