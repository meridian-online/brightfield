//! `manage-ddl` in the window: preview views, new tables, isolated table
//! alterations, truncates, drops, and index creation, keep on Enter, Save, and
//! reopen.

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

fn start_with_key(win: &mut OpWindow) {
    win.cursor_on("city");
    until_making(win, |win| win.press("ctrl-t"));
    win.settle_reads();
}

#[test]
fn manage_ddl_previews_view_table_alter_and_saves_with_reopen() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let draft = win.making().expect("manage-ddl draft");
    assert_eq!(draft.long_name, "manage-ddl");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("action"), Some("create_view"));
    assert_eq!(draft.value("source"), Some(win.table().as_str()));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns().len(), 4, "{:?}", win.grid_columns());

    // Switch to `create table` and verify the empty declared schema previews.
    win.click_text("create table");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("action"), Some("create_table"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id"]);

    // Switch to `alter table` (defaults to `add_column` on the cursor table).
    // Preview shows the added column without mutating the base table.
    win.click_text("alter table");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("action"), Some("alter_table"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "new_column"),
        "{:?}",
        win.grid_columns()
    );

    // Switch back to `create view`, keep on Enter, Save, and reopen.
    win.click_text("create view");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("action"), Some("create_view"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns().len(), 4, "{:?}", win.grid_columns());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_ddl_create_view");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records manage-ddl");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "table_ddl_create_view"),
        "{:?}",
        win.manifest_steps()
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_ddl_create_view");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns().len(), 4);
}

#[test]
fn manage_ddl_validates_non_tabular_actions_and_keeps_drop_table() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);

    // `create index` validates against the table in front and keeps cleanly.
    win.click_text("create index");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("action"), Some("create_index"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // `drop table` validates against the table in front and can be kept & saved.
    win.click_text("drop table");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("action"), Some("drop_table"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_ddl_drop_table");

    win.save().expect("save records drop_table manage-ddl");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "table_ddl_drop_table"),
        "{:?}",
        win.manifest_steps()
    );

    // Viewing the saved `drop_table` step exposes no table in front, so
    // opening `manage-ddl` there starts cleanly on `create_table` rather than
    // seeding `create_view` with the nonexistent step name.
    let mut reopened = win.reopen();
    reopened.show_grid_of("table_ddl_drop_table");
    reopened.settle();
    let spec = brightfield_shell::operation_ui::spec("manage-ddl").expect("manage-ddl is built");
    until_making(&mut reopened, |win| {
        win.app.start_operation_spec(
            &win.ctx,
            spec,
            brightfield_shell::operation_ui::Start::Cell,
            None,
        );
        win.settle();
    });
    assert_eq!(
        reopened
            .making()
            .and_then(|d| d.value("action").map(str::to_owned)),
        Some("create_table".to_string()),
        "drop_table step has no displayed relation, so manage-ddl opens on create_table"
    );
}

#[test]
fn manage_ddl_custom_target_view_over_upstream_step_saves_and_reopens_cleanly() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    // Record a first step (`generate-rows`) so `manage-ddl` reads an upstream
    // generated step table (not just the root table) through real `arc`
    // `-- operation: {"arguments": ...}` headers on reopen.
    win.cursor_on("city");
    until_making(&mut win, |win| win.press("ctrl-g"));
    win.settle_reads();
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    let upstream_step = win.kept()[0].name.clone();

    // Open `manage-ddl` (`create_view`), point `source` at the upstream step,
    // and set an explicit custom `target` name (`summary_view`) differing from
    // the step name (`table_ddl_create_view`).
    win.show_grid_of(&upstream_step);
    win.wait_for_preview();
    win.focus_grid();
    until_making(&mut win, |win| win.press("ctrl-t"));
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("source").map(str::to_owned)),
        Some(upstream_step.clone()),
        "create_view defaults source to the upstream step in front"
    );
    win.click_text("defaults to step name");
    win.type_text("summary_view");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("target").map(str::to_owned)),
        Some("summary_view".to_string()),
        "custom target should be set in the draft"
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["value"]);

    win.ctx
        .memory_mut(|m| m.surrender_focus(egui::Id::new("manage-ddl-target")));
    win.settle();
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 2, "{:?}", win.said());

    // View the kept step before Save, then Save: `adopt_saved_protocol` should
    // rebind the canvas from pre-save `table_ddl_create_view` to saved
    // `summary_view` instead of bouncing back to the root dashboard.
    win.show_grid_of("table_ddl_create_view");
    win.wait_for_preview();
    win.save()
        .expect("save records upstream step and custom-target view");
    win.settle();
    assert!(
        matches!(
            win.app.canvas_holds(),
            brightfield_shell::window::CanvasHolds::View {
                node,
                view: brightfield_shell::protocol::NodeView::Grid,
            } if node.ends_with(".summary_view")
        ),
        "Save should keep the grid on `summary_view` rather than bouncing back: {:?}",
        win.app.canvas_holds()
    );
    win.wait_for_preview();
    assert_eq!(win.preview_columns(), vec!["value"]);

    // Reopen and preview the recorded view under its custom relation name
    // (`summary_view`), proving real `arc` `-- operation:` `"arguments"`
    // parsing pulls `upstream_step` into the preview chain and both `one_step`
    // lineage and `find_step_for_label` resolve `summary_view` cleanly.
    let mut reopened = win.reopen();
    reopened.show_grid_of("summary_view");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns(), vec!["value"]);
}

#[test]
fn manage_ddl_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("manage-ddl"));
    assert_eq!(win.making(), Some(from_key));
}
