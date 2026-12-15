//! End-to-end checks for the four early-access door commands: each opens the
//! exact early-access URL in a new browser tab through
//! `egui::OutputCommand::OpenUrl` and refuses when its declared input is
//! missing.

use std::path::PathBuf;

use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::live_spec;
use brightfield_shell::share_door::{door_url, Want};
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    commands: Vec<egui::OutputCommand>,
}

impl Window {
    fn open(boot: Boot) -> Self {
        Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
            commands: Vec::new(),
        }
    }

    fn open_protocol() -> (tempfile::TempDir, Self) {
        let dir = tempfile::tempdir().expect("temp dir");
        let csv = dir.path().join("harbour.csv");
        std::fs::write(
            &csv,
            "station,reading\nnorth,12\nsouth,31\neast,7\nwest,52\n",
        )
        .expect("fixture writes");
        let boot = Boot::data_file(csv.to_str().expect("utf-8")).expect("data file opens");
        let mut win = Self::open(boot);
        win.settle();
        (dir, win)
    }

    fn live_chart(fixture: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(fixture);
        let (live, composed) = live_spec(path.to_str().expect("utf-8"))
            .unwrap_or_else(|e| panic!("{fixture} loads live: {e}"));
        let mut boot = Boot::charts(composed);
        boot.live = Some(live);
        boot.spec_path = Some(path);
        let mut win = Self::open(boot);
        win.settle();
        win
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
            self.commands.extend(out.platform_output.commands);
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new()]);
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
            Vec::new(),
        ]);
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![vec![egui::Event::Text(text.to_owned())], Vec::new()]);
    }

    fn confirm_verb(&mut self, longname: &str) {
        self.key(egui::Key::Space);
        assert_eq!(
            self.app.open_overlay(),
            Some("palette"),
            "space did not open the palette"
        );
        self.settle();
        self.type_text(longname);
        self.key(egui::Key::Enter);
        assert_eq!(
            self.app.open_overlay(),
            None,
            "confirming {longname} did not close the palette"
        );
    }

    fn opened_urls(&self) -> Vec<egui::OpenUrl> {
        self.commands
            .iter()
            .filter_map(|cmd| match cmd {
                egui::OutputCommand::OpenUrl(open) => Some(open.clone()),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn an_early_access_verb_opens_the_door_in_the_browser_and_sends_nothing() {
    // Also exercises the Protocol (graph) palette, where the two
    // Protocol-level door commands are reachable alongside the chart palette.
    let boot = Boot::start(starts::CROSSWALK, Flow::Vertical).expect("the crosswalk ships");
    let mut win = Window::open(boot);
    win.settle();
    assert!(win.app.graph_on_canvas(), "crosswalk opens on its graph");
    win.commands.clear();

    win.confirm_verb(Want::Collaborate.verb());

    assert_eq!(
        win.commands,
        vec![egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab(
            door_url(Want::Collaborate)
        ))],
        "expected exactly one OpenUrl and no other platform output command"
    );
}

#[test]
fn every_early_access_verb_opens_its_exact_door_url() {
    for want in Want::ALL {
        let (_dir, mut win) = Window::open_protocol();
        if want == Want::Publish {
            win.app.open_queue().ask_verb("show-chart");
            win.settle();
        }
        win.commands.clear();

        win.confirm_verb(want.verb());

        assert_eq!(
            win.commands,
            vec![egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab(
                door_url(want)
            ))],
            "{} did not emit exactly one OpenUrl with its exact door URL",
            want.verb()
        );
    }
}

#[test]
fn early_access_verbs_refuse_without_opening_when_their_need_is_missing() {
    // On the front door (no Protocol open), every door verb is unavailable and
    // emits no OpenUrl when confirmed in the palette.
    let mut door = Window::open(Boot::empty());
    door.settle();
    door.commands.clear();
    for want in Want::ALL {
        let availability = door.app.availability_of(want.verb());
        assert!(
            matches!(
                availability,
                Some(brightfield_keys::Availability::Missing(_))
            ),
            "{} should be unavailable on the front door: {availability:?}",
            want.verb()
        );
    }
    door.key(egui::Key::Space);
    door.settle();
    door.type_text(Want::Collaborate.verb());
    door.key(egui::Key::Enter);
    assert_eq!(
        door.app.open_overlay(),
        Some("palette"),
        "confirming a greyed door verb should keep the palette open"
    );
    assert!(
        door.opened_urls().is_empty(),
        "a refused door verb must not emit OpenUrl"
    );

    // On a standalone chart spec (no table node in focus), early-access-schedule
    // is unavailable while early-access-publish is available.
    let chart = Window::live_chart("scatter.yaml");
    assert_eq!(
        chart.app.availability_of(Want::Publish.verb()),
        Some(brightfield_keys::Availability::Available)
    );
    assert!(
        matches!(
            chart.app.availability_of(Want::Schedule.verb()),
            Some(brightfield_keys::Availability::Missing(_))
        ),
        "early-access-schedule needs a table or view in focus"
    );
}
