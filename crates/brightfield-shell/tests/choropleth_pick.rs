//! **A new chart over a table with a column of countries offers a choropleth.**
//! The suggestion four-square gives the map a cell of its own, saying what
//! picking it writes. Picking it adds the world's countries and the join of the
//! column to them to the Protocol, saving a data file's Protocol first, and
//! draws the map as the draft. A Save keeps the chart and its join; a draft
//! closed without saving takes the countries and the join back.
//!
//! Driven through the window over a data file of orders whose `country` column
//! names countries, two spellings of one among them and one that matches none.

#[path = "support/scenes.rs"]
mod scenes;

use std::path::{Path, PathBuf};

use brightfield_shell::four_square::Cell;
use brightfield_shell::overlays::CloseAnswer;
use brightfield_shell::window::{CanvasHolds, Leaving, UNSAVED_MARK};

/// What the choropleth's cell is headed with in the four-square.
const MAP_SAYS: &str = "Fills each country by its rows";

/// The folder of the Protocol the window holds.
fn folder(win: &scenes::Window) -> PathBuf {
    win.app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("the Protocol has a folder")
}

/// The table the window holds, as the graph labels it.
fn label(win: &scenes::Window) -> String {
    win.app
        .protocol_model()
        .table_label()
        .expect("the window holds a table")
        .to_string()
}

/// The names of the steps the Protocol's manifest records.
fn steps(dir: &Path) -> Vec<String> {
    let manifest = dir.join("arcform.yaml");
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return Vec::new();
    };
    brightfield_protocol::parse_manifest_str(&text)
        .expect("the manifest parses")
        .steps
        .into_iter()
        .map(|s| s.name)
        .collect()
}

/// A window over the orders with a new chart open over them, and the index of
/// the four-square's choropleth cell.
fn drafted(stem: &str) -> (scenes::Window, usize) {
    let mut win = scenes::data_file_of(stem, "orders_by_country.csv");
    win.press("cmd-alt-n");
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }),
        "New chart opened no draft: {}",
        win.said()
    );
    let cells = win.app.four_square_cells().expect("the four-square shows");
    let at = cells
        .iter()
        .position(|says| says.starts_with(MAP_SAYS))
        .unwrap_or_else(|| panic!("no cell offers the choropleth: {cells:?}"));
    (win, at)
}

/// Pick the four-square's cell `at`, and let the frames after it settle.
fn pick(win: &mut scenes::Window, at: usize) {
    let ctx = win.ctx.clone();
    assert!(
        win.app.pick_suggestion(&ctx, at),
        "the choropleth could not be picked: {}",
        win.said()
    );
    win.settle();
}

#[test]
fn the_four_square_offers_the_map_and_says_what_picking_it_writes() {
    let (win, at) = drafted("offer");
    let note = "Picking it adds the world's countries to the Protocol and joins country to them.";
    assert!(
        win.drawn.iter().any(|(_, text)| text == note),
        "the cell does not say what picking it writes"
    );
    assert!(
        win.drawn
            .iter()
            .any(|(_, text)| text == &win.app.four_square_cells().unwrap()[at]),
        "the cell's line was not drawn"
    );
    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "an offer nothing was picked on reads unsaved"
    );
}

#[test]
fn picking_the_map_joins_the_countries_and_a_save_keeps_the_chart_and_its_join() {
    let (mut win, at) = drafted("pick");
    let table = label(&win);
    pick(&mut win, at);
    let dir = folder(&win);
    let join = format!("{table}_countries");

    let recorded = steps(&dir);
    for step in ["countries", join.as_str()] {
        assert!(
            recorded.iter().any(|s| s == step),
            "{step} was not recorded: {recorded:?}"
        );
    }
    assert!(
        win.app.chart_doc().composed.plots[0].shapes.is_some(),
        "the draft drew no country shapes: {}",
        win.said()
    );
    let draft = win.app.draft().expect("the map is a draft");
    assert!(
        draft.name.ends_with("_choropleth"),
        "the draft is not named for the map: {}",
        draft.name
    );
    let name = draft.name.clone();
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the picked map reads saved"
    );
    assert!(
        win.app.four_square_cells().is_none(),
        "the four-square still shows over the map"
    );

    win.press("cmd-s");
    win.settle();
    let file = dir.join("charts").join(format!("{name}.yaml"));
    let text = std::fs::read_to_string(&file)
        .unwrap_or_else(|e| panic!("{} was not written ({e}): {}", file.display(), win.said()));
    assert!(text.contains(&format!("from: {join}")), "{text}");
    assert!(
        !text.contains("file:"),
        "the saved map holds a path to a copy of its rows: {text}"
    );
    assert!(
        steps(&dir).iter().any(|s| s == &join),
        "the Save took the join back"
    );
    let tables = win.app.protocol_model().tables();
    assert!(
        tables.iter().any(|(_, label, _)| label == &join),
        "the graph does not hold the join after the Save: {tables:?}"
    );
}

#[test]
fn a_map_closed_without_saving_takes_its_countries_back() {
    let (mut win, at) = drafted("discard");
    let table = label(&win);
    pick(&mut win, at);
    let dir = folder(&win);
    let join = format!("{table}_countries");
    assert!(steps(&dir).iter().any(|s| s == &join), "nothing was joined");

    win.press("cmd-w");
    let ctx = win.ctx.clone();
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    for _ in 0..3 {
        win.settle();
    }
    assert!(win.app.draft().is_none(), "the draft stayed");
    let left = steps(&dir);
    assert!(
        !left.iter().any(|s| s == &join || s == "countries"),
        "the unsaved map's steps stayed: {left:?} {}",
        win.said()
    );
}

/// The cells of a table with no column of countries hold no choropleth.
#[test]
fn a_table_with_no_column_of_countries_is_offered_no_map() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-n");
    let model = win.app.protocol_model();
    let source = model.source().expect("a Protocol");
    let cells = brightfield_shell::four_square::suggestions(
        &source.profiles,
        model.table_label().expect("a table"),
        &source.data,
        Some(&source.dir),
    );
    assert!(
        !cells.iter().any(|c| matches!(c, Cell::Choropleth { .. })),
        "{cells:?}"
    );
}

/// Quitting with a map not saved, and closing without saving, takes its
/// countries back too: the window goes without dropping the draft first.
#[test]
fn quitting_without_saving_the_map_takes_its_countries_back() {
    let (mut win, at) = drafted("quit");
    let table = label(&win);
    pick(&mut win, at);
    let dir = folder(&win);
    let join = format!("{table}_countries");
    assert!(steps(&dir).iter().any(|s| s == &join), "nothing was joined");

    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Quit);
    win.settle();
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    for _ in 0..3 {
        win.settle();
    }
    let left = steps(&dir);
    assert!(
        !left.iter().any(|s| s == &join || s == "countries"),
        "the unsaved map's steps stayed after the quit: {left:?} {}",
        win.said()
    );
}

/// Renaming the Protocol with a map not saved, and closing without saving,
/// takes its countries back before the folder moves: the renamed Protocol
/// holds no step the map wrote.
#[test]
fn renaming_without_saving_the_map_takes_its_countries_back_before_the_move() {
    let (mut win, at) = drafted("rename");
    let table = label(&win);
    pick(&mut win, at);
    let dir = folder(&win);
    let join = format!("{table}_countries");
    assert!(steps(&dir).iter().any(|s| s == &join), "nothing was joined");
    let renamed = format!("{table}_renamed");

    let ctx = win.ctx.clone();
    win.app.rename_protocol(&ctx, &renamed);
    win.settle();
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    for _ in 0..3 {
        win.settle();
    }
    let moved = dir.parent().expect("a parent folder").join(&renamed);
    assert_eq!(
        folder(&win),
        moved,
        "the Protocol did not move: {}",
        win.said()
    );
    let left = steps(&moved);
    assert!(!left.is_empty(), "the moved Protocol has no steps");
    assert!(
        !left.iter().any(|s| s == &join || s == "countries"),
        "the unsaved map's steps moved with the Protocol: {left:?} {}",
        win.said()
    );
}

/// A rename refused after the close question was answered without saving
/// leaves no map over steps that are gone: the draft went with them.
#[test]
fn a_refused_rename_leaves_no_map_over_steps_that_are_gone() {
    let (mut win, at) = drafted("refused");
    let table = label(&win);
    pick(&mut win, at);
    let dir = folder(&win);
    let join = format!("{table}_countries");
    let taken = format!("{table}_taken");
    std::fs::create_dir_all(dir.parent().expect("a parent folder").join(&taken))
        .expect("a folder in the way");

    let ctx = win.ctx.clone();
    win.app.rename_protocol(&ctx, &taken);
    win.settle();
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    for _ in 0..3 {
        win.settle();
    }
    let joined = steps(&folder(&win)).iter().any(|s| s == &join);
    let mapped = win.app.draft().is_some_and(|d| d.wrote.is_some());
    assert_eq!(
        joined,
        mapped,
        "the window holds a map: {mapped}, its join is recorded: {joined} {}",
        win.said()
    );
}

/// A runner that is the real one, except that a run waits while the file
/// `hold` exists, for two minutes at most: a run a test keeps outstanding for
/// as long as it needs, then lets finish.
struct HeldRunner {
    hold: PathBuf,
    runner: brightfield_shell::run::Runner,
}

impl HeldRunner {
    fn new(name: &str) -> Self {
        let dir = scenes::scratch()
            .join("input")
            .join(format!("{name}_runner"));
        std::fs::create_dir_all(&dir).expect("the runner's folder");
        let hold = dir.join("hold");
        let script = dir.join("held-runner");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nif [ \"$1\" = run ]; then\n  i=0\n  while [ -f '{}' ] && [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done\nfi\nexec '{}' \"$@\"\n",
                hold.display(),
                env!("CARGO_BIN_EXE_brightfield-shell"),
            ),
        )
        .expect("the runner writes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("the runner is executable");
        }
        Self {
            hold,
            runner: brightfield_shell::run::Runner::at(script),
        }
    }

    fn hold(&self) {
        std::fs::write(&self.hold, "").expect("the hold writes");
    }

    fn release(&self) {
        let _ = std::fs::remove_file(&self.hold);
    }
}

impl Drop for HeldRunner {
    fn drop(&mut self) {
        self.release();
    }
}

/// A window over the orders run by `held`, with the map picked and then left
/// unsaved while a held run writes into its folder. Answers the window, the
/// folder, the join step, and the four-square's choropleth cell.
fn left_during_a_run(held: &HeldRunner, name: &str) -> (scenes::Window, PathBuf, String, usize) {
    let input = scenes::scratch().join("input").join(name);
    std::fs::create_dir_all(&input).expect("an input folder");
    let csv = input.join(format!("{name}.csv"));
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/orders_by_country.csv"),
        &csv,
    )
    .expect("the fixture copies");
    let mut win = scenes::Window::open_with_runner(
        brightfield_shell::window::Boot::empty(),
        Some(held.runner.clone()),
    );
    win.open_path(&csv);
    win.press("cmd-alt-n");
    let at = win
        .app
        .four_square_cells()
        .expect("the four-square shows")
        .iter()
        .position(|says| says.starts_with(MAP_SAYS))
        .expect("the choropleth is offered");
    let table = label(&win);
    pick(&mut win, at);
    let dir = folder(&win);
    let join = format!("{table}_countries");
    assert!(steps(&dir).iter().any(|s| s == &join), "nothing was joined");

    held.hold();
    win.run(vec![vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]]);
    assert!(
        win.app.run_in_progress(),
        "cmd-enter started no run: {}",
        win.said()
    );
    win.press("cmd-w");
    let ctx = win.ctx.clone();
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    win.settle();
    assert!(
        steps(&dir).iter().any(|s| s == &join),
        "the folder was changed while a run wrote into it"
    );
    (win, dir, join, at)
}

/// Let the held run go, and run frames until it lands.
fn land(win: &mut scenes::Window, held: &HeldRunner) {
    held.release();
    for _ in 0..600 {
        win.settle();
        if !win.app.run_in_progress() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    win.settle();
}

/// A map left unsaved while a run writes into its folder leaves the folder
/// alone until the run lands, then takes its countries back.
#[test]
fn a_map_left_during_a_run_takes_its_countries_back_once_the_run_lands() {
    let held = HeldRunner::new("during_run");
    let (mut win, dir, join, _) = left_during_a_run(&held, "during_run_orders");
    land(&mut win, &held);
    let left = steps(&dir);
    assert!(
        !left.iter().any(|s| s == &join || s == "countries"),
        "the unsaved map's steps stayed once the run landed: {left:?} {}",
        win.said()
    );
    let shown: Vec<String> = win
        .app
        .protocol_model()
        .tables()
        .into_iter()
        .map(|(_, label, _)| label)
        .collect();
    assert!(
        !shown.iter().any(|t| t == &join || t == "countries"),
        "the window still shows the taken-back steps: {shown:?} {}",
        win.said()
    );
}

/// A pick while a run writes into the folder is refused and writes nothing;
/// once the run lands the waiting take-back goes, and the map can be picked.
#[test]
fn a_pick_during_a_run_is_refused_and_writes_nothing() {
    let held = HeldRunner::new("repick");
    let (mut win, dir, join, at) = left_during_a_run(&held, "repick_orders");
    win.press("cmd-alt-n");
    assert!(
        win.app.four_square_cells().is_some(),
        "New chart showed no four-square during the run: {}",
        win.said()
    );
    let ctx = win.ctx.clone();
    assert!(
        !win.app.pick_suggestion(&ctx, at),
        "the map was picked during a run"
    );
    win.settle();
    assert!(
        win.drawn
            .iter()
            .any(|(_, text)| text.contains("A run is still going")),
        "the refusal is not said"
    );
    assert!(
        steps(&dir).iter().any(|s| s == &join),
        "the folder was changed during the run"
    );
    land(&mut win, &held);
    assert!(
        !steps(&dir).iter().any(|s| s == &join),
        "the left map's steps stayed once the run landed"
    );
    pick(&mut win, at);
    assert!(
        steps(&dir).iter().any(|s| s == &join),
        "the map picked after the run joined nothing: {}",
        win.said()
    );
}

/// A pick while a worker opens another Protocol is refused and writes
/// nothing: an unsaved map's take-back waits for that worker too, and would
/// remove the steps a pick found already there.
#[test]
fn a_pick_while_a_protocol_opens_on_a_worker_is_refused_and_writes_nothing() {
    let held = HeldRunner::new("worker_open");
    let input = scenes::scratch().join("input").join("worker_open_orders");
    std::fs::create_dir_all(&input).expect("an input folder");
    let csv = input.join("worker_open_orders.csv");
    let other = input.join("worker_open_other.csv");
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/orders_by_country.csv");
    std::fs::copy(&fixture, &csv).expect("the fixture copies");
    std::fs::copy(&fixture, &other).expect("the fixture copies");
    let mut win = scenes::Window::open_with_runner(
        brightfield_shell::window::Boot::empty(),
        Some(held.runner.clone()),
    );
    win.open_path(&csv);
    let dir = folder(&win);
    let before = steps(&dir);

    win.app.set_opening_protocols_on_a_worker(true);
    held.hold();
    win.app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(other));
    win.frame(egui::Modifiers::NONE, Vec::new());
    assert!(
        win.app.work_outstanding(),
        "the open ran in the frame: {}",
        win.said()
    );
    assert!(
        !win.app.run_outstanding(),
        "a run of the window's own is going"
    );

    win.press("cmd-alt-n");
    let at = win
        .app
        .four_square_cells()
        .expect("the four-square shows")
        .iter()
        .position(|says| says.starts_with(MAP_SAYS))
        .expect("the choropleth is offered");
    let ctx = win.ctx.clone();
    assert!(
        !win.app.pick_suggestion(&ctx, at),
        "the map was picked while a worker opened a Protocol"
    );
    win.settle();
    assert!(
        win.drawn
            .iter()
            .any(|(_, text)| text.contains("A Protocol is still being opened")),
        "the refusal is not said"
    );
    assert_eq!(steps(&dir), before, "the pick wrote into the folder");
    held.release();
}
