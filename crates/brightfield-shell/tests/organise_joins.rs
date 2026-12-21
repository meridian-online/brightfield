//! `o` organises a Protocol's joins: over a Protocol of two tables or more it opens a sheet of the
//! model's joins, each ticked when it is part of the model and unticked when it is a proposal
//! waiting on the analyst; `Space` ticks or unticks the join under the cursor, `Enter` turns what
//! changed into the model pane's Keep and Drop, and `Esc` leaves the model as it was (`escape_changes_nothing`). Windows are headless,
//! over the retail extract and the model written for it, as in the spine's tests.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::support::harness::{button, key_down, runner};
use brightfield_ossie::{DecidedBy, Model};
use brightfield_shell::design::Mode;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::PaneKey;

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-organise-joins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        // Set once, before any test in this file reads them, and never changed.
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

/// The retail extract: eight CSVs, and the model written for them, with six likely joins
/// discovery found, one possible join waiting on the analyst, and categories folded into
/// products by the only join between them.
fn retail() -> PathBuf {
    scratch();
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../brightfield-ossie/fixtures/retail_extract")
}

/// The written retail model's one proposal, waiting on the analyst.
const PROPOSAL: &str = "customer_segments_customers";
/// The written retail model's one join folding categories into products.
const FOLDING: &str = "products_categories";
/// A likely join discovery found, already the model's.
const LIKELY: &str = "transactions_customers";

/// One headless window over a Protocol.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    /// The frame clock, at sixty frames a second, so no toast a test counts ages out within it.
    time: f64,
}

impl Window {
    fn blank() -> Self {
        scratch();
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.frame(Vec::new());
        win
    }

    /// A window that opened the retail folder and saved its written model, with the
    /// model pane on the canvas and the spine holding the keys.
    fn over_retail() -> Self {
        let mut win = Self::blank();
        let dir = retail();
        win.app
            .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
        let pane = win
            .app
            .model_pane_mut()
            .expect("the folder opens into the model pane");
        pane.finish_discovery();
        let text = std::fs::read_to_string(dir.join("model.ossie.yaml")).unwrap();
        pane.save_model(brightfield_ossie::read(&text).unwrap())
            .expect("the written model runs");
        win.frame(Vec::new());
        // The open leaves the sources browser over the window, which would take every key.
        if win.app.sources_browser().is_some() {
            win.key(egui::Key::Escape);
        }
        win.spine_holds_the_keys();
        win
    }

    /// A window over a Protocol Brightfield made of one CSV, with the spine holding the keys.
    fn over_one_table() -> Self {
        let mut win = Self::blank();
        let csv = scratch().join("input").join("housing.csv");
        std::fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data/california_housing_sample.csv"),
            &csv,
        )
        .expect("the housing sample copies");
        win.app
            .open_queue()
            .push(brightfield_shell::open_queue::OpenRequest::Path(csv));
        win.settle();
        if win.app.sources_browser().is_some() {
            win.key(egui::Key::Escape);
        }
        win.spine_holds_the_keys();
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 1600.0),
            )),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
    }

    /// Press `key` and let the frame after run.
    fn key(&mut self, key: egui::Key) {
        self.frame(vec![key_down(key)]);
        self.frame(Vec::new());
    }

    fn click(&mut self, at: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(at), button(at, true)]);
        self.frame(vec![button(at, false)]);
        self.frame(Vec::new());
    }

    /// `o`, as a keyboard brings it: the key and the text it types.
    fn o(&mut self) {
        self.frame(vec![key_down(egui::Key::O), egui::Event::Text("o".into())]);
        self.frame(Vec::new());
    }

    /// Give the Protocol's keys to the spine: the Outline pane focused, as a click on the rail
    /// focuses it, which is where `o` is read with the model pane or a grid on the canvas.
    fn spine_holds_the_keys(&mut self) {
        assert!(
            self.app
                .focus_pane(PaneKey::new(brightfield_shell::protocol::OUTLINE)),
            "the Outline took no focus"
        );
        self.frame(Vec::new());
    }

    fn model(&self) -> &Model {
        &self.app.model_pane().expect("the model is open").model
    }

    fn rows(&self) -> Vec<(String, bool)> {
        self.app
            .organise_joins_rows()
            .expect("the organise sheet is open")
    }

    /// Move the sheet's cursor onto the row reading `relationship`'s join.
    fn cursor_to(&mut self, relationship: &str) {
        let at = self
            .model()
            .relationships
            .iter()
            .position(|r| r.name == relationship)
            .expect("the model holds the join");
        for _ in 0..at {
            self.key(egui::Key::J);
        }
    }
}

fn relationship<'a>(m: &'a Model, name: &str) -> Option<&'a brightfield_ossie::Relationship> {
    m.relationships.iter().find(|r| r.name == name)
}

#[test]
fn o_opens_the_sheet_with_the_models_joins() {
    let mut win = Window::over_retail();
    // Over several sources the command is available.
    assert_eq!(
        win.app.availability_of("organise-joins"),
        Some(brightfield_keys::Availability::Available)
    );
    win.o();
    assert_eq!(win.app.open_overlay(), Some("organise-joins"));
    let rows = win.rows();
    let model = win.model();
    assert_eq!(rows.len(), model.relationships.len(), "{rows:?}");
    for (r, (label, kept)) in model.relationships.iter().zip(&rows) {
        assert!(label.starts_with(&format!("{}.", r.from)), "{label}");
        assert_eq!(*kept, r.name != PROPOSAL, "{} reads {label}", r.name);
    }
}

#[test]
fn space_and_enter_keep_a_proposal_as_the_analysts() {
    let mut win = Window::over_retail();
    win.o();
    win.cursor_to(PROPOSAL);
    win.key(egui::Key::Space);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    let kept = relationship(win.model(), PROPOSAL).expect("the proposal is still a join");
    assert_eq!(kept.meta.decided_by, DecidedBy::Analyst);
}

#[test]
fn space_and_enter_drop_a_kept_join() {
    let mut win = Window::over_retail();
    win.o();
    win.cursor_to(LIKELY);
    win.key(egui::Key::Space);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    let model = win.model();
    assert!(
        relationship(model, LIKELY).is_none(),
        "{LIKELY} is still a join"
    );
    assert!(
        model.meta.rejected.iter().any(|r| r.name == LIKELY),
        "{LIKELY} is not among the rejected joins"
    );
}

#[test]
fn escape_changes_nothing() {
    let mut win = Window::over_retail();
    let before = win.model().clone();
    win.o();
    win.key(egui::Key::Space);
    win.key(egui::Key::J);
    win.key(egui::Key::Space);
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.model(), &before);
}

#[test]
fn a_refused_drop_leaves_the_other_changes() {
    let mut win = Window::over_retail();
    let toasts = win.app.toasts().len();
    win.o();
    win.cursor_to(PROPOSAL);
    win.key(egui::Key::Space);
    // The folding join is the row after the proposal's.
    win.key(egui::Key::J);
    win.key(egui::Key::Space);
    win.key(egui::Key::Enter);
    assert_eq!(win.app.open_overlay(), None);
    let model = win.model();
    assert_eq!(
        relationship(model, PROPOSAL).map(|r| r.meta.decided_by),
        Some(DecidedBy::Analyst),
        "the proposal was not kept"
    );
    assert!(
        relationship(model, FOLDING).is_some(),
        "the only join folding categories into products was dropped"
    );
    assert!(
        win.app.toasts().len() >= toasts + 2,
        "the keep and the refusal were not both reported"
    );
}

#[test]
fn several_changes_land_together_with_one_save() {
    let mut win = Window::over_retail();
    let before = win.app.model_pane().unwrap().generation();
    win.o();
    win.cursor_to(PROPOSAL);
    win.key(egui::Key::Space);
    // Back to the first row, a likely join, and untick it.
    for _ in 0..8 {
        win.key(egui::Key::K);
    }
    win.key(egui::Key::Space);
    win.key(egui::Key::Enter);
    let model = win.model();
    assert_eq!(
        relationship(model, PROPOSAL).map(|r| r.meta.decided_by),
        Some(DecidedBy::Analyst),
        "the proposal was not kept"
    );
    assert!(
        relationship(model, LIKELY).is_none(),
        "{LIKELY} was not dropped"
    );
    let batch = win.app.model_pane().unwrap().generation() - before;

    // One change on its own, through the model pane's own Drop, writes the model as often as
    // the two changes together did: one save, not one per change.
    let one = win.app.model_pane().unwrap().generation();
    let next = win.model().relationships[0].name.clone();
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::Drop(next),
    );
    let single = win.app.model_pane().unwrap().generation() - one;
    assert_eq!(
        batch, single,
        "two changes wrote the model {batch} times, one {single}"
    );
}

/// Over one source the command is missing the two sources it declares it
/// needs, and says so in that sentence; `o` there toasts and leaves the card shut.
/// The toast layer does not give its text back, so that the toast's words are
/// the declared ones is held by `the_refusals_the_window_says_are_declared`.
#[test]
fn organising_one_source_says_the_declared_sentence() {
    let sentence = "Organise joins needs two or more sources. Add another source first.";
    let mut win = Window::over_one_table();
    assert_eq!(
        win.app.availability_of("organise-joins"),
        Some(brightfield_keys::Availability::Missing(sentence.to_owned()))
    );
    let toasts = win.app.toasts().len();
    win.o();
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.app.toasts().len(), toasts + 1, "one toast says why");
}

#[test]
fn o_while_a_text_field_has_the_keys_opens_nothing() {
    let mut win = Window::over_retail();
    win.key(egui::Key::Space);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.o();
    assert_eq!(win.app.open_overlay(), Some("palette"));
}

#[test]
fn organise_sheet_opens_over_zero_join_model_with_builder() {
    let mut win = Window::over_retail();
    {
        let pane = win.app.model_pane_mut().unwrap();
        let mut cleared = pane.model.clone();
        cleared.relationships.clear();
        for d in &mut cleared.datasets {
            d.meta.folded_into = None;
        }
        pane.save_model(cleared).expect("zero-join model saves");
    }
    win.frame(Vec::new());
    win.o();
    assert_eq!(win.app.open_overlay(), Some("organise-joins"));
    assert_eq!(win.rows(), Vec::<(String, bool)>::new());
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
}

#[test]
fn ticking_proposal_and_clicking_inspect_profile_or_add_applies_pending_ticks() {
    use brightfield_render::model_scene::Selection;

    // 1. Tick a proposal, then click Inspect profile on another join: the tick is preserved.
    let mut win = Window::over_retail();
    win.o();
    win.cursor_to(PROPOSAL);
    win.key(egui::Key::Space);
    let likely_idx = win
        .model()
        .relationships
        .iter()
        .position(|r| r.name == LIKELY)
        .expect("likely join present");
    let inspect_rect = win
        .app
        .organise_joins_drawn()
        .expect("organise sheet drew")
        .inspect_buttons[likely_idx];
    win.click(inspect_rect.center());
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(
        relationship(win.model(), PROPOSAL).map(|r| r.meta.decided_by),
        Some(DecidedBy::Analyst),
        "ticking a proposal before clicking Inspect profile must keep the proposal"
    );
    assert_eq!(
        win.app.model_pane().expect("model open").focus.selected,
        Some(Selection::Relationship(LIKELY.to_string())),
        "Inspect profile selects the clicked join"
    );

    // 2. Tick a proposal, then click Add in the inline builder: both the tick and the new join land.
    let mut win = Window::over_retail();
    // Ensure the default first two materialised tables have no existing join so Add succeeds.
    let first_two: Vec<String> = win
        .model()
        .datasets
        .iter()
        .filter(|d| brightfield_shell::model_inspector::materialised(win.model(), &d.name))
        .take(2)
        .map(|d| d.name.clone())
        .collect();
    let existing: Vec<String> = win
        .model()
        .relationships
        .iter()
        .filter(|r| {
            r.name != PROPOSAL
                && ((r.from == first_two[0] && r.to == first_two[1])
                    || (r.from == first_two[1] && r.to == first_two[0]))
        })
        .map(|r| r.name.clone())
        .collect();
    for rel in existing {
        win.app.perform_model_action(
            &win.ctx.clone(),
            brightfield_shell::model_inspector::ModelAction::Drop(rel),
        );
    }
    win.frame(Vec::new());
    let before_count = win.model().relationships.len();
    win.o();
    win.cursor_to(PROPOSAL);
    win.key(egui::Key::Space);
    let add_rect = win
        .app
        .organise_joins_drawn()
        .expect("organise sheet drew")
        .add_button
        .expect("inline builder Add button drew");
    win.click(add_rect.center());
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(
        relationship(win.model(), PROPOSAL).map(|r| r.meta.decided_by),
        Some(DecidedBy::Analyst),
        "ticking a proposal before clicking Add must keep the proposal"
    );
    assert_eq!(
        win.model().relationships.len(),
        before_count + 1,
        "inline builder Add creates the new join"
    );
}

#[test]
fn unticking_kept_join_and_clicking_its_inspect_profile_keeps_and_selects_it() {
    use brightfield_render::model_scene::Selection;

    let mut win = Window::over_retail();
    win.o();
    // Tick PROPOSAL (to ensure other row ticks are still preserved), then untick LIKELY
    // and click LIKELY's own Inspect profile button: LIKELY must remain present and selected.
    win.cursor_to(PROPOSAL);
    win.key(egui::Key::Space);
    let likely_idx = win
        .model()
        .relationships
        .iter()
        .position(|r| r.name == LIKELY)
        .expect("likely join present");
    let prop_idx = win
        .model()
        .relationships
        .iter()
        .position(|r| r.name == PROPOSAL)
        .expect("proposal join present");
    if likely_idx > prop_idx {
        for _ in 0..(likely_idx - prop_idx) {
            win.key(egui::Key::J);
        }
    } else {
        for _ in 0..(prop_idx - likely_idx) {
            win.key(egui::Key::K);
        }
    }
    win.key(egui::Key::Space);
    let inspect_rect = win
        .app
        .organise_joins_drawn()
        .expect("organise sheet drew")
        .inspect_buttons[likely_idx];
    win.click(inspect_rect.center());
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(
        relationship(win.model(), PROPOSAL).map(|r| r.meta.decided_by),
        Some(DecidedBy::Analyst),
        "other ticked rows are still applied"
    );
    assert!(
        relationship(win.model(), LIKELY).is_some(),
        "unticking a kept join and clicking its own Inspect profile must not drop it"
    );
    assert_eq!(
        win.app.model_pane().expect("model open").focus.selected,
        Some(Selection::Relationship(LIKELY.to_string())),
        "Inspect profile selects the clicked join"
    );
}
