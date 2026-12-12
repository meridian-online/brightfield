//! End-to-end tests for the derive-by-example window form: opening via
//! `shift-b` or the command palette, sampling rows from the grid, synthesizing
//! a DuckDB SQL expression from typed examples, live-previewing through
//! `derive-column`, keeping, saving as a real `derive-column` step, and
//! reopening.

use std::time::Duration;

use brightfield_shell::by_example::DERIVE_BY_EXAMPLE_VERB;

use crate::support::operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

fn settle_by_example(win: &mut OpWindow) {
    assert!(
        win.app.finish_by_example_reads(Duration::from_secs(30)),
        "derive-by-example preview never settled"
    );
    win.settle();
}

#[test]
fn by_example_synthesizes_previews_keeps_saves_and_reopens_as_derive_column() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    win.press("shift-b");

    let making = win
        .app
        .making_by_example()
        .expect("shift-b opens the derive-by-example form");
    assert_eq!(making.table, win.table());
    assert_eq!(making.primary_column.as_deref(), Some("city"));
    assert!(
        making.rows.len() >= 2,
        "form sampled rows from the grid: {:?}",
        making.rows
    );

    // Keeping before typing any example is refused and leaves the form open.
    win.click_text("Keep column");
    assert!(
        win.app.making_by_example().is_some(),
        "empty form stays open"
    );
    assert!(
        win.said()
            .is_some_and(|s| s.contains("needs an expression")),
        "{:?}",
        win.said()
    );

    // Type desired outputs on rows 0 and 1 (`Alameda` -> `ALA`, `Berkeley` -> `BER`).
    {
        let making = win.app.making_by_example_mut().unwrap();
        assert_eq!(
            making.rows[0].values[0].as_deref(),
            Some("Alameda"),
            "row 0 sample value"
        );
        assert_eq!(
            making.rows[1].values[0].as_deref(),
            Some("Berkeley"),
            "row 1 sample value"
        );
        making.rows[0].target = "ALA".to_string();
        making.rows[1].target = "BER".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "left(upper(city), 3)");
        assert_eq!(making.column_name, "left_upper_city_3");
    }
    win.settle();
    settle_by_example(&mut win);

    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "left_upper_city_3"),
        "preview includes the derived column: {:?}",
        win.grid_columns()
    );

    // Keep via button and verify it becomes an unsaved `derive-column` step.
    let before = win.snapshot();
    win.click_text("Keep column");
    assert!(win.app.making_by_example().is_none());
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = format!("{}_with_left_upper_city_3", win.table());
    assert_eq!(kept[0].name, step_name);
    assert_eq!(
        kept[0].operation.as_ref().map(|r| r.long_name.as_str()),
        Some("derive-column")
    );
    assert_eq!(win.snapshot(), before);

    // Save records a genuine `derive-column` step through arc.
    win.save().expect("save records derive-column step");
    let model = win.model_of(&step_name);
    assert!(model.contains("-- generated: derive-column on "), "{model}");
    assert!(model.contains("left(upper(city), 3)"), "{model}");

    // Saved Protocol reopens cleanly with the derived column.
    let mut reopened = win.reopen();
    assert!(!reopened.step_ran(&step_name));
    reopened.show_grid_of(&step_name);
    assert!(
        reopened
            .grid_columns()
            .iter()
            .any(|c| c == "left_upper_city_3"),
        "{:?}",
        reopened.grid_columns()
    );
}

#[test]
fn by_example_opens_from_palette_and_escape_cancels_cleanly() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    win.palette(DERIVE_BY_EXAMPLE_VERB);
    assert!(win.app.making_by_example().is_some());

    {
        let making = win.app.making_by_example_mut().unwrap();
        making.rows[0].target = "56".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "house_age * 2");
    }
    win.settle();
    settle_by_example(&mut win);
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Esc cancels and leaves no kept step.
    win.key(egui::Key::Escape);
    assert!(win.app.making_by_example().is_none());
    assert!(win.kept().is_empty());
}
