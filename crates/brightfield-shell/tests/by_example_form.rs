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

#[test]
fn by_example_casts_date_columns_and_clears_stale_preview_when_unmatched() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(
            dir.join(WITH_NULLS),
            "order_date,amount\n2024-01-05,10\n2025-11-30,25\n",
        )
        .expect("csv writes");
    });
    win.cursor_on("order_date");
    win.press("shift-b");

    {
        let making = win
            .app
            .making_by_example_mut()
            .expect("derive-by-example opens on orders");
        making.rows[0].target = "2024".to_string();
        making.rows[1].target = "2025".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "left(CAST(order_date AS VARCHAR), 4)");
    }
    win.settle();
    settle_by_example(&mut win);
    assert!(!win.grid_faded(), "{:?}", win.said());
    let derived_col = win
        .app
        .making_by_example()
        .expect("still open")
        .column_name
        .clone();
    assert!(
        win.grid_columns().iter().any(|c| c == &derived_col),
        "DATE preview includes derived year column: {:?}",
        win.grid_columns()
    );

    // Changing row 1 to an impossible example clears the expression and drops
    // the stale preview from the grid instead of leaving the old column shown.
    {
        let making = win.app.making_by_example_mut().unwrap();
        making.rows[1].target = "not-a-matching-rule-xyz".to_string();
        making.resynthesize();
        assert!(making.expression.is_empty());
    }
    win.settle();
    assert!(
        !win.grid_columns().iter().any(|c| c == &derived_col),
        "stale derived column cleared when expression empties: {:?}",
        win.grid_columns()
    );
}

#[test]
fn by_example_samples_base_table_when_opened_over_another_draft_preview() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    let base_cols = vec![
        "city".to_string(),
        "house_age".to_string(),
        "order".to_string(),
        "median income".to_string(),
    ];
    win.cursor_on("city");

    // Start split-column so a typed draft preview with extra columns is in the grid.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        win.press("s");
        if win.making().is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "split-column never started: {:?}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(5));
        win.settle();
    }
    win.settle_reads();
    assert!(win.app.making().is_some());
    assert!(
        win.grid_columns().len() > base_cols.len(),
        "split-column draft preview adds columns: {:?}",
        win.grid_columns()
    );

    // Opening derive-by-example drops split-column and samples only the base table.
    win.press("shift-b");
    let making = win
        .app
        .making_by_example()
        .expect("derive-by-example opens cleanly");
    assert_eq!(making.columns, base_cols);
}

#[test]
fn by_example_linear_rational_formula_matches_examples_exactly_in_duckdb() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(dir.join(WITH_NULLS), "temp_f\n32\n212\n").expect("csv writes");
    });
    win.cursor_on("temp_f");
    win.press("shift-b");

    {
        let making = win
            .app
            .making_by_example_mut()
            .expect("derive-by-example opens");
        making.rows[0].target = "0".to_string();
        making.rows[1].target = "100".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "(temp_f - 32) * 5 / 9");
    }
    win.settle();
    settle_by_example(&mut win);
    assert!(!win.grid_faded(), "{:?}", win.said());
    let derived_col = win
        .app
        .making_by_example()
        .expect("still open")
        .column_name
        .clone();
    assert_eq!(win.grid_cell(0, &derived_col).as_deref(), Some("0.0"));
    assert_eq!(win.grid_cell(1, &derived_col).as_deref(), Some("100.0"));
}

#[test]
fn by_example_samples_step_table_when_opened_over_draft_on_step_grid() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");

    // Rename `city` -> `town` and keep it, putting the unrun step's grid in front.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        win.press("shift-r");
        if win.making().is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "rename-column never started: {:?}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(5));
        win.settle();
    }
    win.type_text("town");
    win.settle_reads();
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1);
    let step_name = win.kept()[0].name.clone();
    win.show_grid_of(&step_name);
    assert!(
        win.grid_columns().iter().any(|c| c == "town"),
        "step grid holds renamed column: {:?}",
        win.grid_columns()
    );

    // Open `split-column` on column 0 (`town`) over the unrun step's grid so
    // its draft preview displaces the step's preview in `grid_preview`, then
    // place the cursor on `house_age` (a non-first column in the step table).
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 0 });
    win.settle();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        win.press("s");
        if win.making().is_some() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "split-column on step grid never started: {:?}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(5));
        win.settle();
    }
    win.settle_reads();
    let split_cols = win.grid_columns();
    assert!(
        split_cols.iter().any(|c| c.starts_with("town_")),
        "split-column preview adds split columns: {split_cols:?}"
    );
    let house_age_col = split_cols
        .iter()
        .position(|c| c == "house_age")
        .expect("house_age is in split preview");
    win.app.chart_doc_mut().grid_cursor = Some(brightfield_shell::data_grid::GridCursor {
        row: 0,
        col: house_age_col,
    });
    win.settle();

    // Opening derive-by-example now samples the step table (`town`, `house_age`, ...)
    // on a background worker and preserves the cursor column (`house_age`).
    win.press("shift-b");
    settle_by_example(&mut win);
    let making = win
        .app
        .making_by_example()
        .expect("derive-by-example opens on step grid");
    assert_eq!(making.table, step_name);
    assert_eq!(making.primary_column.as_deref(), Some("house_age"));
    assert_eq!(
        making.columns,
        vec![
            "town".to_string(),
            "house_age".to_string(),
            "order".to_string(),
            "median income".to_string(),
        ]
    );
    assert_eq!(making.rows[0].values[0].as_deref(), Some("Alameda"));

    // Synthesizing on the step table previews cleanly without refusal.
    {
        let making = win.app.making_by_example_mut().unwrap();
        making.rows[0].target = "ALA".to_string();
        making.rows[1].target = "BER".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "left(upper(town), 3)");
    }
    win.settle();
    settle_by_example(&mut win);
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "left_upper_town_3"),
        "{:?}",
        win.grid_columns()
    );
}

#[test]
fn by_example_timestamp_matches_duckdb_varchar_and_restores_refusal() {
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(
            dir.join(WITH_NULLS),
            "ts\n2024-01-05 10:30:00\n2025-11-30 14:45:00\n",
        )
        .expect("csv writes");
    });
    win.cursor_on("ts");
    win.press("shift-b");

    {
        let making = win
            .app
            .making_by_example_mut()
            .expect("derive-by-example opens on timestamps");
        assert_eq!(
            making.rows[0].values[0].as_deref(),
            Some("2024-01-05 10:30:00"),
            "timestamp sample matches DuckDB CAST(... AS VARCHAR) space separator"
        );
        making.rows[0].target = "[2024-01-05 10:30:00]".to_string();
        making.rows[1].target = "[2025-11-30 14:45:00]".to_string();
        making.resynthesize();
        assert_eq!(making.expression, "'[' || CAST(ts AS VARCHAR) || ']'");
    }
    win.settle();
    settle_by_example(&mut win);
    assert!(!win.grid_faded(), "{:?}", win.said());
    let derived_col = win
        .app
        .making_by_example()
        .expect("still open")
        .column_name
        .clone();
    assert_eq!(
        win.grid_cell(0, &derived_col).as_deref(),
        Some("[2024-01-05 10:30:00]")
    );
    assert_eq!(
        win.grid_cell(1, &derived_col).as_deref(),
        Some("[2025-11-30 14:45:00]")
    );

    // Refusal reappears when clearing and restoring the same invalid SQL expression.
    {
        let making = win.app.making_by_example_mut().unwrap();
        making.expression = "no_such_col + 1".to_string();
        making.expression_manual = true;
    }
    win.settle();
    settle_by_example(&mut win);
    assert!(
        win.app.making_by_example().unwrap().refusal.is_some(),
        "invalid SQL reports a refusal"
    );

    {
        let making = win.app.making_by_example_mut().unwrap();
        making.expression.clear();
    }
    win.settle();
    assert!(
        win.app.making_by_example().unwrap().refusal.is_none(),
        "clearing the expression hides the refusal"
    );

    {
        let making = win.app.making_by_example_mut().unwrap();
        making.expression = "no_such_col + 1".to_string();
        making.expression_manual = true;
    }
    win.settle();
    assert!(
        win.app.making_by_example().unwrap().refusal.is_some(),
        "restoring the same invalid expression restores the refusal immediately"
    );
}
