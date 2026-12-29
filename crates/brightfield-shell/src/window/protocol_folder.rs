//! The folder of the Protocol the window holds: where it is, renaming the
//! Protocol or moving its folder and opening it again there, what did not
//! follow a move, and what the window says when the folder is gone.

use std::path::PathBuf;

use meridian_egui::{Notification, NotificationId, Severity, Toast};

use super::{
    consume_token, display_name, AfterOpen, GrantThen, Leaving, MeridianApp, PlaceField,
    ProtocolOpenTelemetry, RENAME_PROTOCOL,
};

/// **A change to where the open Protocol's folder is**: its name, or the folder it is in. Each is
/// kept at once, as adding a source is, and is not a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    /// Rename the Protocol and its folder to this name ([`crate::rename::rename`]).
    Rename(String),
    /// Move the folder into this one ([`crate::rename::relocate`]).
    Relocate(PathBuf),
}

/// The banner that says a rename or a move of the Protocol was refused, and why.
pub const MOVE_PROTOCOL_BANNER: &str = "move-protocol";

/// What that banner says of a front-door row renamed while a run is writing.
pub const DOOR_RENAME_UNDER_A_RUN: &str =
    "A run is writing into a Protocol's folder. Try again once it finishes.";

/// The banner a window raises when the folder of the Protocol it holds is no longer there.
pub const FOLDER_GONE_BANNER: &str = "protocol-folder-gone";

/// The title of that banner.
pub const FOLDER_GONE_TITLE: &str = "This Protocol's folder was moved or deleted";

/// What a rename, a move or a source added says while a worker makes or runs a Protocol for an
/// open: it writes into the Protocols folder, at a folder the window does not know until it lands.
pub const OPEN_WRITING: &str =
    "A Protocol is still being opened or made in the Protocols folder. Try again once it opens.";

/// The banner that names what is left of a Protocol's old folder after a move to another volume
/// could not remove all of it.
pub(super) const LEFT_BEHIND_BANNER: &str = "move-protocol-left-behind";

/// The banner that says what did not follow a renamed or moved Protocol: its sources, its
/// recorded place, or its working database.
pub const NOT_FOLLOWED_BANNER: &str = "move-protocol-not-followed";

/// What that banner says when a Protocol moved in the Finder is opened and not everything
/// followed it.
pub const FINDER_MOVE_NOT_FOLLOWED_TITLE: &str = "This Protocol moved, and not everything followed";

impl MeridianApp {
    /// **Rename the open Protocol to `name`**: its folder and its `name:` together, asking the
    /// close question first over a draft, since the window opens the Protocol again at its new
    /// path. A refused name says why in a banner, and the Protocol stays as it was.
    pub fn rename_protocol(&mut self, ctx: &egui::Context, name: &str) {
        self.leave(ctx, Leaving::Move(Move::Rename(name.to_string())));
    }

    /// **Move the open Protocol's folder into `parent`**, as [`Self::rename_protocol`] renames it.
    pub fn relocate_protocol(&mut self, ctx: &egui::Context, parent: &std::path::Path) {
        self.move_when_granted(ctx, Move::Relocate(parent.to_path_buf()));
    }

    /// Make the move `to`, the Location field's or the one [`Self::relocate_protocol`] asks for.
    /// In the managed edition a folder to move into is taken only when it is granted; any other
    /// opens the panel on it, and the move goes ahead once it is granted
    /// (`the_location_field_accepts_only_a_granted_folder`).
    pub(super) fn move_when_granted(&mut self, ctx: &egui::Context, to: Move) {
        let needed = match &to {
            Move::Relocate(parent) => crate::grants::store().needs(std::slice::from_ref(parent)),
            Move::Rename(_) => Vec::new(),
        };
        if !self.hold_for_grants(
            ctx,
            needed,
            crate::ask_grant::why_location,
            GrantThen::Move(to.clone()),
        ) {
            self.leave(ctx, Leaving::Move(to));
        }
    }

    /// F2: with the front door showing, rename the row under the pointer; with a Protocol open,
    /// open the title band's name field. No overlay may own the keyboard.
    pub(super) fn rename_key(&mut self, ctx: &egui::Context) {
        if self.overlay.is_some() {
            return;
        }
        if !self.rename_binding.is_some_and(|t| consume_token(ctx, t)) {
            return;
        }
        // On the front door F2 renames the row under the pointer, which needs no Protocol open.
        let door_row = self.front_door_is_live() && self.door_hovered.is_some();
        if !door_row && self.refuse_key(ctx, RENAME_PROTOCOL) {
            return;
        }
        self.answered(RENAME_PROTOCOL);
        if self.front_door_is_live() {
            if let Some((id, in_tree)) = self.door_hovered.clone() {
                self.open_door_rename(&id, in_tree);
            }
        } else {
            self.open_place_field(PlaceField::Name);
        }
        ctx.request_repaint();
    }

    /// The folder of the Protocol this window holds, of whichever kind: one made from the
    /// analyst's own files or its model pane, an agent's Protocol drawn as panel tiles, a
    /// Protocol of one step opened from its manifest, whose folder is the one its source's Save
    /// writes, a trusted Protocol opened through arc's reading with no table held, and a
    /// restricted Protocol however it is drawn. `None` on the door and for a document with no
    /// Protocol folder behind it.
    ///
    /// The folder a move of the Protocols folder's Protocols asks about and opens again, and the
    /// one the folder-gone guard watches, so the two agree on what the window holds
    /// (`accepting_the_move_reopens_an_agent_protocol_at_its_new_place`).
    #[must_use]
    pub fn held_protocol_dir(&self) -> Option<PathBuf> {
        self.open_protocol_dir()
            .or_else(|| self.tiles.as_ref().map(|t| t.dir().to_path_buf()))
            .or_else(|| self.restricted.as_ref().map(|r| r.dir.clone()))
            .or_else(|| self.protocol.doc.model.source().map(|s| s.dir.clone()))
            .or_else(|| self.reading_protocol().map(|(dir, _)| dir))
            .filter(|dir| !dir.as_os_str().is_empty())
    }

    /// The folder of the Protocol this window holds ([`Self::held_protocol_dir`]), when the
    /// folder is no longer where it was opened from: deleted, or moved or renamed in the Finder.
    pub(super) fn gone_protocol_dir(&self) -> Option<PathBuf> {
        self.held_protocol_dir().filter(|dir| !dir.is_dir())
    }

    /// Say, while the Protocol this window holds has no folder, that it is gone and that nothing
    /// can be written for it; and stop saying it once the folder is back.
    ///
    /// Nothing makes the folder again. Every write into a Protocol's folder makes the folders it
    /// writes beneath, so a Save, a run or a model edit landing on a missing folder would make an
    /// empty Protocol where the analyst removed one; [`Self::refuse_if_the_folder_is_gone`]
    /// refuses them first.
    ///
    /// It waits while sources are being added to that Protocol: the first sources rename the folder
    /// on the add's worker, and the window follows it once the add lands.
    pub(super) fn say_if_the_folder_is_gone(&mut self, ctx: &egui::Context) {
        if self
            .held_protocol_dir()
            .is_some_and(|dir| self.adding_to(&dir))
        {
            return;
        }
        let banner = NotificationId::new(FOLDER_GONE_BANNER);
        match self.gone_protocol_dir() {
            Some(dir) => {
                if self.notifications.iter().any(|n| n.id == banner) {
                    return;
                }
                self.notifications.raise(
                    Notification::new(banner, Severity::Error, FOLDER_GONE_TITLE).body(format!(
                        "Changes cannot be saved to {}, where it was. If you moved or renamed \
                         the folder, open the Protocol from where it is now to keep working \
                         on it.",
                        dir.display()
                    )),
                );
                ctx.request_repaint();
            }
            None => {
                self.notifications.dismiss(banner);
            }
        }
    }

    /// Whether the Protocol this window holds has lost its folder, saying so when it has: the
    /// guard ahead of each write into that folder.
    pub(super) fn refuse_if_the_folder_is_gone(&mut self, ctx: &egui::Context) -> bool {
        if self.gone_protocol_dir().is_none() {
            return false;
        }
        self.say_if_the_folder_is_gone(ctx);
        true
    }

    /// Raise the banner that names what did not follow `to`, done, when anything did not: the
    /// rename's or move's `warnings`. With none, it raises nothing.
    pub(super) fn say_not_followed(&mut self, to: &Move, warnings: &[String]) {
        if warnings.is_empty() {
            return;
        }
        let title = match to {
            Move::Rename(_) => "Renamed, but not everything followed it",
            Move::Relocate(_) => "Moved, but not everything followed it",
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(NOT_FOLLOWED_BANNER),
                Severity::Warning,
                title,
            )
            .body(warnings.join(". ")),
        );
    }

    /// Raise the banner that says `to` was not done, and why.
    pub(super) fn say_not_moved(&mut self, to: &Move, why: String) {
        let title = match to {
            Move::Rename(_) => "The Protocol was not renamed",
            Move::Relocate(_) => "The Protocol was not moved",
        };
        self.notifications.raise(
            Notification::new(
                NotificationId::new(MOVE_PROTOCOL_BANNER),
                Severity::Error,
                title,
            )
            .body(why),
        );
    }

    /// **Rename or move the open Protocol, then open it again where it now is**, so the window's
    /// paths, its run strip, the Versions panel and the watcher all read the new folder; its
    /// Recents row is pointed at the new folder first. A run in flight writes into the folder, so
    /// the move waits for it, and says so.
    pub(super) fn move_open_protocol(&mut self, ctx: &egui::Context, to: &Move) {
        let Some(dir) = self.open_protocol_dir() else {
            return;
        };
        if self.run_outstanding() || self.reference_joins.preview_runs_in(&dir) {
            self.say_not_moved(
                to,
                "A run is writing into its folder. Try again once it finishes.".to_string(),
            );
            return;
        }
        if self.open_writing() {
            self.say_not_moved(to, OPEN_WRITING.to_string());
            return;
        }
        let canonical = dir.canonicalize().ok();
        let ops = crate::rename::FolderOps::system();
        let moved = match to {
            Move::Rename(name) => crate::rename::rename_with(&dir, name, &ops),
            Move::Relocate(parent) => crate::rename::relocate_with(&dir, parent, &ops),
        };
        match moved {
            Ok(crate::rename::Moved {
                to: new,
                left_behind,
                warnings,
            }) => {
                self.notifications
                    .dismiss(NotificationId::new(MOVE_PROTOCOL_BANNER));
                // The copy was checked, so the move is done; what is left of the original is the
                // analyst's to clear away.
                if let Some(left) = left_behind {
                    self.notifications.raise(
                        Notification::new(
                            NotificationId::new(LEFT_BEHIND_BANNER),
                            Severity::Warning,
                            "Part of the Protocol's old folder was left behind",
                        )
                        .body(left),
                    );
                }
                self.notifications
                    .dismiss(NotificationId::new(NOT_FOLLOWED_BANNER));
                self.say_not_followed(to, &warnings);
                if new == dir {
                    return;
                }
                let layout = self.layout.live_mut();
                layout.repoint(&dir, &new);
                if let Some(canonical) = canonical.as_ref().filter(|c| **c != dir) {
                    layout.repoint(canonical, &new);
                }
                let mut from_dirs: Vec<&std::path::Path> = vec![dir.as_path()];
                if let Some(canonical) = canonical.as_deref().filter(|c| *c != dir.as_path()) {
                    from_dirs.push(canonical);
                }
                self.repoint_protocol_secret_bindings(&from_dirs, &new);
                self.repoint_recorded_step_parquets(&from_dirs, &new);
                self.reopen_moved(ctx, &new);
                let said = match to {
                    Move::Rename(_) => format!("Renamed to {}", display_name(&new)),
                    Move::Relocate(_) => format!("Moved to {}", new.display()),
                };
                self.toasts.push(Toast::new(Severity::Success, said));
            }
            Err(why) => self.say_not_moved(to, why),
        }
        ctx.request_repaint();
    }

    /// **Open the Protocol the window held again at `new`, where a rename or move has just put
    /// its folder**, on a worker when the window opens on one.
    ///
    /// The document the window holds names the folder's old path, which is gone, so it is not
    /// drawn while the worker reads: the window empties to the door under the `Opening` banner,
    /// as a first open from the door shows, rather than leaving a Protocol whose folder-gone
    /// guard would say it was deleted. Any unsaved work was already agreed to by the close
    /// question the move asked first, and the reopen would have replaced it. A Protocol of the
    /// analyst's own files runs through arc on this open, which on a larger file held the window.
    pub(super) fn reopen_moved(&mut self, ctx: &egui::Context, new: &std::path::Path) {
        if self.opens_on_a_worker {
            // Preserve freshly repointed step preview snapshots for `new`
            // across `empty_documents`, which otherwise clears the cache for
            // unrelated door transitions.
            let kept_parquets: Vec<_> = self
                .recorded_step_parquets
                .drain(..)
                .filter(|entry| super::node_move::same_protocol_dir(&entry.dir, new))
                .collect();
            self.empty_documents();
            self.recorded_step_parquets = kept_parquets;
            self.forget_door_listing();
            self.retitle(ctx);
        }
        self.open_protocol_path_then(
            ctx,
            &new.to_string_lossy(),
            ProtocolOpenTelemetry::Internal,
            Some(AfterOpen::Nothing),
        );
    }
}
