//! Choosing an operation found in the palette by another tool's word starts the
//! same operation as its key and records the same step file, byte for byte; a
//! word several operations share lists each once under its own title.
//!
//! Each window runs over a copy of a fixture in a temp folder of its own, with
//! the `brightfield-shell` binary cargo built for this suite acting as arc.

#[path = "support/operations.rs"]
mod operations;

use std::collections::HashSet;
use std::time::Duration;

use brightfield_shell::grid_foot::FootField;
use brightfield_shell::overlays::is_statement;
use operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

/// Whether the status band says arc's description is still on its way, which
/// starting a non-foot-row operation waits out.
fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

/// Raw bytes of the SQL model file the manifest's step `step` points to.
fn step_file_bytes(win: &OpWindow, step: &str) -> Vec<u8> {
    let manifest_text =
        std::fs::read_to_string(win.dir().join("arcform.yaml")).expect("the manifest reads");
    let manifest =
        brightfield_protocol::parse_manifest_str(&manifest_text).expect("the manifest parses");
    let found = manifest
        .steps
        .iter()
        .find(|s| s.name == step)
        .unwrap_or_else(|| panic!("no step {step} in the manifest"));
    let sql = found.sql.as_ref().expect("a sql step");
    std::fs::read(win.dir().join(sql)).expect("the step file reads")
}

/// Open the palette over the grid, type `query`, verify the leading row's verb,
/// title and detail, and confirm it with Enter.
fn pick_from_palette(
    win: &mut OpWindow,
    query: &str,
    expected_verb: &str,
    expected_title: &str,
    expected_detail: &str,
) {
    win.key(egui::Key::Space);
    assert_eq!(
        win.app.open_overlay(),
        Some("palette"),
        "space opened the palette"
    );
    win.settle();
    win.type_text(query);

    let rows = win.app.open_palette_rows();
    let display = win.app.open_palette_display();
    assert_eq!(
        rows.first().map(String::as_str),
        Some(expected_verb),
        "query {query:?} did not rank {expected_verb:?} first: {rows:?}"
    );
    assert_eq!(
        display.first(),
        Some(&(
            expected_title.to_string(),
            Some(expected_detail.to_string())
        )),
        "query {query:?} rendered an unexpected leading row: {display:?}"
    );

    win.key(egui::Key::Enter);
    assert_eq!(
        win.app.open_overlay(),
        None,
        "confirming {query:?} did not close the palette"
    );
}

/// Start `fill-nulls` through the `f` key on `column`, waiting out arc's
/// description on the first call.
fn fill_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    for _ in 0..600 {
        win.press("f");
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came for fill-nulls via key");
}

/// Start `fill-nulls` by typing `fill_null` into the palette on `column`,
/// waiting out arc's description on the first call.
fn fill_from_palette_word(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    for _ in 0..600 {
        pick_from_palette(
            win,
            "fill_null",
            "fill-nulls",
            "Fill in missing values",
            "fill_null in Polars",
        );
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came for fill-nulls via palette");
}

#[test]
fn a_word_typed_in_the_palette_records_the_keys_step() {
    let step_name = "with_nulls_filtered_by_house_age";

    // Path 1: find Filter rows in the palette via "keep only", take the foot
    // row's suggested condition with Enter, and Save.
    let mut from_word = OpWindow::on_copy_of(WITH_NULLS);
    from_word.cursor_on("house_age");
    pick_from_palette(
        &mut from_word,
        "keep only",
        "filter-rows-at-cursor",
        "Filter rows",
        "also known as \u{201c}Keep Only\u{201d}",
    );
    assert_eq!(
        from_word
            .app
            .chart_doc()
            .foot_asking()
            .map(|(field, text)| (field, text.to_owned())),
        Some((FootField::Where, "house_age = 28".to_string()))
    );
    assert!(
        from_word.app.chart_doc().grid_foot().holds_keys(),
        "foot row did not take keyboard focus after opening from the palette"
    );
    from_word.key(egui::Key::Enter);
    assert_eq!(from_word.app.chart_doc().foot_asking(), None);
    assert_eq!(
        from_word.app.chart_doc().grid_view().condition.as_deref(),
        Some("house_age = 28")
    );
    from_word
        .save()
        .unwrap_or_else(|e| panic!("Save after palette word failed: {e}"));

    // Path 2: the same cell and suggested condition through the `w` key.
    let mut from_key = OpWindow::on_copy_of(WITH_NULLS);
    from_key.cursor_on("house_age");
    from_key.press("w");
    assert_eq!(
        from_key
            .app
            .chart_doc()
            .foot_asking()
            .map(|(field, text)| (field, text.to_owned())),
        Some((FootField::Where, "house_age = 28".to_string()))
    );
    from_key.key(egui::Key::Enter);
    assert_eq!(from_key.app.chart_doc().foot_asking(), None);
    from_key
        .save()
        .unwrap_or_else(|e| panic!("Save after w key failed: {e}"));

    assert_eq!(from_word.manifest_steps(), from_key.manifest_steps());
    assert!(
        from_word.manifest_steps().contains(&step_name.to_string()),
        "manifest steps did not include {step_name}: {:?}",
        from_word.manifest_steps()
    );

    let word_bytes = step_file_bytes(&from_word, step_name);
    let key_bytes = step_file_bytes(&from_key, step_name);
    assert_eq!(
        word_bytes, key_bytes,
        "step recorded from palette alias differs from key's step"
    );

    let recorded = String::from_utf8(word_bytes).expect("recorded SQL is UTF-8");
    assert!(
        recorded.contains("filter-rows") && recorded.contains("house_age = 28"),
        "{recorded}"
    );
    assert!(
        !recorded.to_ascii_lowercase().contains("keep only"),
        "alias leaked into recorded step: {recorded}"
    );
}

#[test]
fn a_filter_opened_from_a_word_selects_its_value_for_sign_swaps() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    pick_from_palette(
        &mut win,
        "keep only",
        "filter-rows-at-cursor",
        "Filter rows",
        "also known as \u{201c}Keep Only\u{201d}",
    );
    assert!(win.app.chart_doc().grid_foot().holds_keys());
    win.type_text(">");
    assert_eq!(
        win.app
            .chart_doc()
            .foot_asking()
            .map(|(field, text)| (field, text.to_owned())),
        Some((FootField::Where, "house_age > 28".to_string()))
    );
    win.key(egui::Key::Enter);
    assert_eq!(win.app.chart_doc().foot_asking(), None);
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("house_age > 28")
    );
}

#[test]
fn a_word_for_fill_records_the_fill_keys_step() {
    let step_name = "with_nulls_filled_house_age";

    // Path 1: find Fill in missing values in the palette via "fill_null", take
    // its default fill value with Enter, and Save.
    let mut from_word = OpWindow::on_copy_of(WITH_NULLS);
    fill_from_palette_word(&mut from_word, "house_age");
    let word_draft = from_word.making().expect("fill draft opened from palette");
    assert_eq!(word_draft.long_name, "fill-nulls");
    assert_eq!(word_draft.value("column"), Some("house_age"));
    assert_eq!(word_draft.value("value"), Some("0"));
    from_word.settle_reads();
    from_word.key(egui::Key::Enter);
    assert_eq!(from_word.kept().len(), 1, "{:?}", from_word.said());
    from_word
        .save()
        .unwrap_or_else(|e| panic!("Save after fill_null failed: {e}"));

    // Path 2: the same column and default fill value through the `f` key.
    let mut from_key = OpWindow::on_copy_of(WITH_NULLS);
    fill_with_key(&mut from_key, "house_age");
    let key_draft = from_key.making().expect("fill draft opened from key");
    assert_eq!(key_draft, word_draft);
    from_key.settle_reads();
    from_key.key(egui::Key::Enter);
    assert_eq!(from_key.kept().len(), 1, "{:?}", from_key.said());
    from_key
        .save()
        .unwrap_or_else(|e| panic!("Save after f key failed: {e}"));

    assert_eq!(from_word.manifest_steps(), from_key.manifest_steps());
    assert!(
        from_word.manifest_steps().contains(&step_name.to_string()),
        "manifest steps did not include {step_name}: {:?}",
        from_word.manifest_steps()
    );

    let word_bytes = step_file_bytes(&from_word, step_name);
    let key_bytes = step_file_bytes(&from_key, step_name);
    assert_eq!(
        word_bytes, key_bytes,
        "fill step recorded from palette alias differs from key's step"
    );

    let recorded = String::from_utf8(word_bytes).expect("recorded SQL is UTF-8");
    assert!(
        recorded.contains("fill-nulls") && recorded.contains("coalesce(house_age, 0)"),
        "{recorded}"
    );
    assert!(
        !recorded.contains("fill_null") && !recorded.contains("Polars"),
        "alias or source leaked into recorded step: {recorded}"
    );
}

#[test]
fn a_word_several_operations_share_lists_each_under_its_own_title() {
    let hide = arc::words::of("hide-column").expect("hide-column words");
    let rename = arc::words::of("rename-column").expect("rename-column words");

    let rename_words: HashSet<String> = rename
        .aliases
        .iter()
        .map(|a| a.word.to_ascii_lowercase())
        .collect();
    // Skip words that intentionally switch the chart palette into the SQL
    // statement card (such as "SELECT" and "Select Values").
    let shared: Vec<&arc::words::Alias> = hide
        .aliases
        .iter()
        .filter(|a| rename_words.contains(&a.word.to_ascii_lowercase()) && !is_statement(&a.word))
        .collect();
    assert!(
        !shared.is_empty(),
        "expected hide-column and rename-column to share at least one non-statement alias"
    );

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");

    // Verify both a named-source shared alias and an unnamed shared alias
    // explicitly, checking exact titles and details as well as deterministic order.
    for (query, expected_detail) in [
        ("Table Manipulator", "Table Manipulator in KNIME"),
        ("FieldMapper", "also known as \u{201c}FieldMapper\u{201d}"),
    ] {
        win.key(egui::Key::Space);
        assert_eq!(win.app.open_overlay(), Some("palette"));
        win.settle();
        win.type_text(query);

        let rows = win.app.open_palette_rows();
        let display = win.app.open_palette_display();
        let hide_idx = rows
            .iter()
            .position(|v| v == "hide-column")
            .unwrap_or_else(|| panic!("{query:?} did not list hide-column: {rows:?}"));
        let rename_idx = rows
            .iter()
            .position(|v| v == "rename-column")
            .unwrap_or_else(|| panic!("{query:?} did not list rename-column: {rows:?}"));
        assert_eq!(
            display[hide_idx],
            (
                "Hide a column".to_string(),
                Some(expected_detail.to_string())
            )
        );
        assert_eq!(
            display[rename_idx],
            (
                "Rename a column".to_string(),
                Some(expected_detail.to_string())
            )
        );
        win.key(egui::Key::Escape);
        assert_eq!(win.app.open_overlay(), None);
    }

    // Every shared non-statement alias lists both operations once under their
    // own catalogue titles, with no duplicate verbs.
    for alias in &shared {
        win.key(egui::Key::Space);
        assert_eq!(win.app.open_overlay(), Some("palette"));
        win.settle();
        win.type_text(&alias.word);

        let rows = win.app.open_palette_rows();
        let display = win.app.open_palette_display();

        let hide_positions: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, v)| (v == "hide-column").then_some(i))
            .collect();
        let rename_positions: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, v)| (v == "rename-column").then_some(i))
            .collect();

        assert_eq!(
            hide_positions.len(),
            1,
            "shared alias {:?} should list hide-column once: {rows:?}",
            alias.word
        );
        assert_eq!(
            rename_positions.len(),
            1,
            "shared alias {:?} should list rename-column once: {rows:?}",
            alias.word
        );
        assert_eq!(
            display[hide_positions[0]].0, hide.title,
            "hide-column row should lead with its title for shared alias {:?}",
            alias.word
        );
        assert_eq!(
            display[rename_positions[0]].0, rename.title,
            "rename-column row should lead with its title for shared alias {:?}",
            alias.word
        );

        let unique: HashSet<&String> = rows.iter().collect();
        assert_eq!(
            unique.len(),
            rows.len(),
            "duplicate palette rows for {:?}: {rows:?}",
            alias.word
        );

        win.key(egui::Key::Escape);
        assert_eq!(win.app.open_overlay(), None);
    }
}
