//! `read-yaml` in the window: start from the key and from the palette, type a
//! local YAML file's path, preview its rows live with the `yaml` extension
//! loaded first, type a column, keep on Enter, Save, reopen, and Run.
//!
//! The `yaml` extension is a community one, installed from the network the
//! first time a preview or a run asks for it.

use brightfield_shell::operation_ui::read_yaml::PATH_FIELD;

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
    until_making(win, |win| win.press("ctrl-y"));
    win.settle_reads();
}

/// A window over the data file with the reader fixture `file` copied beside it.
fn window_with(file: &str) -> OpWindow {
    OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/readers")
            .join(file);
        std::fs::copy(&from, dir.join(file)).expect("the reader fixture copies");
    })
}

/// Put the keyboard in the form's field `id`.
fn focus(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    win.settle();
}

/// Take the keyboard out of the form's field `id`, so Enter keeps the step.
fn leave(win: &mut OpWindow, id: &str) {
    win.ctx.memory_mut(|m| m.surrender_focus(egui::Id::new(id)));
    win.settle();
}

#[test]
fn read_yaml_previews_a_list_keeps_saves_reopens_and_runs() {
    let mut win = window_with("stores.yaml");
    start_with_key(&mut win);
    let draft = win.making().expect("read-yaml draft");
    assert_eq!(draft.long_name, "read-yaml");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("path"), None);

    // With no path the step is not kept, and Enter says what arc needs.
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert_eq!(win.said().as_deref(), Some("read-yaml needs path"));

    focus(&mut win, PATH_FIELD);
    win.type_text("stores.yaml");
    win.settle_reads();

    assert!(!win.grid_faded(), "{:?}", win.said());
    let mut columns = win.grid_columns();
    columns.sort();
    assert_eq!(columns, vec!["id", "name", "opened", "tags"]);
    let mut names = vec![win.grid_cell(0, "name"), win.grid_cell(1, "name")];
    names.sort();
    assert_eq!(
        names,
        vec![
            Some("Ada's Books".to_string()),
            Some("Bay Cycles".to_string())
        ]
    );
    assert_eq!(win.grid_cell(2, "name"), None, "the list has two items");

    // Type the `id` column as text: the new row opens as `col`, `VARCHAR`.
    win.click_text("+ Add column");
    focus(&mut win, "read-yaml-col-name-0");
    for _ in 0.."col".len() {
        win.key(egui::Key::Backspace);
    }
    win.type_text("id");
    win.settle_reads();
    assert_eq!(
        win.making()
            .and_then(|d| d.value("columns").map(str::to_owned)),
        Some(r#"[{"name":"id","type":"VARCHAR"}]"#.to_string())
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    leave(&mut win, "read-yaml-col-name-0");
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_yaml");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records read-yaml");
    assert!(
        win.manifest_steps().iter().any(|s| s == "table_yaml"),
        "{:?}",
        win.manifest_steps()
    );
    let model = win.model_of("table_yaml");
    assert!(model.starts_with("-- generated: read-yaml"), "{model}");
    assert!(
        model.contains("read_yaml('stores.yaml', columns = {'id': 'VARCHAR'})"),
        "{model}"
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_yaml");
    reopened.wait_for_preview();
    let columns = reopened.preview_columns();
    assert!(columns.iter().any(|c| c == "id"), "{columns:?}");

    reopened.run_to_end();
    assert_eq!(
        reopened.db_text("SELECT count(*)::VARCHAR FROM table_yaml"),
        ["2"],
        "{}",
        reopened.banners()
    );
}

#[test]
fn read_yaml_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("read-yaml"));
    assert_eq!(win.making(), Some(from_key));
}
