//! **A new chart over a table with a column of countries offers a choropleth.**
//! The suggestion four-square gives the map a cell of its own, saying what
//! picking it writes. Picking it adds the world's countries and the join of the
//! column to them to the Protocol, saving a data file's Protocol first, and
//! draws the map as the draft. A Save keeps the chart and its join; a draft
//! closed without saving takes the countries and the join back.
//!
//! Driven through the window over a data file of orders whose `country` column
//! names countries, two spellings of one among them and one that matches none.

use crate::support::scenes;

use std::path::{Path, PathBuf};

use brightfield_shell::four_square::Cell;
use brightfield_shell::overlays::CloseAnswer;
use brightfield_shell::protocol::OUTLINE;
use brightfield_shell::shelf::Binding;
use brightfield_shell::window::{CanvasHolds, Leaving, UNSAVED_MARK};
use brightfield_workbench::PaneKey;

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
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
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

/// The map reads its table's join to the countries, which has every column of
/// the table, so a column put on the colour from the Outline goes on the map.
#[test]
fn a_column_from_the_outline_goes_on_the_maps_colour() {
    let (mut win, at) = drafted("outline");
    pick(&mut win, at);
    win.app.chart_doc_mut().select_column("amount");
    win.settle();
    assert_eq!(win.app.protocol_model().outline_column(), Some("amount"));
    assert!(win.app.focus_pane(PaneKey::new(OUTLINE)));
    win.settle();
    win.press("z c");
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "the map refused the column: {:?}",
        win.app.chart_doc().chart_fault()
    );
    assert_eq!(
        win.app.shelf_band().expect("a band").channels().colour,
        Binding::Column("amount".to_string())
    );
}

/// A map renamed and exported as a picture is offered under its own name, and
/// the picture holds its heading and its colour legend at a balanced shape: the
/// space a portrait pane leaves above and below a map is not handed over.
#[test]
fn a_named_maps_picture_has_its_title_and_legend_and_not_the_panes_empty_space() {
    let (mut win, at) = drafted("picture");
    pick(&mut win, at);
    win.press("cmd-\\");
    let ctx = win.ctx.clone();
    let name = "returned_orders_by_country";
    win.app
        .rename_chart(&ctx, name)
        .unwrap_or_else(|why| panic!("the draft was not renamed: {why}"));
    win.settle();
    let exports = scenes::scratch().join(format!("map-picture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&exports);
    let held = std::mem::replace(
        &mut win.app,
        brightfield_shell::window::MeridianApp::headless(
            brightfield_shell::window::Boot::empty(),
            brightfield_shell::design::Mode::Light,
        ),
    );
    win.app = held.exporting_files_to(exports.clone());
    win.settle();

    let (rect, band, title, (top, bottom)) = {
        let plot = &win.app.chart_doc().composed.plots[0];
        (
            plot.rect,
            plot.legend_right
                .expect("the map draws its colour legend at its right"),
            plot.title_box
                .unwrap_or_else(|| panic!("the map draws no heading: {}", win.said())),
            brightfield_shell::legend::map_span(&plot.scales).expect("the map has rows it spans"),
        )
    };
    // The fixture's point: the map's box is taller than the map, as a pane
    // beside the grid gives it, so the picture has empty space to leave out.
    let empty = rect.height - (bottom - top);
    assert!(
        empty > 0.4 * rect.height,
        "fixture check: the map {top}..{bottom} fills most of its {}-point box",
        rect.height
    );
    let (box_w, box_h) = (band.x + band.width - rect.x, rect.height);
    // The legend stands beside the map it describes, its band starting level
    // with the map's top rather than under the heading, above empty space.
    assert!(
        (band.y - (rect.y + top)).abs() < 0.5,
        "the legend band starts at {} and the map at {}",
        band.y,
        rect.y + top
    );

    win.choose("export-chart-picture");
    let path = exports.join(format!("{name}.png"));
    let picture = image::open(&path)
        .unwrap_or_else(|e| panic!("no {} was written: {e} {}", path.display(), win.said()))
        .to_rgba8();
    let (w, h) = picture.dimensions();
    let scale = f64::from(brightfield_shell::chart_picture::PICTURE_SCALE);
    assert!(
        f64::from(h) < 0.75 * box_h * scale,
        "the picture {w}x{h} keeps the empty space of its {box_w}x{box_h}-point box"
    );
    assert!(
        w > h,
        "a world map's picture is wider than it is tall, not {w}x{h}"
    );
    // The legend's ink is in the picture: the band's columns hold more than
    // the page's background.
    let ground = *picture.get_pixel(0, 0);
    let band_x0 = ((band.x - rect.x) * scale) as u32;
    let inked = (band_x0..w)
        .flat_map(|x| (0..h).map(move |y| (x, y)))
        .filter(|&(x, y)| *picture.get_pixel(x, y) != ground)
        .count();
    assert!(
        inked > 200,
        "the picture's legend band is empty ({inked} pixels)"
    );
    // So is the heading's. Empty rows at the picture's top are closed up to
    // the gap, so without a heading the map and its legend would begin at the
    // gap's foot; ink above it is the heading's.
    let gap = (f64::from(brightfield_shell::chart_picture::MAP_PICTURE_GAP) * scale) as u32;
    assert!(
        title.y1 > 0.0
            && (0..gap.min(h)).any(|y| (0..w).any(|x| *picture.get_pixel(x, y) != ground)),
        "the picture's first {gap} rows, above where an untitled map begins, are empty"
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
    for _ in 0..3 {
        win.settle();
    }
    assert_eq!(
        win.app.open_overlay(),
        None,
        "closing a draft place is internal navigation and never blocks"
    );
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
    win.settle();
    assert_eq!(
        win.app.open_overlay(),
        None,
        "closing a draft place is internal navigation and never blocks"
    );
    assert!(win.app.draft().is_none(), "the draft stayed");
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

/// Build an orders CSV with 40 rows where exactly 25 rows have `status = shipped`
/// and every row has a country name matching the bundled world boundaries.
fn write_filtered_orders_protocol(dir: &Path) -> PathBuf {
    let csv = dir.join("ecommerce_orders.csv");
    let countries = [
        "United States",
        "United Kingdom",
        "Germany",
        "France",
        "Australia",
    ];
    let mut body = String::from("order_id,customer,status,country,amount\n");
    for i in 1..=40_usize {
        let status = if i <= 25 { "shipped" } else { "cancelled" };
        let country = countries[(i - 1) % countries.len()];
        let amount = 10 * i;
        body.push_str(&format!("{i},cust_{i},{status},{country},{amount}\n"));
    }
    std::fs::write(&csv, body).expect("orders CSV writes");
    csv
}

fn harness_settle(h: &mut egui_kittest::Harness<'_, brightfield_shell::window::MeridianApp>) {
    for _ in 0..8 {
        h.step();
    }
}

fn harness_press_chord(
    h: &mut egui_kittest::Harness<'_, brightfield_shell::window::MeridianApp>,
    modifiers: egui::Modifiers,
    key: egui::Key,
) {
    h.input_mut()
        .events
        .push(crate::support::harness::press(key, modifiers));
    h.step();
    harness_settle(h);
}

fn harness_click_at(
    h: &mut egui_kittest::Harness<'_, brightfield_shell::window::MeridianApp>,
    pos: egui::Pos2,
) {
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    h.input_mut()
        .events
        .push(crate::support::harness::button(pos, true));
    h.step();
    h.input_mut()
        .events
        .push(crate::support::harness::button(pos, false));
    harness_settle(h);
}

fn harness_open_inspector(
    h: &mut egui_kittest::Harness<'_, brightfield_shell::window::MeridianApp>,
) {
    use brightfield_shell::window::RightRailTab;
    use brightfield_workbench::arrangement::INSPECTOR_RAIL;
    if h.state().rail_is_collapsed(INSPECTOR_RAIL) {
        harness_press_chord(
            h,
            egui::Modifiers::COMMAND | egui::Modifiers::ALT,
            egui::Key::B,
        );
    }
    assert!(
        !h.state().rail_is_collapsed(INSPECTOR_RAIL),
        "inspector rail did not open"
    );
    h.state_mut().set_right_rail_tab(RightRailTab::Inspector);
    harness_settle(h);
}

fn harness_live_grid_columns(
    h: &mut egui_kittest::Harness<'_, brightfield_shell::window::MeridianApp>,
) -> Vec<String> {
    let mark = h
        .state()
        .chart_doc()
        .live_dashboard()
        .expect("live dashboard")
        .rows_mark();
    let batches = h
        .state_mut()
        .chart_doc_mut()
        .live_coordinator()
        .expect("live coordinator")
        .session_mut()
        .execute_step_rows(mark, brightfield_engine::RowsAudience::Reader)
        .expect("step rows execute");
    batches
        .first()
        .expect("at least one batch")
        .schema()
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect()
}

/// Creating, saving, closing, and reopening a choropleth over a 25-row
/// filtered orders table keeps the filtered table's rows and columns in Grid
/// and its row count in Inspector `READS`, rather than the 176-row `countries`
/// geometry table.
#[test]
fn choropleth_over_filtered_table_keeps_grid_and_inspector_on_filtered_rows() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::design::Mode;
    use brightfield_shell::node_activity::NodeActivity;
    use brightfield_shell::protocol::{NodeView, SpineRole};
    use brightfield_shell::spine::SpineWidth;
    use brightfield_shell::startup::default_layout;
    use brightfield_shell::window::{Boot, MeridianApp};
    use egui_kittest::Harness;

    let runner = crate::support::harness::runner();
    let root = scenes::scratch()
        .join("input")
        .join("choropleth_filtered_grid");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("input folder");
    let config_dir = root.join("config");
    std::fs::create_dir_all(&config_dir).expect("config folder");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config_dir);
    let csv = write_filtered_orders_protocol(&root);

    let boot = Boot::open(csv.to_str().expect("utf-8 csv"), Flow::Vertical, None)
        .expect("orders CSV opens");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner.clone()));

    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);

    harness_settle(&mut harness);
    // Save the Protocol so we can record a filtered step and pick a choropleth.
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .save_protocol(&ctx)
        .expect("protocol saves")
        .expect("protocol save succeeds");
    harness_settle(&mut harness);

    let dir = harness
        .state()
        .protocol_model()
        .source()
        .expect("protocol source")
        .dir
        .clone();
    let source_table = harness
        .state()
        .protocol_model()
        .table_label()
        .expect("source table label")
        .to_string();
    let filtered_step = "ecommerce_orders_filtered_by_status";
    brightfield_shell::operation::record_sql(
        &runner,
        &dir,
        &format!("SELECT * FROM {source_table} WHERE status = 'shipped'"),
        filtered_step,
    )
    .expect("filtered step records");
    brightfield_shell::own_files::run_preview(&dir, &runner)
        .expect("protocol runs with filtered step");

    // Reopen the saved Protocol with the filtered step in place.
    let reopened = Boot::open(dir.to_str().expect("utf-8 dir"), Flow::Vertical, None)
        .expect("saved protocol reopens");
    let app = MeridianApp::headless_with_layout(reopened, default_layout(), Mode::Light)
        .running_with(Some(runner));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    harness_settle(&mut harness);

    // Move onto the filtered table's Grid.
    let filtered_node = harness
        .state()
        .protocol_model()
        .tables()
        .into_iter()
        .find(|(_, label, _)| label == filtered_step)
        .map(|(id, _, _)| id)
        .expect("filtered table is in protocol graph");
    let ctx = harness.ctx.clone();
    assert!(
        harness
            .state_mut()
            .move_to_node(&ctx, &filtered_node, NodeActivity::Grid),
        "failed to move to filtered table"
    );
    harness_settle(&mut harness);
    harness_open_inspector(&mut harness);

    let expected_columns = vec![
        "order_id".to_string(),
        "customer".to_string(),
        "status".to_string(),
        "country".to_string(),
        "amount".to_string(),
    ];
    let before_drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("filtered table grid drew");
    assert_eq!(
        before_drawn.rows, 25,
        "filtered table must start at 25 rows"
    );
    assert_eq!(before_drawn.columns, expected_columns.len());
    assert_eq!(harness_live_grid_columns(&mut harness), expected_columns);

    // Build a choropleth from the filtered table.
    harness_press_chord(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        egui::Key::N,
    );
    let cells = harness
        .state()
        .four_square_cells()
        .expect("four-square shows");
    let at = cells
        .iter()
        .position(|says| says.starts_with(MAP_SAYS))
        .unwrap_or_else(|| panic!("no choropleth offer in {cells:?}"));
    let ctx = harness.ctx.clone();
    assert!(
        harness.state_mut().pick_suggestion(&ctx, at),
        "choropleth pick failed"
    );
    harness_settle(&mut harness);
    harness_open_inspector(&mut harness);

    // While the choropleth draft is open, Inspector READS must name the joined
    // data step and report its 25 rows (never countries' 176 rows).
    assert_eq!(
        harness.state().inspector_reads().as_deref(),
        Some("ecommerce_orders_filtered_by_status_countries \u{b7} 25 rows"),
        "Inspector READS reported the wrong table or row count after picking choropleth"
    );
    assert_ne!(
        harness
            .state()
            .chart_doc()
            .live_dashboard()
            .and_then(|live| live.rows_source()),
        Some("countries"),
        "choropleth rows_source must not point at the countries backdrop"
    );

    // Save the choropleth, then close its chart tab to return to the filtered
    // table's Grid.
    harness_press_chord(&mut harness, egui::Modifiers::COMMAND, egui::Key::S);
    harness_open_inspector(&mut harness);
    assert_eq!(
        harness.state().inspector_reads().as_deref(),
        Some("ecommerce_orders_filtered_by_status_countries \u{b7} 25 rows"),
        "Inspector READS must stay on the joined step's 25 rows after saving choropleth"
    );

    // Close the saved choropleth tab (`⌘W`).
    harness_press_chord(&mut harness, egui::Modifiers::COMMAND, egui::Key::W);
    harness_open_inspector(&mut harness);

    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::View {
            node: filtered_node.clone(),
            view: NodeView::Grid,
        },
        "closing the choropleth tab must return to the filtered table's Grid"
    );
    let after_close = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("filtered table grid drew after closing choropleth");
    assert_eq!(
        after_close.rows, 25,
        "Grid after closing choropleth must show 25 filtered order rows, not 176 countries rows"
    );
    assert_eq!(
        after_close.columns,
        expected_columns.len(),
        "Grid after closing choropleth must show the 5 filtered order columns"
    );
    let cols_after_close = harness_live_grid_columns(&mut harness);
    assert_eq!(
        cols_after_close, expected_columns,
        "Grid columns after closing choropleth must be the filtered order columns, not countries geometry"
    );
    let reads_after_close = harness
        .state()
        .inspector_reads()
        .expect("Inspector READS shows after closing choropleth");
    assert!(
        reads_after_close.starts_with("ecommerce_orders_filtered_by_status \u{b7} 25"),
        "Inspector READS after closing choropleth must report 25 rows, got {reads_after_close:?}"
    );
    assert!(
        !reads_after_close.contains("176"),
        "Inspector READS must not show countries' 176 rows: {reads_after_close:?}"
    );

    // Reopen the saved choropleth from the spine, then close it again:
    // returning to the filtered table's Grid must still show the 25 filtered rows.
    if harness.state().spine_width() == SpineWidth::Thin {
        harness_press_chord(
            &mut harness,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::B,
        );
    }
    let choro_row = harness
        .state()
        .spine_rows()
        .iter()
        .find(|row| row.role == SpineRole::Asset && row.label.ends_with("_choropleth"))
        .map(|row| row.rect)
        .unwrap_or_else(|| {
            panic!(
                "no saved choropleth row in spine: {:?}",
                harness
                    .state()
                    .spine_rows()
                    .iter()
                    .map(|r| (r.role, &r.label))
                    .collect::<Vec<_>>()
            )
        });
    harness_click_at(&mut harness, choro_row.center());
    assert!(
        matches!(
            harness.state().canvas_holds(),
            CanvasHolds::Dashboard { .. }
        ),
        "clicking saved choropleth row must reopen it: {:?}",
        harness.state().canvas_holds()
    );
    assert_ne!(
        harness.state().protocol_model().table_label(),
        Some("countries"),
        "reopening a saved choropleth must not pivot the held table onto countries"
    );

    // Close the reopened choropleth tab (`⌘W`) and verify Grid and Inspector again.
    harness_press_chord(&mut harness, egui::Modifiers::COMMAND, egui::Key::W);
    harness_open_inspector(&mut harness);
    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::View {
            node: filtered_node,
            view: NodeView::Grid,
        }
    );
    let after_reopen_close = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("filtered table grid drew after closing reopened choropleth");
    assert_eq!(after_reopen_close.rows, 25);
    assert_eq!(after_reopen_close.columns, expected_columns.len());
    assert_eq!(harness_live_grid_columns(&mut harness), expected_columns);
    let reads_after_reopen = harness
        .state()
        .inspector_reads()
        .expect("Inspector READS shows after closing reopened choropleth");
    assert!(
        reads_after_reopen.starts_with("ecommerce_orders_filtered_by_status \u{b7} 25"),
        "Inspector READS after reopening and closing choropleth must report 25 rows, got {reads_after_reopen:?}"
    );
}

/// Switching to Grid from an unsaved choropleth draft, or saving and closing a
/// choropleth over the opened root table (including a row whose country is
/// unmatched), restores the root table's full rows and columns on Grid, and
/// closing an edited saved choropleth asks once and restores Grid cleanly
/// without re-asking.
#[test]
fn closing_a_saved_choropleth_on_root_table_restores_all_rows_and_asks_once_when_edited() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::design::Mode;
    use brightfield_shell::protocol::NodeView;
    use brightfield_shell::startup::default_layout;
    use brightfield_shell::window::{Boot, MeridianApp};
    use brightfield_workbench::channel::ShelfChannel;
    use egui_kittest::Harness;

    let runner = crate::support::harness::runner();
    let root = scenes::scratch()
        .join("input")
        .join("choropleth_root_table_grid");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("input folder");
    let config_dir = root.join("config");
    std::fs::create_dir_all(&config_dir).expect("config folder");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config_dir);

    // 6 rows including 1 unmatched country (`Unspecified`): the joined table
    // filtered by `iso_a3 <> 'ATA'` has 5 rows + `iso_a3`, `countries` has 176
    // rows + geometry columns, and the root table itself has 6 rows + 3 columns.
    let csv = root.join("root_orders.csv");
    std::fs::write(
        &csv,
        "id,country,amount\n\
         1,France,10\n\
         2,UK,5\n\
         3,United Kingdom,2.5\n\
         4,Spain,1\n\
         5,Unspecified,4\n\
         6,France,3\n",
    )
    .expect("root orders CSV writes");

    let boot = Boot::open(csv.to_str().expect("utf-8 csv"), Flow::Vertical, None)
        .expect("root orders CSV opens");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner));
    app.set_history(Some(brightfield_protocol::HistoryStore::At(
        root.join("history"),
    )));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);

    harness_settle(&mut harness);
    let root_node = harness
        .state()
        .protocol_model()
        .table()
        .cloned()
        .expect("root table held");
    let expected_columns = vec![
        "id".to_string(),
        "country".to_string(),
        "amount".to_string(),
    ];

    // Pick choropleth (unsaved draft).
    harness_press_chord(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        egui::Key::N,
    );
    let at = harness
        .state()
        .four_square_cells()
        .expect("four-square shows")
        .iter()
        .position(|says| says.starts_with(MAP_SAYS))
        .expect("choropleth offered");
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().pick_suggestion(&ctx, at));
    harness_settle(&mut harness);
    harness_open_inspector(&mut harness);
    // While the choropleth draft is open over the 6-row table with 1 unmatched
    // country, READS names the joined step and counts its 5 matched rows
    // rather than misattributing 5 rows to `root_orders` or showing 176 rows.
    assert_eq!(
        harness.state().inspector_reads().as_deref(),
        Some("root_orders_countries \u{b7} 5 rows"),
        "Inspector READS on choropleth draft must name the joined step and its 5 drawn rows"
    );

    // Starting a grid operation form over the picked choropleth draft switches
    // the canvas to Grid (`needs_grid_switch`) without opening the close
    // question or dropping the draft.
    if harness.state().split_is_open() {
        harness_press_chord(&mut harness, egui::Modifiers::COMMAND, egui::Key::Backslash);
    }
    let generate_spec = brightfield_shell::operation_ui::generate_rows::ui()
        .expect("generate-rows operation spec exists");
    let ctx = harness.ctx.clone();
    for _ in 0..300 {
        let started = harness.state_mut().start_operation_spec(
            &ctx,
            generate_spec,
            brightfield_shell::operation_ui::Start::Cell,
            None,
        );
        let pending = harness
            .state()
            .operation_said()
            .is_some_and(|said| said.starts_with("Reading arc's description"));
        if started || !pending {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        harness.step();
    }
    harness_settle(&mut harness);
    assert!(
        harness.state().chart_doc().making().is_some(),
        "generate-rows operation form did not start over the choropleth draft: {:?}",
        harness.state().operation_said()
    );
    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::View {
            node: root_node.clone(),
            view: NodeView::Grid,
        },
        "starting an operation form over a non-split draft switches canvas to Grid"
    );
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "starting a grid operation over a picked choropleth draft must not open the close question"
    );
    assert!(
        harness.state().draft().is_some(),
        "starting a grid operation over a picked choropleth draft must keep the draft"
    );
    // Cancelling the operation form puts the canvas back on the choropleth
    // draft without popping the close question; saving with ⌘S then pressing
    // ⌘⌥G lands directly on `Grid · root_orders` with all 6 rows and 3 columns.
    harness_press_chord(&mut harness, egui::Modifiers::NONE, egui::Key::Escape);
    assert!(
        harness.state().chart_doc().making().is_none(),
        "Esc must cancel the operation form"
    );
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "cancelling the operation form must return to the choropleth draft without a modal"
    );
    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::Draft {
            table: root_node.clone(),
        },
        "cancelling the operation form must restore the choropleth draft canvas"
    );
    harness_press_chord(&mut harness, egui::Modifiers::COMMAND, egui::Key::S);
    harness_settle(&mut harness);
    harness_press_chord(&mut harness, egui::Modifiers::COMMAND, egui::Key::W);
    harness_settle(&mut harness);
    assert_eq!(harness.state().open_overlay(), None);
    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::View {
            node: root_node.clone(),
            view: NodeView::Grid,
        }
    );
    let after_draft_grid = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("root table grid drew after saving choropleth draft onto Grid");
    assert_eq!(after_draft_grid.rows, 6);
    assert_eq!(after_draft_grid.columns, expected_columns.len());
    assert_eq!(harness_live_grid_columns(&mut harness), expected_columns);

    // Reopen the saved choropleth from the spine, edit it, then press ⌘W to
    // close it onto the root table's Grid: internal navigation never raises a
    // blocking modal and restores the full 6-row root table directly.
    if harness.state().spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        harness_press_chord(
            &mut harness,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::B,
        );
    }
    let choro_row = harness
        .state()
        .spine_rows()
        .iter()
        .find(|row| {
            row.role == brightfield_shell::protocol::SpineRole::Asset
                && row.label.ends_with("_choropleth")
        })
        .map(|row| row.rect)
        .expect("saved choropleth row in spine");
    harness_click_at(&mut harness, choro_row.center());
    assert!(matches!(
        harness.state().canvas_holds(),
        CanvasHolds::Dashboard { .. }
    ));
    let profiles = harness
        .state()
        .protocol_model()
        .source()
        .expect("protocol source")
        .profiles
        .clone();
    assert!(
        harness.state_mut().chart_doc_mut().keep_shelf_column(
            0,
            ShelfChannel::Colour,
            "amount",
            &profiles
        ),
        "changing colour column on saved choropleth failed"
    );
    harness_settle(&mut harness);
    assert!(harness.state().has_unsaved_work());

    harness_press_chord(&mut harness, egui::Modifiers::COMMAND, egui::Key::W);
    harness_settle(&mut harness);
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "closing an edited saved choropleth onto Grid must not raise a blocking modal"
    );
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "close question must not re-open after CloseWithoutSaving"
    );
    harness_open_inspector(&mut harness);
    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::View {
            node: root_node,
            view: NodeView::Grid,
        }
    );
    let drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("root table grid drew");
    assert_eq!(
        drawn.rows, 6,
        "Grid must restore all 6 root rows including unmatched country, not 5 joined or 176 countries"
    );
    assert_eq!(drawn.columns, expected_columns.len());
    assert_eq!(harness_live_grid_columns(&mut harness), expected_columns);
    let reads = harness
        .state()
        .inspector_reads()
        .expect("Inspector READS shows");
    assert!(
        reads.starts_with("root_orders \u{b7} 6"),
        "Inspector READS must report all 6 root rows, got {reads:?}"
    );
}

/// A saved chart reading a `<table>_derived` query (generated for tables with
/// derived columns such as timestamp buckets) keeps its saved chart document
/// and unsaved edits when switching to Grid, asks no close question, and
/// displays the Protocol's table name in Inspector `READS`.
#[test]
fn saved_derived_chart_keeps_document_on_grid_switch_and_names_table_in_reads() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::design::Mode;
    use brightfield_shell::protocol::NodeView;
    use brightfield_shell::startup::default_layout;
    use brightfield_shell::window::{Boot, MeridianApp};
    use brightfield_workbench::channel::ShelfChannel;
    use egui_kittest::Harness;

    let runner = crate::support::harness::runner();
    let root = scenes::scratch()
        .join("input")
        .join("saved_derived_chart_grid");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("input folder");
    let config_dir = root.join("config");
    std::fs::create_dir_all(&config_dir).expect("config folder");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config_dir);

    let csv = root.join("events.csv");
    let mut body = String::from("seen,amount,score\n");
    for day in 1..=10_usize {
        body.push_str(&format!(
            "2024-02-{day:02} 10:00:00,{},{}\n",
            day * 10,
            day * 2
        ));
    }
    std::fs::write(&csv, body).expect("events CSV writes");

    let boot =
        Boot::open(csv.to_str().expect("utf-8 csv"), Flow::Vertical, None).expect("events opens");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner.clone()));
    app.set_history(Some(brightfield_protocol::HistoryStore::At(
        root.join("history"),
    )));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);

    harness_settle(&mut harness);
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .save_protocol(&ctx)
        .expect("protocol saves")
        .expect("protocol save succeeds");
    harness_settle(&mut harness);

    let dir = harness
        .state()
        .protocol_model()
        .source()
        .expect("protocol source")
        .dir
        .clone();
    let table_name = harness
        .state()
        .protocol_model()
        .table_label()
        .expect("table label")
        .to_string();
    let charts_dir = dir.join("charts");
    std::fs::create_dir_all(&charts_dir).expect("charts dir");
    let chart_file = charts_dir.join("derived_scatter.yaml");
    std::fs::write(
        &chart_file,
        format!(
            "data:\n  {table_name}_derived: \"SELECT *, amount * 2 AS doubled FROM \\\"{table_name}\\\"\"\n\
             plot:\n  - mark: dot\n    data: {{ from: {table_name}_derived }}\n    x: amount\n    y: score\n"
        ),
    )
    .expect("derived chart writes");

    let reopened = Boot::open(dir.to_str().expect("utf-8 dir"), Flow::Vertical, None)
        .expect("saved protocol reopens");
    let mut app = MeridianApp::headless_with_layout(reopened, default_layout(), Mode::Light)
        .running_with(Some(runner));
    app.set_history(Some(brightfield_protocol::HistoryStore::At(
        root.join("history"),
    )));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    harness_settle(&mut harness);

    let table_node = harness
        .state()
        .protocol_model()
        .table()
        .cloned()
        .expect("root table held");
    let proto = harness.state().protocol_model().protocol.clone();
    let derived_chart = format!("chart.{proto}.derived_scatter");

    // Open the saved derived chart via the Which chart sheet (starting from
    // Grid so Chart asks which reader of the table to open).
    harness_press_chord(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        egui::Key::G,
    );
    harness_press_chord(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        egui::Key::C,
    );
    assert_eq!(harness.state().open_overlay(), Some("which-chart"));
    let at = harness
        .state()
        .which_chart_choices()
        .and_then(|rows| {
            rows.iter()
                .position(|r| r == "derived_scatter \u{b7} chart")
        })
        .expect("derived_scatter offered in Which chart sheet");
    for _ in 0..at {
        harness_press_chord(&mut harness, egui::Modifiers::NONE, egui::Key::ArrowDown);
    }
    harness_press_chord(&mut harness, egui::Modifiers::NONE, egui::Key::Enter);
    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::Dashboard {
            node: derived_chart.clone(),
            table: table_node.clone(),
        }
    );
    assert!(harness.state().chart_doc().drawn_over.is_some());

    // Inspector READS substitutes the Protocol's table name rather than the
    // synthetic `_derived` query name.
    harness_open_inspector(&mut harness);
    assert_eq!(
        harness.state().inspector_reads().as_deref(),
        Some(format!("{table_name} \u{b7} 10 rows").as_str()),
        "Inspector READS should name the Protocol table rather than {table_name}_derived"
    );

    // Edit the saved derived chart, then switch to Grid (`⌘⌥G`): it must keep
    // the saved chart document and its unsaved edit without asking the close
    // question.
    let profiles = harness
        .state()
        .protocol_model()
        .source()
        .expect("protocol source")
        .profiles
        .clone();
    assert!(
        harness.state_mut().chart_doc_mut().keep_shelf_column(
            0,
            ShelfChannel::Y,
            "amount",
            &profiles
        ),
        "editing y channel on derived chart failed"
    );
    harness_settle(&mut harness);
    assert!(harness.state().has_unsaved_work());

    harness_press_chord(
        &mut harness,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        egui::Key::G,
    );
    assert_eq!(
        harness.state().open_overlay(),
        None,
        "switching from a saved derived chart to Grid must not ask the close question"
    );
    assert_eq!(
        harness.state().canvas_holds(),
        &CanvasHolds::View {
            node: table_node,
            view: NodeView::Grid,
        }
    );
    assert!(
        harness.state().chart_doc().drawn_over.is_some(),
        "saved derived chart document must stay loaded on Grid switch"
    );
    assert!(
        harness
            .state()
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/derived_scatter.yaml")),
        "saved derived chart spec_path must stay intact"
    );
    assert!(
        harness.state().has_unsaved_work(),
        "unsaved shelf edit on derived chart must be preserved across Grid switch"
    );
}
