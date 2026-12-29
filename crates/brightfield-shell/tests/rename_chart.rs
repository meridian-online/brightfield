//! **A chart can be renamed, and the dashboards that name it follow.** Rename
//! chart (⇧F2) opens a name field over the chart on the canvas. A saved
//! chart's file is moved to the new name, each dashboard arranging it is
//! rewritten to name it so, and its spine row reads the new name. A new chart
//! not saved yet takes the name its Save writes, and nothing is written. A
//! refused name says why and leaves everything as it was. Over the table's own
//! generated dashboard, Rename chart is greyed and says why.

use crate::support::scenes;

use brightfield_keys::Availability;
use brightfield_protocol::HistoryStore;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::shelf::{RowEdit, SettingValue, TITLE_ROW};
use brightfield_shell::versions::Listing;
use brightfield_shell::window::CanvasHolds;
use brightfield_workbench::channel::ShelfChannel;

const RENAME_CHART: &str = "rename-chart";

const PLOT_OVER_PRICES: &str =
    "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";

fn opened() -> String {
    scenes::TWO_TABLES_OPENED.to_string()
}

fn folder(win: &scenes::Window) -> std::path::PathBuf {
    win.app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("a folder")
}

/// The two tables with a saved chart `a`, a dashboard `d` arranging it, and
/// `a` open on the canvas through the Which chart sheet.
fn chart_a_open(stem: &str, more: &[(&str, &str)]) -> scenes::Window {
    let mut files = vec![
        ("charts/a.yaml", PLOT_OVER_PRICES),
        ("dashboards/d.yaml", "vconcat:\n  - chart: a\n"),
    ];
    files.extend_from_slice(more);
    let mut win = scenes::two_tables(stem, &files);
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let at = win
        .app
        .which_chart_choices()
        .and_then(|rows| rows.iter().position(|r| r == "a · chart"))
        .expect("the sheet offers a");
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    win.settle();
    let proto = win.app.protocol_model().protocol.clone();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: format!("chart.{proto}.a"),
            table: opened(),
        },
        "{}",
        win.said()
    );
    win
}

/// Press ⇧F2, type `name` into the field it opens, and press Enter.
fn rename_by_key(win: &mut scenes::Window, name: &str) {
    win.press("shift-f2");
    assert_eq!(win.answered, [RENAME_CHART], "{}", win.said());
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.chord(egui::Modifiers::COMMAND, egui::Key::A);
    win.type_text(name);
    win.key(egui::Key::Enter);
    win.settle();
}

#[test]
fn the_renamed_charts_spine_row_reads_the_new_name() {
    let mut win = chart_a_open("renamerow", &[]);
    let dir = folder(&win);
    rename_by_key(&mut win, "spread");
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert!(dir.join("charts/spread.yaml").is_file(), "{}", win.said());
    assert!(!dir.join("charts/a.yaml").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/d.yaml")).expect("d"),
        "vconcat:\n  - chart: spread\n"
    );
    let proto = win.app.protocol_model().protocol.clone();
    let node = format!("chart.{proto}.spread");
    assert_eq!(win.app.protocol_model().held_chart(), Some(&node));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node,
            table: opened(),
        }
    );
    win.expand_spine();
    let rows: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .filter(|r| r.role == SpineRole::Asset)
        .map(|r| r.label.clone())
        .collect();
    assert!(rows.iter().any(|r| r == "spread"), "{rows:?}");
    assert!(!rows.iter().any(|r| r == "a"), "{rows:?}");
}

#[test]
fn a_name_taken_in_the_folder_is_refused_with_a_sentence() {
    let mut win = chart_a_open("renametaken", &[("charts/b.yaml", PLOT_OVER_PRICES)]);
    let dir = folder(&win);
    let ctx = win.ctx.clone();
    let refused = win
        .app
        .rename_chart(&ctx, "b")
        .expect_err("b is taken in charts/");
    assert!(refused.contains("already holds b.yaml"), "{refused}");
    assert!(dir.join("charts/a.yaml").is_file(), "a was moved");
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/d.yaml")).expect("d"),
        "vconcat:\n  - chart: a\n"
    );

    // From the field, the sentence is said where the name is typed, and the
    // field stays open for another.
    rename_by_key(&mut win, "b");
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    assert!(
        win.drawn
            .iter()
            .any(|(_, t)| t.contains("already holds b.yaml")),
        "the field does not say why"
    );
}

#[test]
fn renaming_a_draft_writes_nothing_and_the_save_uses_the_new_name() {
    let mut win = scenes::two_tables("renamedraft", &[]);
    let dir = folder(&win);
    win.press("cmd-alt-n");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();
    let renamed = win.app.rename_chart(&ctx, "spread").expect("the rename");
    assert_eq!(renamed, "spread");
    assert_eq!(win.app.draft().map(|d| d.name.as_str()), Some("spread"));
    assert!(
        !dir.join("charts").exists(),
        "the draft's rename wrote a file"
    );
    win.press("cmd-s");
    win.settle();
    assert!(dir.join("charts/spread.yaml").is_file(), "{}", win.said());
}

#[test]
fn rename_chart_is_greyed_over_the_tables_own_dashboard() {
    let mut win = scenes::two_tables("renamegrey", &[]);
    let Some(Availability::Missing(sentence)) = win.app.availability_of(RENAME_CHART) else {
        panic!(
            "Rename chart reads {:?} over the generated dashboard",
            win.app.availability_of(RENAME_CHART)
        );
    };
    assert_eq!(
        sentence,
        "Rename chart needs a new or saved chart. Open one first."
    );
    let toasts = win.app.toasts().len();
    win.press("shift-f2");
    assert!(win.answered.is_empty(), "{:?}", win.answered);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.toasts().len() > toasts, "nothing said why");
}

/// A dashboard that cannot be written does not keep the window on the chart's
/// old file: the window follows the renamed file and says which dashboard did
/// not follow.
/// Restores a file's or folder's mode when dropped, so a failed assertion
/// leaves no read-only entry behind.
#[cfg(unix)]
struct Restore(std::path::PathBuf, u32);

#[cfg(unix)]
impl Drop for Restore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(self.1));
    }
}

#[cfg(unix)]
#[test]
fn a_dashboard_that_cannot_follow_leaves_the_window_on_the_renamed_file() {
    use std::os::unix::fs::PermissionsExt;
    let mut win = chart_a_open("renamestuck", &[]);
    let dir = folder(&win);
    let d = dir.join("dashboards/d.yaml");
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o444)).expect("read-only");
    let restore = Restore(d.clone(), 0o644);
    let ctx = win.ctx.clone();
    let toasts = win.app.toasts().len();
    let renamed = win.app.rename_chart(&ctx, "spread");
    drop(restore);
    assert_eq!(renamed.as_deref(), Ok("spread"));
    win.settle();
    assert!(dir.join("charts/spread.yaml").is_file());
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the chart names its file");
    assert!(spec.ends_with("charts/spread.yaml"), "{}", spec.display());
    let proto = win.app.protocol_model().protocol.clone();
    assert_eq!(
        win.app.protocol_model().held_chart(),
        Some(&format!("chart.{proto}.spread"))
    );
    assert!(
        win.app.toasts().len() > toasts,
        "nothing said d.yaml did not follow"
    );
}

#[test]
fn enter_submits_rename_chart_even_when_the_field_has_lost_focus() {
    let mut win = chart_a_open("renameunfocused", &[]);
    let dir = folder(&win);
    win.press("shift-f2");
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.chord(egui::Modifiers::COMMAND, egui::Key::A);
    win.type_text("spread");

    // Clicking the modal card outside the input takes focus off the TextEdit.
    // The modal footer still advertises `Enter rename`, so Enter must submit.
    let title_rect = win
        .drawn
        .iter()
        .find_map(|(rect, text)| (text == "Rename chart").then_some(*rect))
        .expect("Rename chart modal title drawn");
    win.click(title_rect.center());
    assert_eq!(
        win.app.open_overlay(),
        Some("rename-chart"),
        "clicking inside the card keeps the modal open"
    );
    assert!(
        win.ctx.memory(|m| m.focused()).is_none(),
        "clicking the card header took focus off the name field"
    );

    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert!(dir.join("charts/spread.yaml").is_file(), "{}", win.said());
    assert!(!dir.join("charts/a.yaml").exists());
}

#[test]
fn enter_submits_rename_chart_on_a_draft_and_releases_focus() {
    let mut win = scenes::two_tables("renamedraftenter", &[]);
    let dir = folder(&win);
    win.press("cmd-alt-n");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();

    // Open with Shift-F2 and submit with Enter without clicking Rename.
    win.press("shift-f2");
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.chord(egui::Modifiers::COMMAND, egui::Key::A);
    win.type_text("draft_spread");
    // Send Enter in a single frame and verify focus is surrendered immediately.
    win.frame(egui::Modifiers::NONE, vec![scenes::press(egui::Key::Enter)]);
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert_eq!(
        win.ctx.memory(|m| m.focused()),
        None,
        "closing Rename chart by Enter surrenders field focus immediately"
    );
    assert_eq!(
        win.app.draft().map(|d| d.name.as_str()),
        Some("draft_spread")
    );
    assert!(!dir.join("charts").exists());
}

#[test]
fn enter_submits_rename_chart_with_same_frame_text_and_after_a_refusal() {
    let mut win = chart_a_open("renameimmediate", &[("charts/b.yaml", PLOT_OVER_PRICES)]);
    let dir = folder(&win);

    // Type a taken name and press Enter in the same frame: TextEdit still
    // receives the text before Enter submits, and the refusal keeps the modal
    // open with focus on the field.
    win.press("shift-f2");
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.chord(egui::Modifiers::COMMAND, egui::Key::A);
    win.frame(
        egui::Modifiers::NONE,
        vec![
            egui::Event::Text("b".to_owned()),
            scenes::press(egui::Key::Enter),
        ],
    );
    assert_eq!(
        win.app.open_overlay(),
        Some("rename-chart"),
        "a taken name keeps the modal open"
    );

    // On the very next frame after refusal (with no intermediate repaint),
    // typing a replacement name and pressing Enter must still work.
    win.frame(
        egui::Modifiers::COMMAND,
        vec![scenes::chord(egui::Modifiers::COMMAND, egui::Key::A)],
    );
    win.frame(
        egui::Modifiers::NONE,
        vec![
            egui::Event::Text("spread".to_owned()),
            scenes::press(egui::Key::Enter),
        ],
    );
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert!(dir.join("charts/spread.yaml").is_file(), "{}", win.said());
    assert!(!dir.join("charts/a.yaml").exists());
}

#[test]
fn enter_submits_rename_chart_after_tabbing_to_the_rename_button() {
    let mut win = chart_a_open("renametab", &[]);
    let dir = folder(&win);
    win.press("shift-f2");
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.chord(egui::Modifiers::COMMAND, egui::Key::A);
    win.type_text("tabbed");
    win.key(egui::Key::Tab);
    win.frame(egui::Modifiers::NONE, vec![scenes::press(egui::Key::Enter)]);
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert_eq!(
        win.ctx.memory(|m| m.focused()),
        None,
        "closing Rename chart after Tab + Enter surrenders focus immediately"
    );
    assert!(dir.join("charts/tabbed.yaml").is_file(), "{}", win.said());
    assert!(!dir.join("charts/a.yaml").exists());
}

#[test]
fn enter_submits_without_waiting_a_frame_after_shift_f2_and_esc_still_cancels() {
    let mut win = chart_a_open("renamefast", &[]);
    let dir = folder(&win);

    // Open with Shift-F2 (single frame, no settle) and cancel with Esc.
    win.frame(
        egui::Modifiers::SHIFT,
        vec![scenes::chord(egui::Modifiers::SHIFT, egui::Key::F2)],
    );
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.frame(
        egui::Modifiers::NONE,
        vec![scenes::press(egui::Key::Escape)],
    );
    assert_eq!(win.app.open_overlay(), None, "Esc cancels Rename chart");
    assert!(dir.join("charts/a.yaml").is_file());

    // Open again with Shift-F2 (single frame, no settle), immediately replace
    // the name and press Enter.
    win.frame(
        egui::Modifiers::SHIFT,
        vec![scenes::chord(egui::Modifiers::SHIFT, egui::Key::F2)],
    );
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.frame(
        egui::Modifiers::COMMAND,
        vec![scenes::chord(egui::Modifiers::COMMAND, egui::Key::A)],
    );
    win.frame(
        egui::Modifiers::NONE,
        vec![
            egui::Event::Text("fast".to_owned()),
            scenes::press(egui::Key::Enter),
        ],
    );
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert!(dir.join("charts/fast.yaml").is_file(), "{}", win.said());
    assert!(!dir.join("charts/a.yaml").exists());
}

/// Open the console on its Versions tab and settle so the Versions panel
/// syncs and renders.
fn show_versions(win: &mut scenes::Window) {
    win.console_tab(crate::support::harness::ConsoleTab::Versions);
    win.settle();
}

/// Edit the held chart's x-axis title and press Cmd+S to record a new version.
fn edit_title_and_save(win: &mut scenes::Window, title: &str) {
    let edit = RowEdit {
        channel: ShelfChannel::X,
        row: TITLE_ROW,
        value: SettingValue::Text(title.to_owned()),
    };
    assert!(
        win.app.chart_doc_mut().set_axis_row(0, &edit),
        "title edit holds"
    );
    win.settle();
    win.press("cmd-s");
    win.settle();
}

#[test]
fn renaming_a_saved_chart_moves_its_version_history_and_versions_panel_shows_it() {
    let mut win = chart_a_open("renamehist", &[]);
    let dir = folder(&win);
    let history_tmp = tempfile::tempdir().expect("history store dir");
    let store = HistoryStore::At(history_tmp.path().join("store"));
    win.app.set_history(Some(store.clone()));

    edit_title_and_save(&mut win, "First price title");
    edit_title_and_save(&mut win, "Second price title");

    show_versions(&mut win);
    let old_file = dir.join("charts/a.yaml");
    let before = store.versions(&old_file).expect("versions before rename");
    assert!(
        before.versions.len() >= 2,
        "expected recorded versions before rename: {:#?}",
        before.versions
    );
    let before_ids: Vec<String> = before.versions.iter().map(|v| v.id.clone()).collect();
    let before_texts: Vec<String> = before_ids
        .iter()
        .map(|id| store.read_version(&old_file, id).expect("read before"))
        .collect();
    match win.app.chart_doc().versions().listing() {
        Listing::Listed { head, rows } => {
            assert!(
                head.starts_with("charts/a.yaml"),
                "Versions panel lists charts/a.yaml before rename: {head}"
            );
            let row_ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
            assert_eq!(row_ids, before_ids);
        }
        other => panic!("expected Versions listing before rename, got {other:?}"),
    }

    rename_by_key(&mut win, "spread");
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());

    let new_file = dir.join("charts/spread.yaml");
    assert!(new_file.is_file(), "{}", win.said());
    assert!(!old_file.exists());

    // Local snapshot store moved to the new path and cleared the old path.
    let after = store.versions(&new_file).expect("versions after rename");
    let after_ids: Vec<String> = after.versions.iter().map(|v| v.id.clone()).collect();
    assert_eq!(after_ids, before_ids, "all versions followed the rename");
    let after_texts: Vec<String> = after_ids
        .iter()
        .map(|id| store.read_version(&new_file, id).expect("read after"))
        .collect();
    assert_eq!(after_texts, before_texts, "snapshot bytes match");
    assert!(
        store
            .versions(&old_file)
            .expect("old path lists")
            .versions
            .is_empty(),
        "old path keeps no history after rename"
    );

    // Protocol version log names the new path and no longer names the old path.
    let log = arc::spec::read_versions(&dir).expect("version log reads");
    assert!(
        log.iter().any(|l| l.file == "charts/spread.yaml"),
        "log names charts/spread.yaml: {log:#?}"
    );
    assert!(
        !log.iter().any(|l| l.file == "charts/a.yaml"),
        "log no longer names charts/a.yaml: {log:#?}"
    );

    // The Versions panel updates to the new path and can step back to an older version.
    match win.app.chart_doc().versions().listing() {
        Listing::Listed { head, rows } => {
            assert!(
                head.starts_with("charts/spread.yaml"),
                "Versions panel lists charts/spread.yaml after rename: {head}"
            );
            let row_ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
            assert_eq!(row_ids, before_ids);
        }
        other => panic!("expected Versions listing after rename, got {other:?}"),
    }
    // Move cursor to the second (older) version and step back to it cleanly.
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(win.app.chart_doc_mut().move_version_cursor(true));
    assert!(
        win.app.chart_doc_mut().step_back_to_cursor(),
        "stepping back to a pre-rename version works after rename"
    );
}

#[test]
fn renaming_a_saved_dashboard_moves_its_version_history() {
    let mut win = scenes::two_tables(
        "renamedashhist",
        &[("dashboards/overview.yaml", PLOT_OVER_PRICES)],
    );
    let dir = folder(&win);
    let history_tmp = tempfile::tempdir().expect("history store dir");
    let store = HistoryStore::At(history_tmp.path().join("store"));
    win.app.set_history(Some(store.clone()));

    // Open dashboards/overview.yaml via the Which chart sheet.
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let at = win
        .app
        .which_chart_choices()
        .and_then(|rows| rows.iter().position(|r| r == "overview · dashboard"))
        .expect("the sheet offers overview");
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    win.settle();

    edit_title_and_save(&mut win, "Dashboard title v1");
    edit_title_and_save(&mut win, "Dashboard title v2");

    let old_file = dir.join("dashboards/overview.yaml");
    let before_ids: Vec<String> = store
        .versions(&old_file)
        .expect("before")
        .versions
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert!(before_ids.len() >= 2, "{before_ids:?}");

    rename_by_key(&mut win, "summary");
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());

    let new_file = dir.join("dashboards/summary.yaml");
    assert!(new_file.is_file(), "{}", win.said());
    let after_ids: Vec<String> = store
        .versions(&new_file)
        .expect("after")
        .versions
        .into_iter()
        .map(|v| v.id)
        .collect();
    assert_eq!(after_ids, before_ids);
    assert!(store
        .versions(&old_file)
        .expect("old empty")
        .versions
        .is_empty());

    show_versions(&mut win);
    match win.app.chart_doc().versions().listing() {
        Listing::Listed { head, rows } => {
            assert!(
                head.starts_with("dashboards/summary.yaml"),
                "Versions panel lists dashboards/summary.yaml: {head}"
            );
            assert_eq!(rows.len(), before_ids.len());
        }
        other => panic!("expected Versions listing for renamed dashboard, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn a_history_move_failure_still_renames_the_chart_and_warns() {
    use std::os::unix::fs::PermissionsExt;

    let mut win = chart_a_open("renamehistwarn", &[]);
    let dir = folder(&win);
    let history_tmp = tempfile::tempdir().expect("history store dir");
    let store_root = history_tmp.path().join("store");
    let store = HistoryStore::At(store_root.clone());
    win.app.set_history(Some(store.clone()));

    edit_title_and_save(&mut win, "Saved before read-only store");
    assert!(
        !store
            .versions(&dir.join("charts/a.yaml"))
            .expect("before")
            .versions
            .is_empty(),
        "version recorded before locking store"
    );

    // Make the store root read-only so moving the snapshot directory fails.
    std::fs::set_permissions(&store_root, std::fs::Permissions::from_mode(0o555))
        .expect("read-only store root");
    let restore = Restore(store_root.clone(), 0o755);
    let ctx = win.ctx.clone();
    let toasts_before = win.app.toasts().len();
    let renamed = win.app.rename_chart(&ctx, "spread");
    drop(restore);

    assert_eq!(renamed.as_deref(), Ok("spread"));
    win.settle();
    assert!(dir.join("charts/spread.yaml").is_file());
    assert!(
        win.app.toasts().len() > toasts_before,
        "expected a warning toast about version history: {}",
        win.said()
    );
    assert!(
        win.drawn
            .iter()
            .any(|(_, t)| t.contains("could not move its version history")),
        "expected warning toast text about version history: {}",
        win.said()
    );
    // Restoring 0o755 on the directory lets the temp store delete cleanly.
    history_tmp
        .close()
        .expect("restored store directory deletes cleanly");
}

#[test]
fn versions_panel_tracks_a_draft_instead_of_the_tables_own_dashboard() {
    let mut win = scenes::two_tables("draftversions", &[]);
    let dir = folder(&win);
    let history_tmp = tempfile::tempdir().expect("history store dir");
    let store = HistoryStore::At(history_tmp.path().join("store"));
    win.app.set_history(Some(store.clone()));

    // Give the table's own dashboard a recorded version so reverting the draft
    // branch in `sync_versions` would visibly leak that dashboard's listing.
    edit_title_and_save(&mut win, "Table dashboard saved");
    show_versions(&mut win);
    match win.app.chart_doc().versions().listing() {
        Listing::Listed { head, .. } => {
            assert!(
                head.starts_with("dashboards/"),
                "expected table dashboard versions before opening draft: {head}"
            );
        }
        other => panic!("expected table dashboard listing, got {other:?}"),
    }

    // Unpicked four-square draft has no target chart file, so Versions falls
    // back to the Protocol's own versions (here empty) rather than showing the
    // table dashboard's versions.
    win.press("cmd-alt-n");
    win.settle();
    assert!(
        win.app.chart_doc().versions().lists_protocol(),
        "unpicked draft with no chart file should fall back to Protocol versions"
    );
    assert_eq!(
        win.app.chart_doc().versions().listing(),
        &Listing::Empty,
        "unpicked draft should not show the table dashboard's versions"
    );

    // Picking a suggestion gives the draft a target file with no versions yet.
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();
    assert!(
        !win.app.chart_doc().versions().lists_protocol(),
        "picked draft should track its own chart file rather than Protocol versions"
    );
    assert_eq!(
        win.app.chart_doc().versions().listing(),
        &Listing::Empty,
        "picked draft with no history should be Empty, not the table dashboard's versions"
    );

    // Recording an unsaved version under the draft's target file shows it in Versions.
    let draft_name = win.app.draft().expect("a picked draft").name.clone();
    let draft_file = dir.join("charts").join(format!("{draft_name}.yaml"));
    brightfield_protocol::record_unsaved(&store, &draft_file, PLOT_OVER_PRICES, &[])
        .expect("record unsaved draft version");
    win.app.chart_doc_mut().versions_mut().invalidate();
    win.settle();
    match win.app.chart_doc().versions().listing() {
        Listing::Listed { head, rows } => {
            assert!(
                head.starts_with(&format!("charts/{draft_name}.yaml")),
                "Versions panel lists the draft's target file: {head}"
            );
            assert_eq!(rows.len(), 1);
        }
        other => panic!("expected draft Versions listing, got {other:?}"),
    }
}
