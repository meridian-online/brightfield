//! Which button the window fills: the one next move, so no screen shows two.

use meridian_egui::StepMark;

use super::{MeridianApp, KEEP_SELECTION_AS_FILTER, RUN_PROTOCOL, SAVE_PROTOCOL};

/// What the window holds, as far as the filled button depends on it. Each of the four moves is
/// two facts: whether there is something for it to take, and whether the window can offer it now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    /// Nothing is open: the window draws the front door.
    pub front_door: bool,
    /// A brush or a selection narrows the rows and has not been kept as a step.
    pub filter_not_kept: bool,
    /// The command that keeps it can act.
    pub can_keep: bool,
    /// The person has made a step or a change that no file holds. The step made by opening a
    /// file is not one.
    pub unsaved_work: bool,
    /// Save can act.
    pub can_save: bool,
    /// The Protocol is saved, and a step of it has not run or has changed since it ran.
    pub step_to_run: bool,
    /// Run can act.
    pub can_run: bool,
    /// The canvas is headed by what the last run changed.
    pub run_finished: bool,
    /// Share can act.
    pub can_share: bool,
}

/// The button a screen fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filled {
    /// Open a file, on the front door.
    OpenFile,
    /// The button that keeps a filter as a step.
    KeepAsStep,
    /// Save.
    Save,
    /// Run.
    Run,
    /// Share.
    Share,
    /// No button is filled.
    None,
}

/// The one button `screen` fills, the first of these lines that applies:
///
/// 1. A filter not yet kept fills the button that keeps it as a step.
/// 2. A step or change the person has made and not saved fills Save. The step made by opening a
///    file does not count, so a file just opened fills nothing.
/// 3. A saved step that has not run, or has changed since it ran, fills Run.
/// 4. A run that has finished, while the canvas says what it changed, fills Share.
/// 5. Otherwise no button is filled.
///
/// The front door comes before them all: nothing is open, so there is nothing to keep, save or
/// run, and it fills Open a file.
///
/// A line whose button the window cannot offer now does not apply, and the next line is read.
#[must_use]
pub const fn filled(screen: Screen) -> Filled {
    if screen.front_door {
        Filled::OpenFile
    } else if screen.filter_not_kept && screen.can_keep {
        Filled::KeepAsStep
    } else if screen.unsaved_work && screen.can_save {
        Filled::Save
    } else if screen.step_to_run && screen.can_run {
        Filled::Run
    } else if screen.run_finished && screen.can_share {
        Filled::Share
    } else {
        Filled::None
    }
}

impl MeridianApp {
    /// What [`filled`] reads of this window, from the predicates that offer each command: the
    /// brush the status band offers to keep, the unsaved work the title marks and Save writes,
    /// the step states the spine draws, and each command's availability.
    #[must_use]
    pub fn filled_screen(&self) -> Screen {
        if self.front_door_is_live() {
            return Screen {
                front_door: true,
                ..Screen::default()
            };
        }
        let can = |longname: &str| {
            matches!(
                self.availability_of(longname),
                Some(brightfield_keys::Availability::Available)
            )
        };
        let filter_not_kept = self.charts.doc.can_keep_selection_as_filter();
        let unsaved_work = self.has_unsaved_work();
        // A Protocol made by opening a file has no manifest on disk until its first Save, and
        // one awaiting its first Save into the Protocols folder is not kept either.
        let saved = self.holds_protocol_to_run()
            && self.staged_protocol_dir().is_none()
            && self.protocol.doc.model.source().is_none_or(|source| {
                crate::one_step::OneStepProtocol::manifest_path_in(&source.dir).is_file()
            });
        let step_to_run = saved && self.steps_owed() > 0;
        let run_finished = self.run_changes().is_some() && !self.run_changes_left_out;
        Screen {
            front_door: false,
            filter_not_kept,
            can_keep: filter_not_kept && can(KEEP_SELECTION_AS_FILTER),
            unsaved_work,
            can_save: unsaved_work && can(SAVE_PROTOCOL),
            step_to_run,
            can_run: step_to_run && can(RUN_PROTOCOL),
            run_finished,
            can_share: run_finished && can(crate::share_menu::SHARE),
        }
    }

    /// How many steps have not run or have changed since they ran, which is
    /// what Run says while it is the filled button.
    #[must_use]
    pub fn steps_owed(&self) -> usize {
        let owed = |mark: &&StepMark| matches!(mark, StepMark::NotRun | StepMark::Stale);
        // While the window holds the model pane, on the canvas or waiting behind a table's
        // rows, the navigator draws the pane's spine, and the Protocol's own document holds
        // no steps or one table's. So the marks read are that spine's, refreshed before the
        // title band draws.
        match &self.model {
            Some(model) => model
                .spine_marks()
                .map_or(0, |marks| marks.values().filter(owed).count()),
            None => {
                let marks = self.protocol.doc.model.step_marks();
                marks.values().filter(owed).count()
            }
        }
    }

    /// The one button this window fills now ([`filled`] over [`Self::filled_screen`]).
    #[must_use]
    pub fn filled_button(&self) -> Filled {
        filled(self.filled_screen())
    }
}

#[cfg(test)]
mod tests {
    use super::{filled, Filled, Screen};

    /// A screen where every line applies and every button can be offered.
    const ALL: Screen = Screen {
        front_door: false,
        filter_not_kept: true,
        can_keep: true,
        unsaved_work: true,
        can_save: true,
        step_to_run: true,
        can_run: true,
        run_finished: true,
        can_share: true,
    };

    #[test]
    fn the_front_door_fills_open_a_file() {
        let screen = Screen {
            front_door: true,
            ..Screen::default()
        };
        assert_eq!(filled(screen), Filled::OpenFile);
    }

    #[test]
    fn a_filter_not_yet_kept_fills_the_button_that_keeps_it() {
        let screen = Screen {
            filter_not_kept: true,
            can_keep: true,
            ..Screen::default()
        };
        assert_eq!(filled(screen), Filled::KeepAsStep);
    }

    #[test]
    fn unsaved_work_fills_save() {
        let screen = Screen {
            unsaved_work: true,
            can_save: true,
            ..Screen::default()
        };
        assert_eq!(filled(screen), Filled::Save);
    }

    #[test]
    fn a_saved_step_not_run_fills_run() {
        let screen = Screen {
            step_to_run: true,
            can_run: true,
            ..Screen::default()
        };
        assert_eq!(filled(screen), Filled::Run);
    }

    #[test]
    fn a_screen_with_nothing_owed_fills_nothing() {
        assert_eq!(filled(Screen::default()), Filled::None);
        // What each command could do is not a reason to fill it.
        let able = Screen {
            can_keep: true,
            can_save: true,
            can_run: true,
            can_share: true,
            ..Screen::default()
        };
        assert_eq!(filled(able), Filled::None);
    }

    #[test]
    fn the_lines_are_read_in_their_order() {
        assert_eq!(filled(ALL), Filled::KeepAsStep);
        let no_filter = Screen {
            filter_not_kept: false,
            ..ALL
        };
        assert_eq!(filled(no_filter), Filled::Save);
        let saved = Screen {
            unsaved_work: false,
            ..no_filter
        };
        assert_eq!(filled(saved), Filled::Run);
        let ran = Screen {
            step_to_run: false,
            ..saved
        };
        assert_eq!(filled(ran), Filled::Share);
        let closed = Screen {
            run_finished: false,
            ..ran
        };
        assert_eq!(filled(closed), Filled::None);
    }

    #[test]
    fn a_button_the_screen_cannot_offer_gives_way_to_the_next_line() {
        let no_keep = Screen {
            can_keep: false,
            ..ALL
        };
        assert_eq!(filled(no_keep), Filled::Save);
        let no_save = Screen {
            can_save: false,
            ..no_keep
        };
        assert_eq!(filled(no_save), Filled::Run);
        let no_run = Screen {
            can_run: false,
            ..no_save
        };
        assert_eq!(filled(no_run), Filled::Share);
        let no_share = Screen {
            can_share: false,
            ..no_run
        };
        assert_eq!(filled(no_share), Filled::None);
    }
}
