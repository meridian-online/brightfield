//! The dashboard's screen: the author's claim leads as the pane's title with their line under it,
//! the controls the header had stay beside it, and the foot invites a drag only where a drag on
//! one chart filters another.

use std::path::Path;

use crate::support::harness::runner;
use crate::support::scenes::{self, Window};
use brightfield_protocol::layout::Flow;
use brightfield_shell::window::{Boot, CanvasHolds};
use brightfield_workbench::MIN_WINDOW_SIZE;

const CLAIM: &str = "Orders over 200 come from the South and the West";
const LINE: &str = "Four orders from one morning, in dollars.";

/// Two charts, the first larger, each of whose brushes filters the other.
const LINKED: &str = "\
params:
  sel: { select: crossfilter }
hconcat:
  - plot:
      - mark: dot
        data: { from: orders, filterBy: $sel }
        x: order_id
        y: amount
      - select: intervalXY
        as: $sel
    width: 700
    height: 500
  - plot:
      - mark: rectY
        data: { from: orders, filterBy: $sel }
        x: { bin: amount }
        y: { count: }
      - select: intervalX
        as: $sel
    width: 300
    height: 500
";

/// The same two charts with no brush on either.
const STILL: &str = "\
hconcat:
  - plot:
      - mark: dot
        data: { from: orders }
        x: order_id
        y: amount
  - plot:
      - mark: rectY
        data: { from: orders }
        x: { bin: amount }
        y: { count: }
";

const ORDERS: &str = "order_id,region,amount\n1,North,100\n2,South,250\n3,North,175\n4,West,320\n";

/// A Protocol of one table whose one dashboard is `dashboard`, run and trusted, open at `size`.
fn open(dir: &Path, dashboard: &str, size: egui::Vec2) -> Window {
    open_over(dir, ORDERS, dashboard, size)
}

/// [`open`], with `orders` read from the rows in `csv`.
fn open_over(dir: &Path, csv: &str, dashboard: &str, size: egui::Vec2) -> Window {
    scenes::scratch();
    for folder in ["data", "models", "dashboards"] {
        std::fs::create_dir_all(dir.join(folder)).expect("a folder");
    }
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).expect(name);
    write("data/orders.csv", csv);
    write(
        "models/01_orders.sql",
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv_auto('data/orders.csv');\n",
    );
    write(
        "arcform.yaml",
        "name: morning_orders\nengine: duckdb\nsteps:\n  - name: load_orders\n    sql: models/01_orders.sql\n",
    );
    write("dashboards/overview.yaml", dashboard);
    let out = brightfield_shell::run::arc_with_args(&runner(), dir, &["run"]);
    assert!(out.succeeded, "arc run: {}\n{}", out.stdout, out.stderr);
    let _ = brightfield_shell::trust::Store::current().trust(dir);
    let boot = Boot::open(
        &dir.join("arcform.yaml").to_string_lossy(),
        Flow::Vertical,
        None,
    )
    .expect("the Protocol opens");
    let mut win = Window::open(boot);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "opens on its dashboard, got {:?}",
        win.app.canvas_holds()
    );
    win
}

fn claimed(body: &str) -> String {
    format!("meta:\n  title: {CLAIM}\n  description: {LINE}\n{body}")
}

const ROOMY: egui::Vec2 = egui::vec2(1440.0, 900.0);

#[test]
fn the_claim_leads_and_every_header_control_stays() {
    for size in [ROOMY, egui::Vec2::from(MIN_WINDOW_SIZE)] {
        let dir = tempfile::tempdir().expect("a folder");
        let win = open(dir.path(), &claimed(LINKED), size);
        let drawn: Vec<&str> = win.drawn.iter().map(|(_, text)| text.as_str()).collect();
        for words in [CLAIM, LINE] {
            let times = drawn.iter().filter(|text| **text == words).count();
            assert_eq!(times, 1, "{size:?}: {words:?} is said once in {drawn:?}");
        }
        assert_eq!(win.app.title(), "morning_orders", "named for its Protocol");
        let header = win.app.pane_header().expect("a header").clone();
        let claim = header.claim.clone().expect("the claim drew");
        let title = header.title.expect("the claim is the title");
        assert!(!claim.cut, "{size:?}: nothing is cut short");
        let line = claim.line.expect("the line drew");
        assert!(line.top() >= title.bottom(), "{size:?}: the line is under");
        let switcher = header.switcher.expect("Grid and Chart stay");
        let new_chart = win
            .app
            .new_chart_button_drawn()
            .expect("New chart stays")
            .rect;
        assert!(
            title.right() <= new_chart.left() && new_chart.right() <= switcher.left(),
            "{size:?}: {title:?}, {new_chart:?} and {switcher:?} stand apart"
        );
        let pane = *win.app.canvas_panes().pane("map").expect("a pane");
        let page = win.app.chart_doc().raster_rect.expect("the page drew");
        assert!(page.top() >= claim.bottom, "{size:?}: the page clears it");
        assert!(pane.rect.contains_rect(title) && pane.rect.contains_rect(line));
        let foot = win.app.drag_invite().expect("the foot drew").band;
        assert!(page.bottom() <= foot.top(), "{size:?}: the foot clears it");
        // The larger view is still the larger one.
        let plots = &win.app.chart_doc().composed.plots;
        assert!(
            plots[0].rect.width > 1.5 * plots[1].rect.width,
            "{size:?}: the first chart leads"
        );
    }
}

/// A canvas too narrow for the claim beside the buttons puts it under them, and the buttons keep
/// their row.
#[test]
fn a_claim_under_the_controls_leaves_new_chart_on_their_row() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = open(dir.path(), &claimed(LINKED), ROOMY);
    let mut stacked = 0;
    for width in [900.0, 840.0, 780.0, 720.0, 660.0] {
        win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 640.0));
        win.settle();
        let header = win.app.pane_header().expect("a header").clone();
        if !header.claim.expect("the claim drew").under_controls {
            continue;
        }
        stacked += 1;
        let switcher = header.switcher.expect("Grid and Chart stay");
        let title = header.title.expect("the claim is the title");
        let new_chart = win.app.new_chart_button_drawn().map(|button| button.rect);
        let new_chart = new_chart.unwrap_or_else(|| panic!("{width}: New chart is gone"));
        assert!(
            new_chart.right() <= switcher.left() && new_chart.bottom() <= title.top(),
            "{width}: {new_chart:?}, {switcher:?} and {title:?} stand apart"
        );
    }
    assert!(
        stacked > 0,
        "no width here put the claim under the controls"
    );
}

#[test]
fn the_foot_invites_a_drag_only_where_one_filters() {
    let dir = tempfile::tempdir().expect("a folder");
    let win = open(dir.path(), &claimed(LINKED), ROOMY);
    assert_eq!(
        win.app.drag_invite().map(|foot| foot.words),
        Some("Drag across any chart to filter. Everything else follows.")
    );

    let dir = tempfile::tempdir().expect("a folder");
    let win = open(dir.path(), &claimed(STILL), ROOMY);
    assert_eq!(win.app.drag_invite(), None, "no chart here takes a drag");

    // The second chart is filtered by a selection that takes in the one the first one writes.
    let taken_in = LINKED
        .replacen(
            "sel: { select: crossfilter }",
            "sel: { select: crossfilter }\n  both: { select: intersect, include: $sel }",
            1,
        )
        .replacen(
            "- mark: rectY\n        data: { from: orders, filterBy: $sel }",
            "- mark: rectY\n        data: { from: orders, filterBy: $both }",
            1,
        );
    assert_eq!(taken_in.matches("$both").count(), 1);
    let dir = tempfile::tempdir().expect("a folder");
    let win = open(dir.path(), &claimed(&taken_in), ROOMY);
    assert_eq!(
        win.app.drag_invite().map(|foot| foot.words),
        Some("Drag across any chart to filter. Everything else follows.")
    );
}

#[test]
fn a_dashboard_with_no_claim_keeps_its_name() {
    let dir = tempfile::tempdir().expect("a folder");
    let win = open(dir.path(), LINKED, ROOMY);
    let header = win.app.pane_header().expect("a header");
    assert_eq!(header.claim, None);
    assert!(
        header.crumbs.iter().any(|(label, _)| label == "overview"),
        "{:?}",
        header.crumbs
    );
}

#[test]
fn a_claim_too_long_for_two_lines_steps_down_a_size() {
    let dir = tempfile::tempdir().expect("a folder");
    let long =
        "Orders over 200 come from the South and the West, and the North has not placed one \
                above 175 since the morning the shop opened its doors to all four regions";
    let text = format!("meta:\n  title: {long}\n{LINKED}");
    let win = open(dir.path(), &text, egui::Vec2::from(MIN_WINDOW_SIZE));
    let claim = win
        .app
        .pane_header()
        .and_then(|header| header.claim.clone())
        .expect("the claim drew");
    assert!(claim.size < 24.0, "set at {}", claim.size);
    assert_eq!(claim.line, None, "no line was written, so none is drawn");
}

#[test]
fn the_grid_of_the_table_has_no_claim() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = open(dir.path(), &claimed(LINKED), ROOMY);
    win.press("cmd-alt-g");
    win.settle();
    let header = win.app.pane_header().expect("a header");
    assert_eq!(header.claim, None);
    assert_eq!(win.app.drag_invite(), None);
    assert_eq!(win.app.title(), "morning_orders", "named for its Protocol");
}

/// One chart's header counts the columns its rows show beside the row count. A claim takes the
/// place of both, so no count is left standing beside it.
#[test]
fn a_claim_over_one_chart_has_no_column_count_beside_it() {
    const ONE: &str = "plot:\n  - mark: dot\n    data: { from: orders }\n    x: c0\n    y: c1\n";
    let row = |cell: &dyn Fn(usize) -> String| (0..40).map(cell).collect::<Vec<_>>().join(",");
    let mut csv = row(&|c| format!("c{c}")) + "\n";
    for r in 0..6 {
        csv.push_str(&(row(&|c| format!("{}", r * 7 + c)) + "\n"));
    }
    let dir = tempfile::tempdir().expect("a folder");
    let plain = open_over(dir.path(), &csv, ONE, ROOMY);
    assert!(plain.app.rows_beneath(), "{}", plain.said());
    assert!(
        plain.app.canvas_panes().rows_note.is_some(),
        "fixture check: every column fits"
    );
    let dir = tempfile::tempdir().expect("a folder");
    // Short, so that it leaves the count room to draw in.
    let short = format!("meta:\n  title: West leads\n{ONE}");
    let win = open_over(dir.path(), &csv, &short, ROOMY);
    assert!(win.app.rows_beneath(), "{}", win.said());
    assert!(win.app.pane_header().is_some_and(|h| h.claim.is_some()));
    assert_eq!(win.app.canvas_panes().rows_note, None);
}

/// Save writes a data file's own dashboard under the file's name. Its author then says what it
/// shows, and opening the Protocol again leads with that.
#[test]
fn a_dashboard_saved_over_a_data_file_leads_with_the_claim_written_into_it() {
    scenes::scratch();
    let dir = tempfile::tempdir().expect("a folder");
    let csv = dir.path().join("Morning Orders.csv");
    std::fs::write(
        &csv,
        "order_id,region,amount\n1,North,100\n2,South,250\n3,North,175\n4,West,320\n",
    )
    .expect("the data");
    let mut win = Window::open(Boot::data_file(&csv.to_string_lossy()).expect("it opens"));
    win.choose("show-chart");
    win.settle();
    assert_eq!(win.app.pane_header().and_then(|h| h.claim.clone()), None);
    win.choose("save-protocol");
    drop(win);
    let saved = std::fs::read_dir(dir.path().join("dashboards"))
        .expect("Save wrote the dashboard")
        .map(|entry| entry.expect("an entry").path())
        .next()
        .expect("a dashboard");
    let reopened = |text: Option<&str>| {
        if let Some(text) = text {
            std::fs::write(&saved, text).expect("the edit");
        }
        let manifest = dir.path().join("arcform.yaml");
        let boot = Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None).expect("reopens");
        let mut win = Window::open(boot);
        if !matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }) {
            win.choose("show-chart");
            win.settle();
        }
        let holds = format!("{:?}", win.app.canvas_holds());
        let claim = win.app.pane_header().and_then(|h| h.claim.clone());
        (holds, claim, win.app.title().to_owned())
    };
    let (holds, claim, _) = reopened(None);
    assert_eq!(claim, None, "{holds}: a file's name is no claim");

    let text = std::fs::read_to_string(&saved).expect("the dashboard");
    let title = text
        .lines()
        .find(|line| line.starts_with("  title:"))
        .expect("a title")
        .to_owned();
    let (holds, claim, window) = reopened(Some(&text.replacen(
        &title,
        &format!("  title: {CLAIM}\n  description: {LINE}"),
        1,
    )));
    let claim = claim.unwrap_or_else(|| panic!("{holds}, titled {window:?}: no claim"));
    assert!(claim.line.is_some(), "{holds}: its line is under it");
    assert_ne!(window, CLAIM, "the window is named for the Protocol");
}
