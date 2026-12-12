//! `find-itemsets` in the window: co-occurrence item pairs and directed
//! association rules with support, confidence, and lift, preview live, and
//! keep on Enter / Save / reopen.

use crate::support::operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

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

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_making(win, |win| win.press("b"));
    win.settle_reads();
}

#[test]
fn find_itemsets_switches_pairs_and_rules_previews_live_and_saves() {
    // Append extra rows sharing `order = 1` and `order = 2` so baskets hold
    // multiple items and produce real pairs and association rules.
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(WITH_NULLS))
            .expect("fixture copy opens");
        writeln!(file, "Berkeley,28,1,1.5").expect("write basket 1 item 2");
        writeln!(file, "Concord,40,1,3.125").expect("write basket 1 item 3");
        writeln!(file, "Alameda,28,2,2.25").expect("write basket 2 item 2");
    });
    start_with_key(&mut win, "city");
    let draft = win.making().expect("find-itemsets draft");
    assert_eq!(draft.long_name, "find-itemsets");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("transaction_column"), Some("order"));
    assert_eq!(draft.value("item_column"), Some("city"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let pair_cols = win.grid_columns();
    assert!(
        pair_cols.contains(&"item_a".to_string()) && pair_cols.contains(&"lift".to_string()),
        "pairs preview columns: {pair_cols:?}"
    );

    win.click_text("association rules");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("rules"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let rule_cols = win.grid_columns();
    assert!(
        rule_cols.contains(&"antecedent".to_string())
            && rule_cols.contains(&"confidence".to_string()),
        "rules preview columns: {rule_cols:?}"
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_itemsets", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records find-itemsets");
    let step_name = format!("{}_itemsets", win.table());
    assert!(
        win.manifest_steps().contains(&step_name),
        "{:?}",
        win.manifest_steps()
    );

    let reopened = win.reopen();
    assert!(
        reopened.manifest_steps().contains(&step_name),
        "{:?}",
        reopened.manifest_steps()
    );
}

#[test]
fn find_itemsets_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Find items that occur together");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("find-itemsets"));
    assert_eq!(win.making(), Some(from_key));
}
