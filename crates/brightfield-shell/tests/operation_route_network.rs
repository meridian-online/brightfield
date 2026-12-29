//! `route-network` in the window: opens with no start/end guessed (leaving
//! arc's refusal on the status band and keeping nothing), then previews the
//! cheapest path over a four-link network and `reach` with `start` alone,
//! keeps on Enter, saves, reopens, and runs.

use crate::support::operations::OpWindow;

const FILE: &str = "links.csv";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_making(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn click_in_inspector(win: &mut OpWindow, text: &str, nth: usize) {
    let matches: Vec<egui::Pos2> = win
        .text_rects
        .iter()
        .filter(|(drawn, rect)| drawn == text && rect.min.x > 1000.0)
        .map(|(_, rect)| rect.center())
        .collect();
    let at = matches
        .get(nth)
        .copied()
        .unwrap_or_else(|| panic!("no inspector text {text:?} #{nth} drawn: {:?}", win.texts));
    win.click(at);
}

#[test]
fn route_network_waits_for_start_and_end_then_previews_path_and_reach() {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "from,to,cost\nA,B,1\nB,D,2\nA,C,10\nC,D,1\n",
        |_| {},
    )
    .with_height(1400.0);
    win.cursor_on("from");

    until_making(&mut win, |w| w.palette("route-network"));
    win.settle_reads();
    let draft = win.making().expect("route-network draft");
    assert_eq!(draft.value("from_column"), Some("from"));
    assert_eq!(draft.value("to_column"), Some("to"));
    assert_eq!(draft.value("start"), None);
    assert_eq!(draft.value("end"), None);

    // Before `start` and `end` are typed: status band names the missing value
    // in arc's words and Enter keeps nothing.
    let said = win
        .said()
        .expect("missing start should be reported on the status band");
    assert!(
        said.contains("start"),
        "expected missing start, got {said:?}"
    );
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty(), "cannot keep without start and end");

    // Pick `cost` as `cost_column` (third column picker in the form -> nth 2) and type start/end.
    click_in_inspector(&mut win, "cost", 2);
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("route-network-start")));
    win.settle();
    win.type_text("'A'");
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("route-network-end")));
    win.settle();
    win.type_text("'D'");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_columns(),
        vec!["step", "place", "cost", "total_cost"]
    );
    // Cheapest path A -> B (1) -> D (2) = total_cost 3.
    assert_eq!(win.grid_cell(0, "place").as_deref(), Some("A"));
    assert_eq!(win.grid_cell(1, "place").as_deref(), Some("B"));
    assert_eq!(win.grid_cell(2, "place").as_deref(), Some("D"));
    assert_eq!(win.grid_cell(2, "total_cost").as_deref(), Some("3.0"));

    // Switch to `reach`: `end` is cleared, and `start` alone previews reachable places.
    click_in_inspector(&mut win, "Reachable places", 0);
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("end"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["place", "total_cost", "links"]);

    // Limit `max_cost` to 3 (reaches A, B, D; excludes C at cost 10).
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("route-network-max_cost")));
    win.settle();
    win.type_text("3");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "links_routed");

    win.save().expect("save records route-network");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("onager_pth_dijkstra"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let places = reopened.db_text(&format!(
        "SELECT place FROM \"{step_name}\" ORDER BY total_cost, place"
    ));
    assert_eq!(places, vec!["A", "B", "D"]);
}
