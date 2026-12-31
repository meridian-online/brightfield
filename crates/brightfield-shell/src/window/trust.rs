//! Restricted and untrusted Protocols: opening one restricted, the band over
//! its canvas, trusting it or a folder above it, and taking trust away.

use std::path::PathBuf;

use brightfield_workbench::chrome;
use meridian_design::semantic;
use meridian_egui::{Notification, NotificationId, Severity, Toast};

use crate::protocol::ui_font;

use super::front_door::protocol_dir_of;
use super::{
    boot_tile_body, canvas_condition_frame, consume_token, declared_sentence, display_name,
    door_row_dir, now_secs, remembered_id, Boot, MeridianApp, UNTRUST_PROTOCOL,
};

/// The banner that says a restricted Protocol was not run, or could not be trusted.
pub(super) const RESTRICTED_BANNER: &str = "restricted-protocol";

/// The headline of the band over a restricted Protocol's canvas.
pub const RESTRICTED_TITLE: &str = "This Protocol is restricted";

/// A Protocol the window holds restricted: nothing in it runs until it is trusted, or, when it has
/// a step this edition cannot run, in this edition at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restricted {
    /// The Protocol folder.
    pub dir: PathBuf,
    /// Where it came from, as the band names it: the host of the link it was downloaded by, the
    /// archive it was unpacked from, or the folder it sits in.
    pub origin: String,
    /// The first step this edition cannot run, when there is one. Trust does not lift that
    /// restriction, so the band offers none and names Brightfield Studio in plain text instead.
    pub beyond: Option<crate::beyond_edition::BeyondEdition>,
}

impl Restricted {
    /// What the band says under its headline.
    #[must_use]
    pub fn said(&self) -> String {
        match &self.beyond {
            Some(beyond) => format!(
                "{} Its steps will not run, and charts show saved results only. {}",
                crate::beyond_edition::sentence(beyond),
                // Plain words in both editions, with no address to follow.
                beyond.runs_it_for(crate::edition::Edition::Managed)
            ),
            None => format!(
                "From {}. Steps will not run and external data will not be fetched until you \
                 trust this Protocol. Charts show saved results only.",
                self.origin
            ),
        }
    }

    /// What a greyed Run says over this Protocol: the step that holds it back and why, or, when
    /// nothing but trust does, that it needs trusting. `{command}` stands for the command's label.
    #[must_use]
    pub fn run_refused(&self) -> String {
        match &self.beyond {
            Some(beyond) => {
                let why = crate::beyond_edition::sentence(beyond);
                let mut chars = why.chars();
                let why = chars.next().map_or_else(String::new, |first| {
                    first.to_lowercase().chain(chars).collect()
                });
                format!("This Protocol is restricted: {why}")
            }
            None => brightfield_keys::Need::Condition(brightfield_keys::Condition::Trusted)
                .default_sentence()
                .to_string(),
        }
    }

    /// Whether the band offers Trust: not when the Protocol is held for a step this edition cannot
    /// run, which trust would not let run.
    #[must_use]
    pub fn offers_trust(&self) -> bool {
        self.beyond.is_none()
    }

    /// The folders above the Protocol the band offers to trust with everything beneath them,
    /// nearest first, up to the analyst's own home folder, or to the top of the disk below the
    /// root. For a Protocol inside the app's own container they stop at the container.
    #[must_use]
    pub fn folders_above(&self) -> Vec<PathBuf> {
        let home = crate::protocols_dir::home();
        let given = std::env::home_dir();
        let mut out = Vec::new();
        for folder in self.dir.ancestors().skip(1) {
            if folder.parent().is_none() {
                break;
            }
            out.push(folder.to_path_buf());
            if home == folder || given.as_deref() == Some(folder) {
                break;
            }
        }
        out
    }
}

/// How far a Trust from the restricted band reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustScope {
    /// The Protocol alone.
    Protocol,
    /// The folder at this path above it, with every Protocol beneath it, including later ones.
    Folder(PathBuf),
}

/// Whether the Protocol folder `dir` has a shape Brightfield writes: an own-files Protocol of no,
/// one or several sources, or a one-step or generated Protocol beside its data file. What the
/// once-only record of the Protocols made before trust reads in Recents; it grants trust at no
/// other time.
fn made_by_brightfield(dir: &std::path::Path) -> bool {
    if crate::own_files::own_protocol_dir(dir).is_some()
        || crate::own_files::one_source_protocol_dir(dir).is_some()
        || crate::own_files::empty_protocol_dir(dir).is_some()
    {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)) else {
        return false;
    };
    crate::one_step::data_file_named_by(&text, dir).is_some()
        || crate::generated::generated_protocol_in(&text, dir)
            .ok()
            .flatten()
            .is_some()
}

/// Format an ancestor folder for the "Trust a folder above it" popover menu: home-relative
/// (`~/...`) when inside the analyst's own home folder, or the full path otherwise, so nested
/// ancestors that share a final folder name remain unambiguous.
fn trust_folder_label(folder: &std::path::Path) -> String {
    let home = crate::protocols_dir::home();
    if !home.as_os_str().is_empty() {
        if folder == home {
            return "~".to_owned();
        }
        if let Ok(rel) = folder.strip_prefix(&home) {
            return format!("~/{}", rel.display());
        }
    }
    folder.display().to_string()
}

/// What the inline restricted-Protocol banner at the top of the canvas reported on one frame.
#[derive(Default)]
pub(super) struct InlineRestrictedResult {
    pub(super) trust: Option<TrustScope>,
    pub(super) toggle_folder_menu: bool,
    pub(super) folder_menu_anchor: Option<egui::Rect>,
    pub(super) open_edition_url: bool,
}

/// Label for the external-link button on a restricted banner whose restriction trust cannot lift,
/// if `edition` offers one.
///
/// The managed edition shows plain informational text with no download button or external URL. In
/// the full edition, an unknown operator from a newer arc offers a button to get the newest
/// Brightfield.
pub(super) fn restricted_beyond_button_label(
    restricted: &Restricted,
    edition: crate::edition::Edition,
) -> Option<&'static str> {
    if restricted.offers_trust() || edition == crate::edition::Edition::Managed {
        return None;
    }
    restricted
        .beyond
        .as_ref()
        .filter(|beyond| beyond.wants_newer())
        .map(|_| "Get the newest Brightfield")
}

/// Draw the restricted-Protocol trust banner inline at the top of the canvas, clear of the
/// title band, ribbon, and rails, using `meridian-egui`'s buttons.
pub(super) fn draw_inline_restricted_banner(
    ui: &mut egui::Ui,
    restricted: &Restricted,
) -> InlineRestrictedResult {
    draw_inline_restricted_banner_for(ui, restricted, crate::edition::current())
}

/// Edition-parameterised body of [`draw_inline_restricted_banner`] so tests can exercise both
/// editions in any build.
fn draw_inline_restricted_banner_for(
    ui: &mut egui::Ui,
    restricted: &Restricted,
    edition: crate::edition::Edition,
) -> InlineRestrictedResult {
    use meridian_egui::MeridianUi as _;

    let sem = semantic(ui.visuals().dark_mode);
    let t = ui.tokens();
    let mut out = InlineRestrictedResult::default();
    canvas_condition_frame(ui, meridian_egui::CalloutTone::Warning).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(RESTRICTED_TITLE).strong());
        ui.label(egui::RichText::new(restricted.said()).color(chrome::colour(sem.text.secondary)));
        if !restricted.offers_trust() {
            if let Some(label) = restricted_beyond_button_label(restricted, edition) {
                ui.add_space(t.control_gap);
                let btn = meridian_egui::button(
                    ui,
                    meridian_egui::Button::new(label).weight(meridian_egui::Weight::Primary),
                );
                let clicked = btn.clicked;
                btn.response
                    .on_hover_text(crate::edition::full_edition_url());
                if clicked {
                    out.open_edition_url = true;
                }
            }
            return;
        }
        ui.add_space(t.control_gap);
        ui.horizontal_wrapped(|ui| {
            let trust_btn = meridian_egui::button(
                ui,
                meridian_egui::Button::new("Trust this Protocol")
                    .weight(meridian_egui::Weight::Primary),
            );
            let trust_clicked = trust_btn.clicked;
            trust_btn.response.on_hover_text(
                "Lets this Protocol run its steps, which can read and write files on this \
                     computer and fetch data from the web, and lets you change its charts.",
            );
            if trust_clicked {
                out.trust = Some(TrustScope::Protocol);
            }
            if !restricted.folders_above().is_empty() {
                let folder_btn = meridian_egui::button(
                    ui,
                    meridian_egui::Button::new("Trust a folder above it"),
                );
                out.folder_menu_anchor = Some(folder_btn.response.rect);
                out.toggle_folder_menu = folder_btn.clicked;
            }
        });
    });
    out
}

impl MeridianApp {
    /// Draw the "Trust a folder above it" popover menu anchored to the inline restricted banner's
    /// live action button rect while it is open.
    pub(super) fn trust_folder_menu_ui(&mut self, ctx: &egui::Context, door: bool) {
        if !self.trust_folder_menu_open || door || self.overlay.is_some() {
            self.trust_folder_menu_open = false;
            return;
        }
        let Some(anchor) = self.trust_folder_menu_anchor else {
            self.trust_folder_menu_open = false;
            return;
        };
        let Some(restricted) = self.restricted.clone() else {
            self.trust_folder_menu_open = false;
            return;
        };
        if !restricted.offers_trust() {
            self.trust_folder_menu_open = false;
            return;
        }
        let folders = restricted.folders_above();
        if folders.is_empty() {
            self.trust_folder_menu_open = false;
            return;
        }
        use meridian_egui::MeridianUi as _;
        let labels: Vec<String> = folders.iter().map(|f| trust_folder_label(f)).collect();
        let t = ctx.tokens();
        let text_w = ctx.fonts_mut(|fonts| {
            labels
                .iter()
                .map(|label| {
                    fonts
                        .layout_no_wrap(label.clone(), ui_font(), egui::Color32::PLACEHOLDER)
                        .size()
                        .x
                })
                .fold(0.0_f32, f32::max)
        });
        // `menu_item` pads each row with `space[4]` leading and `space[2]` trailing; add room for
        // a vertical scrollbar when the list overflows `max_menu_h`.
        let max_w = (ctx.content_rect().width() - 2.0 * t.section_gap).max(t.popover_width);
        let menu_w = (text_w + 3.0 * t.space[4]).clamp(t.popover_width, max_w);
        let max_menu_h = (ctx.content_rect().height() * 0.5).max(160.0);
        let shown = meridian_egui::Popover::show(
            ctx,
            "bf-trust-folder-menu",
            anchor,
            meridian_egui::Anchor::Below,
            |ui| {
                ui.set_width(menu_w);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(t.space[2]);
                let chosen = egui::ScrollArea::vertical()
                    .max_height(max_menu_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let mut chosen = None;
                        for (folder, label) in folders.into_iter().zip(labels.iter()) {
                            let item =
                                meridian_egui::menu_item(ui, meridian_egui::MenuItem::new(label));
                            let clicked = item.clicked;
                            let tip = if label.starts_with('~') {
                                format!(
                                    "{}\nTrust every Protocol in this folder, including ones \
                                     added later",
                                    folder.display()
                                )
                            } else {
                                "Trust every Protocol in this folder, including ones added later"
                                    .to_owned()
                            };
                            item.response.on_hover_text(tip);
                            if clicked {
                                chosen = Some(folder);
                            }
                        }
                        chosen
                    })
                    .inner;
                ui.add_space(t.space[2]);
                chosen
            },
        );
        if let Some(folder) = shown.inner {
            self.trust_folder_menu_open = false;
            self.trust_restricted(ctx, TrustScope::Folder(folder));
        } else if shown.dismissed {
            self.trust_folder_menu_open = false;
        }
    }

    /// Stop trusting the open Protocol if the registry's `untrust-protocol`
    /// keystroke is down this frame. Gated as [`Self::rename_key`] is: no
    /// overlay may own the keyboard.
    pub(super) fn untrust_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if self.untrust_binding.is_some_and(|t| consume_token(ctx, t))
            && !self.refuse_key(ctx, UNTRUST_PROTOCOL)
        {
            self.answered(UNTRUST_PROTOCOL);
            self.untrust_open_protocol(ctx);
        }
    }

    /// **Open the Protocol in `dir` restricted**, as one nobody has trusted opens: its spine, its
    /// steps and their SQL, and the sources it reads and fetches, with nothing run, fetched or
    /// loaded. Its `dashboards/`, `charts/` and `panels/` draw as tiles from the results it carries,
    /// the database its manifest names inside its folder or its `.results/`, with DuckDB confined
    /// to them ([`crate::protocol_panels::load_shipped`]). One with no charts shows its spine on
    /// the canvas, and so does one that carries no results and has nothing in `panels/`. A band
    /// over the canvas names where it came from and offers Trust.
    ///
    /// `beyond` is the first step this edition cannot run, as the caller found it, which holds it
    /// restricted for the edition rather than for its trust.
    pub(super) fn open_restricted(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        beyond: Option<crate::beyond_edition::BeyondEdition>,
    ) {
        if let Err(e) = self.try_open_restricted(ctx, dir, beyond) {
            let abs = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
            let spec = abs.join(arc::spec::MANIFEST_FILENAME);
            eprintln!("could not open {}: {e}", spec.display());
            self.notifications.raise(
                Notification::new(
                    NotificationId::new("open-protocol"),
                    Severity::Error,
                    "Could not open that Protocol",
                )
                .body(e),
            );
            ctx.request_repaint();
        }
    }

    /// Fallible half of [`Self::open_restricted`]: returns `Err` without
    /// mutating the window or raising the `"open-protocol"` banner when
    /// reading the Protocol through `arc` fails, so callers such as
    /// [`Self::reopen_stepped_back`] can roll back cleanly.
    pub(super) fn try_open_restricted(
        &mut self,
        ctx: &egui::Context,
        dir: &std::path::Path,
        beyond: Option<crate::beyond_edition::BeyondEdition>,
    ) -> Result<(), String> {
        // Spelled as it was given, made absolute, as the other routes hold a Protocol's folder.
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        let spec = dir
            .join(arc::spec::MANIFEST_FILENAME)
            .to_string_lossy()
            .into_owned();
        let banner = NotificationId::new("open-protocol");
        let duckdb = crate::run::reading_duckdb();
        let inputs = crate::protocol::load_protocol_through_arc(&dir, duckdb.as_deref())?;
        let flow = self.protocol.doc.model.flow();
        let count = crate::protocol_panels::shipped_chart_count(&dir);
        let boot = if count > 0 {
            let viewport = crate::panel_tiles::viewport(boot_tile_body(count));
            match crate::protocol_panels::load_shipped_in(
                &dir,
                viewport,
                self.mode,
                &crate::protocol_panels::ReloadCancel::default(),
            ) {
                Ok(panels) => Boot {
                    protocol: inputs,
                    ..Boot::agent_protocol(panels, flow)
                },
                Err(crate::protocol_panels::OpenProblem::NotRun { .. })
                    if crate::protocol_panels::panel_count(&dir) == 0 =>
                {
                    Boot::protocol(inputs, flow, None)
                }
                Err(problem) => Boot {
                    panels_problem: Some((dir.clone(), problem)),
                    protocol: inputs,
                    flow,
                    ..Boot::empty()
                },
            }
        } else {
            Boot::protocol(inputs, flow, None)
        };
        self.adopt_boot(boot);
        if let Some(tiles) = self.tiles.as_mut() {
            tiles.confine();
        }
        self.notifications.dismiss(banner);
        let origin = crate::trust::Store::current()
            .origin_of(&dir)
            .unwrap_or_else(|| {
                let place = dir
                    .parent()
                    .map_or_else(|| dir.display().to_string(), |p| p.display().to_string());
                format!("a folder Brightfield did not make, in {place}")
            });
        self.restricted = Some(Restricted {
            dir: dir.clone(),
            origin,
            beyond: beyond.clone(),
        });
        // Remembered as any Protocol opened from disk is, so Recents and the next launch reopen
        // it, restricted again until it is trusted.
        self.layout.live_mut().reopen_protocol_at(&dir);
        let name = self.protocol.doc.model.protocol.clone();
        let run = self.recorded_run_state();
        let id = remembered_id(&spec);
        self.restore_grid_view(&id);
        self.layout
            .live_mut()
            .remember(brightfield_workbench::Recent {
                id,
                name,
                run,
                grid_sort: self.grid_sort,
                opened_at: now_secs(),
            });
        let opened = if beyond.is_some() {
            format!(
                "Opened {}, restricted: it needs {}",
                display_name(&dir),
                beyond.as_ref().map_or(
                    "Brightfield Studio",
                    crate::beyond_edition::BeyondEdition::needs
                )
            )
        } else {
            format!(
                "Opened {}, restricted until you trust it",
                display_name(&dir)
            )
        };
        if !self.suppress_open_toast {
            self.toasts.push(Toast::new(Severity::Info, opened));
        }
        self.retitle(ctx);
        ctx.request_repaint();
        Ok(())
    }

    /// **Record the Protocols Brightfield made before trust as trusted, once**: the first launch
    /// of a build that keeps trust records the own-files Protocols in the Protocols folder and in
    /// the older Application Support folder ([`crate::own_files::listed`]), and the Protocols in
    /// Recents whose shape is one Brightfield writes (a one-step or generated Protocol beside its
    /// data, or an own-files Protocol of no, one or several sources). After that the store gains a
    /// record only when Brightfield makes a Protocol or the analyst presses Trust. Answers whether
    /// this call recorded them.
    pub fn record_older_protocols_once(&mut self) -> bool {
        let mut dirs = crate::own_files::listed();
        let recents: Vec<PathBuf> = self
            .layout
            .live()
            .recents
            .iter()
            .filter_map(|r| protocol_dir_of(&r.id).or_else(|| door_row_dir(&r.id)))
            .collect();
        for dir in recents {
            if made_by_brightfield(&dir) && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        match crate::trust::Store::current().record_older_once(&dirs) {
            Ok(recorded) => recorded,
            Err(e) => {
                eprintln!("warning: the Protocols made before trust were not recorded: {e}");
                false
            }
        }
    }

    /// This window, with the Protocols Brightfield made before trust recorded as trusted on the
    /// first launch that keeps trust ([`Self::record_older_protocols_once`]).
    #[must_use]
    pub fn recording_older_protocols_once(mut self) -> Self {
        self.record_older_protocols_once();
        self
    }

    /// **Stop trusting the folder `folder` with the Protocols beneath it**, as Remove beside it in
    /// Preferences does. A Protocol trusted only through it opens restricted from then on; the one
    /// open now stays as it is until it is opened again.
    pub fn untrust_folder(&mut self, ctx: &egui::Context, folder: &std::path::Path) {
        if let Err(e) = crate::trust::Store::current().revoke(folder) {
            eprintln!("could not stop trusting {}: {e}", folder.display());
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Error,
                    "Could not stop trusting that folder",
                )
                .body(e),
            );
        }
        ctx.request_repaint();
    }

    /// **Stop trusting the open Protocol**, as `untrust-protocol` does: its own trust record goes,
    /// and it opens again at once, restricted, so nothing in it runs until the restricted band's
    /// Trust trusts it again. The reopen goes the way any open goes, with the close question first
    /// over a draft; kept editing, the Protocol stays on the canvas, refuses to run, and opens
    /// restricted next time. A
    /// Protocol a folder above it still trusts stays trusted and is not reopened, and a toast says
    /// to remove that folder in Preferences. Answers whether the Protocol is no longer trusted.
    pub fn untrust_open_protocol(&mut self, ctx: &egui::Context) -> bool {
        ctx.request_repaint();
        if self.restricted.is_some() {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    UNTRUST_PROTOCOL,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::Trusted),
                ),
            ));
            return false;
        }
        let Some(dir) = self.held_protocol_dir() else {
            self.toasts.push(Toast::new(
                Severity::Info,
                declared_sentence(
                    UNTRUST_PROTOCOL,
                    brightfield_keys::Need::Condition(brightfield_keys::Condition::ProtocolFolder),
                ),
            ));
            return false;
        };
        let store = crate::trust::Store::current();
        if let Err(e) = store.revoke_protocol(&dir) {
            eprintln!("could not stop trusting {}: {e}", dir.display());
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Error,
                    "Could not stop trusting this Protocol",
                )
                .body(e),
            );
            return false;
        }
        self.report_view_revision = self.report_view_revision.wrapping_add(1);
        if store.is_trusted(&dir) {
            self.toasts.push(Toast::new(
                Severity::Info,
                "This Protocol is trusted through a parent folder. Remove that folder in \
                 Preferences > Trusted folders to stop trusting it.",
            ));
            return false;
        }
        self.take_or_ask(ctx, crate::open_queue::OpenRequest::Path(dir));
        true
    }

    /// Whether the Protocol on the canvas is one `untrust-protocol` stopped trusting and the store
    /// still does not trust: kept on the canvas over a draft, it runs nothing until it is trusted.
    /// An arc run started anywhere else refuses it too ([`crate::trust::refuses_run`],
    /// `keep_editing_after_untrusting_refuses_a_run`); this is the one that says so in a banner.
    pub(super) fn held_untrusted(&self) -> Option<PathBuf> {
        self.held_protocol_dir()
            .filter(|dir| crate::trust::revoked_and_untrusted(dir))
    }

    /// The Protocol the window holds restricted, while one is open.
    #[must_use]
    pub fn restricted(&self) -> Option<&Restricted> {
        self.restricted.as_ref()
    }

    /// **Trust the restricted Protocol**, or the folder `scope` names with every Protocol beneath
    /// it, as the band's Trust does, and open it again as a trusted Protocol opens, so it can run.
    /// The reopen goes the way any open goes, with the close question first over a draft; kept
    /// editing, the Protocol stays as it is, trusted from its next open. Answers whether it was
    /// trusted; a store that cannot be written says so in a banner.
    pub fn trust_restricted(&mut self, ctx: &egui::Context, scope: TrustScope) -> bool {
        let Some(restricted) = self.restricted.clone() else {
            return false;
        };
        // Trust would not let a step this edition cannot run run, so it is not recorded for one.
        if let Some(beyond) = &restricted.beyond {
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Warning,
                    beyond.title(),
                )
                .body(format!(
                    "{} Trusting it does not change that. {}",
                    crate::beyond_edition::sentence(beyond),
                    beyond.runs_it()
                )),
            );
            ctx.request_repaint();
            return false;
        }
        let store = crate::trust::Store::current();
        let recorded = match &scope {
            TrustScope::Protocol => store.trust(&restricted.dir),
            TrustScope::Folder(folder) => store.trust_folder(folder),
        };
        if let Err(e) = recorded {
            eprintln!("could not trust {}: {e}", restricted.dir.display());
            self.notifications.raise(
                Notification::new(
                    NotificationId::new(RESTRICTED_BANNER),
                    Severity::Error,
                    "Could not trust this Protocol",
                )
                .body(e),
            );
            ctx.request_repaint();
            return false;
        }
        self.notifications
            .dismiss(NotificationId::new(RESTRICTED_BANNER));
        self.trust_folder_menu_open = false;
        self.trust_folder_menu_anchor = None;
        if let super::CanvasHolds::Step { step } = &self.canvas_holds {
            self.step_pane.pending_trust_restore = Some((restricted.dir.clone(), step.clone()));
        }
        self.take_or_ask(ctx, crate::open_queue::OpenRequest::Path(restricted.dir));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::beyond_edition::{BeyondEdition, Reason};
    use crate::edition::Edition;

    fn beyond_restricted(reason: Reason) -> Restricted {
        Restricted {
            dir: PathBuf::from("/tmp/sample"),
            origin: "example".to_owned(),
            beyond: Some(BeyondEdition {
                step: "clean".to_owned(),
                reason,
            }),
        }
    }

    /// In the App Sandbox, the folders offered stop at the analyst's own home folder, not at the
    /// top of the disk, and are written from `~`.
    #[test]
    fn folders_above_stop_at_the_home_folder_from_inside_the_apps_container() {
        let restricted = Restricted {
            dir: PathBuf::from("/Users/ana/Work/sales"),
            origin: "example".to_owned(),
            beyond: None,
        };
        let container =
            std::path::Path::new("/Users/ana/Library/Containers/online.example.app/Data");
        crate::protocols_dir::with_home(container, || {
            let folders = restricted.folders_above();
            assert_eq!(
                folders,
                [
                    PathBuf::from("/Users/ana/Work"),
                    PathBuf::from("/Users/ana")
                ]
            );
            let labels: Vec<String> = folders.iter().map(|f| trust_folder_label(f)).collect();
            assert_eq!(labels, ["~/Work", "~"]);

            let staged = Restricted {
                dir: container.join("staged/sales"),
                ..restricted.clone()
            };
            assert_eq!(
                staged.folders_above(),
                [container.join("staged"), container.to_path_buf()],
                "inside the container they stop at it"
            );
        });
    }

    /// The band over a Protocol that only needs trust says where it came from, once, and what
    /// trusting it changes.
    #[test]
    fn restricted_band_keeps_origin_and_drops_repetitive_phrasing() {
        let untrusted = Restricted {
            dir: PathBuf::from("/tmp/sample"),
            origin: "data.example.org".to_owned(),
            beyond: None,
        };
        let said = untrusted.said();
        assert_eq!(said.matches("data.example.org").count(), 1, "{said}");
        assert!(said.starts_with("From data.example.org."), "{said}");
        assert!(said.contains("until you trust this Protocol"), "{said}");
        for band in [
            said,
            beyond_restricted(Reason::CommandStep("uv".to_owned())).said(),
            beyond_restricted(Reason::UnknownOperator("geocode@1".to_owned())).said(),
        ] {
            assert!(!band.contains("nothing it fetches is fetched"), "{band}");
            assert!(!band.contains("pictures of the results"), "{band}");
            assert!(!band.to_lowercase().contains("this brightfield"), "{band}");
            assert!(band.matches("this edition").count() <= 1, "{band}");
        }
        assert!(
            beyond_restricted(Reason::UnknownOperator("geocode@1".to_owned()))
                .said()
                .ends_with("A newer Brightfield may run it.")
        );
    }

    /// No Brightfield runs a Protocol from the registry, and a folder with no Protocol to read
    /// is not the full edition's to run, so the band sends nobody to Brightfield Studio for
    /// either.
    #[test]
    fn the_band_names_no_edition_for_a_protocol_nobody_can_read() {
        use crate::beyond_edition::{REGISTRY_REMEDY, UNREAD_REMEDY};
        for (reason, remedy) in [
            (Reason::RegistryProtocol, REGISTRY_REMEDY),
            (Reason::UnreadProtocol("./shared".to_owned()), UNREAD_REMEDY),
        ] {
            let said = beyond_restricted(reason).said();
            assert!(said.ends_with(remedy), "{said}");
            assert!(!said.contains("Studio"), "{said}");
        }
    }

    #[test]
    fn managed_restricted_banner_has_no_external_button_or_url() {
        let command = beyond_restricted(Reason::CommandStep("uv".to_owned()));
        let unknown = beyond_restricted(Reason::UnknownOperator("geocode@1".to_owned()));

        assert!(command.said().contains("Brightfield Studio runs it."));
        assert!(!command.said().contains("full edition"));
        assert!(!command.said().contains("http"));
        assert_eq!(
            restricted_beyond_button_label(&command, Edition::Managed),
            None
        );
        assert_eq!(
            restricted_beyond_button_label(&unknown, Edition::Managed),
            None
        );
        assert_eq!(
            restricted_beyond_button_label(&command, Edition::Full),
            None
        );
        assert_eq!(
            restricted_beyond_button_label(&unknown, Edition::Full),
            Some("Get the newest Brightfield")
        );

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut command_out = InlineRestrictedResult::default();
        let full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                command_out = draw_inline_restricted_banner_for(ui, &command, Edition::Managed);
            });
        });
        assert!(!command_out.open_edition_url);
        let update = full_output
            .platform_output
            .accesskit_update
            .expect("accesskit update");
        let button_labels: Vec<String> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect();
        assert!(
            button_labels.is_empty(),
            "managed beyond-edition banner must draw no button: {button_labels:?}"
        );

        let full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let _ = draw_inline_restricted_banner_for(ui, &unknown, Edition::Full);
            });
        });
        let update = full_output
            .platform_output
            .accesskit_update
            .expect("accesskit update");
        let full_button_labels: Vec<String> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect();
        assert_eq!(full_button_labels, ["Get the newest Brightfield"]);
    }
}
