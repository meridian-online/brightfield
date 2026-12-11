//! The menu bar: its rows read against what the window holds, the host that draws them, and the
//! commands chosen from a menu taken into the frame's requests.

use brightfield_workbench::{Request, Verb};
use meridian_egui::{Severity, Toast};

use super::MeridianApp;

impl MeridianApp {
    /// The menu bar's rows, read against what the window holds now.
    #[must_use]
    pub fn menu_rows(&self) -> Vec<crate::menu_bar::MenuRow> {
        crate::menu_bar::menu_rows(&self.situation(), self.sheet())
    }

    /// The rows the last frame published, shared by clone with whatever draws
    /// the menus.
    #[must_use]
    pub fn menu_state(&self) -> crate::menu_bar::MenuState {
        self.menu_state.clone()
    }

    /// Which menus this window's host draws: the native bar's, or the ones
    /// the mark opens. A window draws for a host with a menu bar until
    /// [`Self::set_menu_host`] says otherwise, as `main` does for the build's
    /// host.
    #[must_use]
    pub fn menu_host(&self) -> crate::menu_bar::MenuHost {
        self.menu_host
    }

    /// Say which menus this window's host draws.
    pub fn set_menu_host(&mut self, host: crate::menu_bar::MenuHost) {
        self.menu_host = host;
    }

    /// [`Self::set_menu_host`], as a window is built.
    #[must_use]
    pub fn on_menu_host(mut self, host: crate::menu_bar::MenuHost) -> Self {
        self.menu_host = host;
        self
    }

    /// The sentence said for the last command the window refused, chosen from
    /// a menu or by its key — a test hook, since the toast layer does not give
    /// its text back.
    #[must_use]
    pub fn menu_said(&self) -> Option<&str> {
        self.menu_said.as_deref()
    }

    /// **Take the commands chosen from a menu** off the open queue into the
    /// frame's requests. One a sheet stops is dropped; one chosen under a
    /// picker closes the picker first; one the
    /// window cannot take now says its sentence in a toast and is not applied.
    pub(super) fn take_menu_verbs(&mut self, requests: &mut Vec<Request>) {
        for longname in self.open_queue.take_verbs() {
            let sheet = self.sheet();
            if sheet.stops(longname) {
                continue;
            }
            if sheet == crate::menu_bar::Sheet::None {
                self.overlay = None;
            }
            match self.availability_of(longname) {
                Some(brightfield_keys::Availability::Available) => {
                    requests.push(Request::VerbByPointer(Verb::new(longname)));
                }
                Some(brightfield_keys::Availability::Missing(sentence)) => {
                    self.record_telemetry_command_refused(longname);
                    self.toasts
                        .push(Toast::new(Severity::Info, sentence.clone()));
                    self.menu_said = Some(sentence);
                }
                None => {}
            }
        }
    }
}
