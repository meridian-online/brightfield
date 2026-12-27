//! `write-feed` end-to-end: find from the palette, confirm the Destination
//! modal, enter the feed link, preview RSS 2.0 XML live via `webbed` without
//! writing `exports/`, keep, save, reopen, run, inspect the written RSS file
//! and post-Run Inspector summary, then edit in place to Atom mode and re-run.

use std::time::{Duration, Instant};

use brightfield_shell::operation_ui::write_feed::{AUTHOR_FIELD, LINK_FIELD};
use brightfield_shell::protocol::{SinkOutputTarget, EDIT_STEP, REVEAL_IN_FINDER};
use brightfield_workbench::RunState;

use crate::support::operations::OpWindow;

const POSTS_CSV: &str = "\
title,url,summary,published
First Post,https://example.com/1,Hello world,2026-01-10 09:00:00
Second Post,https://example.com/2,More news,2026-01-11 10:30:00
";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn start_from_palette(win: &mut OpWindow, query: &str) {
    win.cursor_on("title");
    for _ in 0..600 {
        win.key(egui::Key::Space);
        assert_eq!(win.app.open_overlay(), Some("palette"));
        win.settle();
        win.type_text(query);
        win.key(egui::Key::Enter);
        win.settle();
        if win.app.open_overlay() == Some("destination") {
            return;
        }
        assert!(
            reading_description(win),
            "expected Destination modal or pending description, got overlay={:?} said={:?}",
            win.app.open_overlay(),
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never arrived for {query}");
}

fn open_edit_step(win: &mut OpWindow) {
    for _ in 0..600 {
        win.click_text(EDIT_STEP);
        win.settle();
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never arrived for Edit step");
}

fn focus(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    win.settle();
}

fn leave(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(id)));
    win.settle();
}

fn show_inspector(win: &mut OpWindow) {
    if !win.texts.iter().any(|t| t == "Columns") && !win.texts.iter().any(|t| t == "STEP") {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    if win.texts.iter().any(|t| t == "Columns") && win.texts.iter().any(|t| t == "Inspector") {
        win.click_text("Inspector");
        win.settle();
    }
}

fn cmd_s_close_form(win: &mut OpWindow) {
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    let started = Instant::now();
    while win.making().is_some() {
        assert!(
            started.elapsed().as_secs() < 30,
            "Cmd+S never closed form: {:?}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(10));
        win.settle();
    }
    win.settle();
}

#[test]
fn write_feed_palette_rss_preview_run_summary_and_edit_to_atom() {
    let mut win = OpWindow::on_inline_csv_prepared("posts.csv", POSTS_CSV, |_| {});
    start_from_palette(&mut win, "write-feed");

    // Confirm default `exports/posts.xml` into the Operation form.
    win.key(egui::Key::Enter);
    win.settle();
    let draft = win.making().expect("write-feed form opens");
    assert_eq!(draft.long_name, "write-feed");
    assert_eq!(draft.value("path"), Some("exports/posts.xml"));
    assert_eq!(draft.value("title"), Some("posts"));
    assert_eq!(draft.value("item_title"), Some("title"));
    assert_eq!(draft.value("link"), None);
    assert!(
        !win.dir().join("exports").exists(),
        "opening form must not create exports/"
    );

    // Without a link, Enter refuses with arc's need.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("write-feed needs link"));

    // Fill link and check live RSS 2.0 preview without writing files.
    focus(&mut win, LINK_FIELD);
    win.type_text("https://example.com/news");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_cell(0, "line")
            .is_some_and(|line| line.contains("<rss version=\"2.0\">")),
        "RSS preview should open with <rss version=\"2.0\">: {:?}",
        win.grid_cell(0, "line")
    );
    assert!(!win.dir().join("exports").exists());

    // Keep and Save.
    leave(&mut win, LINK_FIELD);
    win.key(egui::Key::Enter);
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "posts_feed");

    win.save().expect("save records write-feed");
    assert!(win.manifest_steps().iter().any(|s| s == "posts_feed"));
    assert!(!win.dir().join("exports").exists());

    // Reopen, Run, and check written RSS 2.0 XML + post-Run Inspector summary.
    let mut reopened = win.reopen();
    reopened.run_to_end();
    let feed_path = reopened.dir().join("exports/posts.xml");
    assert!(
        feed_path.is_file(),
        "Run must write exports/posts.xml: {}",
        reopened.banners()
    );
    let rss = std::fs::read_to_string(&feed_path).expect("read written RSS");
    assert!(rss.contains("<rss version=\"2.0\">"), "{rss}");
    assert!(rss.contains("<title>First Post</title>"), "{rss}");
    assert!(rss.contains("<title>Second Post</title>"), "{rss}");

    reopened.show_grid_of("posts_feed");
    show_inspector(&mut reopened);
    let expected_bytes = std::fs::metadata(&feed_path).expect("metadata").len();
    let summary = reopened
        .app
        .inspected_sink_output()
        .expect("post-Run sink summary")
        .clone();
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/posts.xml".to_string(),
            full_path: feed_path.clone(),
            bytes: Some(expected_bytes),
        }
    );
    assert!(reopened.texts.iter().any(|t| t == REVEAL_IN_FINDER));

    // Edit step in place to Atom mode: switching to Atom auto-proposes the
    // table's temporal column (`published`) even when Edit step was opened from
    // the sink step's Inspector. Then set author/item_link, save, and re-run.
    open_edit_step(&mut reopened);
    assert!(
        reopened
            .app
            .making()
            .expect("edit making")
            .with
            .columns
            .iter()
            .any(|c| c == "published"),
        "Edit step must populate target table columns"
    );
    reopened.click_text("Atom");
    reopened.settle();
    assert_eq!(
        reopened.making().expect("edit draft").value("item_date"),
        Some("published"),
        "switching to Atom in Edit step must auto-propose the temporal column"
    );
    focus(&mut reopened, AUTHOR_FIELD);
    reopened.type_text("Meridian News");
    leave(&mut reopened, AUTHOR_FIELD);
    {
        let making = reopened
            .app
            .chart_doc_mut()
            .making_mut()
            .expect("edit draft");
        making.draft.set("item_link", "url".to_string());
    }
    reopened.settle_reads();
    cmd_s_close_form(&mut reopened);
    assert!(reopened
        .model_of("posts_feed")
        .contains("http://www.w3.org/2005/Atom"));
    reopened.show_grid_of("posts_feed");
    show_inspector(&mut reopened);
    assert_eq!(
        reopened.app.protocol_model().step_run_state("posts_feed"),
        RunState::StaleOwnEdit
    );

    reopened.run_to_end();
    let atom = std::fs::read_to_string(&feed_path).expect("read written Atom");
    assert!(atom.contains("http://www.w3.org/2005/Atom"), "{atom}");
    assert!(atom.contains("<name>Meridian News</name>"), "{atom}");
    assert!(atom.contains("<title>First Post</title>"), "{atom}");
}
