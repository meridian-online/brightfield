//! `join-tables` in the window: the table in front joined to a second table
//! picked in the spine. `&` on a cell, "Join on this column" on a header's
//! menu, or the palette opens the pick; Enter on a table begins the join with
//! its keys proposed, the form in the inspector's Operation section shapes it,
//! each edit previews arc's model, and Enter keeps the step.
//!
//! The folder is a copy of the housing sample with `by_age` recorded through
//! arc, which counts the rows by `house_age`, and arc is the `brightfield-shell`
//! binary cargo built for the suite.

use crate::support::operations;

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_engine::join_profile::JoinKind;
use brightfield_shell::data_file;
use brightfield_shell::join_sql::CleanSide;
use brightfield_shell::operation::{self, StepRequest};
use brightfield_shell::operation_ui::join_tables::{CONDITION_FIELD, PREFIX_FIELD};
use operations::{runner, OpWindow};

const SAMPLE: &str = "california_housing_sample.csv";
const ROOT: &str = "california_housing_sample";

/// Save the sample's Protocol into `dir`, so its load is written, and record
/// `by_age` on the loaded table.
fn by_age(dir: &Path) {
    let opened = data_file::open(&dir.join(SAMPLE).to_string_lossy()).expect("the sample opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let request = StepRequest {
        long_name: "summarise-rows".to_string(),
        on: Some(ROOT.to_string()),
        reads: Vec::new(),
        args: vec![
            ("aggregates".to_string(), "count(*) AS n".to_string()),
            ("group_by".to_string(), "house_age".to_string()),
        ],
    };
    operation::record_step(&runner(), dir, "by_age", &request)
        .unwrap_or_else(|e| panic!("arc records by_age: {e}"));
}

/// A window on the sample with `by_age` recorded.
fn window() -> OpWindow {
    OpWindow::on_copy_prepared(SAMPLE, by_age)
}

/// Whether the status band says arc's description is still on its way.
fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

/// Run `start` until arc's description has come and the spine's pick opens,
/// then draw frames until it knows each candidate's columns.
fn until_picking(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.app.spine_pick().is_some() {
            let deadline = Instant::now() + Duration::from_secs(60);
            while win
                .app
                .spine_pick()
                .is_some_and(|pick| pick.candidates().iter().any(|c| c.columns.is_none()))
            {
                assert!(Instant::now() < deadline, "the columns never arrived");
                std::thread::sleep(Duration::from_millis(5));
                win.run(Vec::new());
            }
            win.settle();
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

/// Take the table under the pick's cursor, which must be `table`, and wait
/// for the join's preview.
fn take(win: &mut OpWindow, table: &str) {
    let under = win
        .app
        .spine_pick()
        .and_then(|pick| pick.under_cursor())
        .map(|c| c.table.clone());
    assert_eq!(under.as_deref(), Some(table));
    win.key(egui::Key::Enter);
    assert!(win.making().is_some(), "{:?}", win.said());
    win.settle_reads();
    win.wait_for_preview();
}

/// Join with `&` on `column`'s cell, taking `by_age`.
fn join_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_picking(win, |win| win.press("&"));
    take(win, "by_age");
}

/// Reveal the workbench's Advanced SQL condition input if it is not yet shown.
fn ensure_advanced_sql_open(win: &mut OpWindow) {
    if win
        .ctx
        .read_response(egui::Id::new(CONDITION_FIELD))
        .is_none()
    {
        win.click_text("Advanced SQL");
        win.settle();
    }
}

/// Click the Join Profile workbench's Venn selector for `kind`.
fn click_join_kind(win: &mut OpWindow, kind: JoinKind) {
    let rect = win
        .app
        .join_workbench_drawn()
        .expect("Join Profile workbench drew")
        .venn_kinds
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, r)| *r)
        .unwrap_or_else(|| panic!("workbench drew no Venn button for {kind:?}"));
    win.click(rect.center());
    win.settle_reads();
}

/// Replace the text of the workbench's field `id` with `text`.
fn retype(win: &mut OpWindow, id: &str, text: &str) {
    if id == CONDITION_FIELD {
        ensure_advanced_sql_open(win);
    }
    let rect = win
        .ctx
        .read_response(egui::Id::new(id))
        .unwrap_or_else(|| panic!("the workbench drew no field {id}"))
        .rect;
    win.click(rect.center());
    win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
    win.type_text(text);
    win.settle_reads();
}

#[test]
fn join_tables_starts_from_a_cell_with_the_shared_column_as_its_key() {
    let mut win = window();
    join_with_key(&mut win, "house_age");
    let draft = win.making().expect("the join is being made");
    assert_eq!(draft.long_name, "join-tables");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.reads, [("other".to_string(), "by_age".to_string())]);
    assert_eq!(draft.value("using"), Some("house_age"));
    assert_eq!(draft.value("condition"), None);
    // The top-docked Join Profile workbench hosts join setup (leaving the
    // narrow right rail on Columns instead of opening Section::Operation).
    let wb = win
        .app
        .join_workbench_drawn()
        .expect("Join Profile workbench drew");
    let title = wb.title.as_deref().unwrap_or("");
    assert!(
        title.contains("house_age"),
        "expected workbench title to name house_age, got {title:?}"
    );
    assert!(
        !win.app
            .inspector_sections()
            .iter()
            .any(|(s, _)| *s == brightfield_shell::inspector::Section::Operation),
        "join-tables must not open the narrow right-rail Operation section"
    );
}

#[test]
fn join_tables_previews_arcs_model_as_it_is_edited() {
    let mut win = window();
    join_with_key(&mut win, "house_age");
    let columns = win.grid_columns();
    assert_eq!(columns[0], "house_age", "{columns:?}");
    assert!(columns.contains(&"by_age_n".to_string()), "{columns:?}");
    let editor = win.editor_text();
    assert!(
        editor.contains("LEFT JOIN by_age USING (house_age)"),
        "{editor}"
    );

    // A prefix typed renames the other table's columns.
    retype(&mut win, PREFIX_FIELD, "age_");
    let columns = win.grid_columns();
    assert!(columns.contains(&"age_n".to_string()), "{columns:?}");

    // A condition typed replaces the columns the join was on.
    retype(
        &mut win,
        CONDITION_FIELD,
        &format!("{ROOT}.house_age = by_age.house_age"),
    );
    let draft = win.making().expect("still being made");
    assert_eq!(draft.value("using"), Some(""));
    let editor = win.editor_text();
    assert!(
        editor.contains("ON california_housing_sample.house_age = by_age.house_age"),
        "{editor}"
    );
    // The condition's join brings `by_age`'s key through as well.
    let columns = win.grid_columns();
    assert!(
        columns.contains(&"age_house_age".to_string()),
        "{columns:?}"
    );

    // Inner keeps the rows that match: every row, since each age is counted.
    click_join_kind(&mut win, JoinKind::Inner);
    assert_eq!(win.making().unwrap().value("kind"), Some("inner"));
    assert!(win.editor_text().contains("INNER JOIN"));
}

#[test]
fn join_tables_keeps_a_step_named_by_its_effect_and_save_records_arcs_model() {
    let mut win = window();
    join_with_key(&mut win, "house_age");
    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_joined_by_age");
    assert_eq!(kept[0].name, name);
    assert!(
        kept[0]
            .statement
            .contains("LEFT JOIN by_age USING (house_age)"),
        "{}",
        kept[0].statement
    );
    assert!(win.making().is_none());
    // Kept, and no file written.
    assert_eq!(win.snapshot(), before);

    let statement = kept[0].statement.clone();
    win.save()
        .unwrap_or_else(|e| panic!("the Save records: {e}"));
    assert!(win.manifest_steps().contains(&name));
    assert_eq!(win.model_of(&name), statement);
}

#[test]
fn a_kept_join_is_corrected_in_its_form_and_read_as_it_was_made() {
    let mut win = window();
    join_with_key(&mut win, "house_age");
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    win.wait_for_preview();

    // `&` over the kept join's own grid corrects it, with no pick.
    for _ in 0..600 {
        win.press("&");
        if win.making().is_some() {
            break;
        }
        assert!(reading_description(&win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert!(win.app.spine_pick().is_none());
    assert_eq!(
        win.app.making().and_then(|m| m.corrects.clone()),
        Some(format!("{ROOT}_joined_by_age"))
    );
    win.settle_reads();
    let wb = win
        .app
        .join_workbench_drawn()
        .expect("Join Profile workbench drew when correcting kept join");
    let title = wb.title.as_deref().unwrap_or("");
    assert!(
        title.contains("house_age"),
        "expected workbench title to name house_age, got {title:?}"
    );
}

#[test]
fn join_tables_reopens_as_a_step_not_run_that_previews_the_same() {
    let mut win = window();
    join_with_key(&mut win, "house_age");
    let columns = win.grid_columns();
    win.key(egui::Key::Enter);
    win.save()
        .unwrap_or_else(|e| panic!("the Save records: {e}"));
    let name = format!("{ROOT}_joined_by_age");

    let mut again = win.reopen();
    assert!(!again.step_ran(&name));
    again.show_grid_of(&name);
    assert_eq!(again.preview_columns(), columns);
}

#[test]
fn join_tables_starts_from_the_header_menu_and_the_palette_with_the_same_draft() {
    let mut win = window();
    join_with_key(&mut win, "house_age");
    let from_key = win.making().expect("the join is being made");

    let mut win = window();
    win.cursor_on("house_age");
    until_picking(&mut win, |win| {
        win.header_menu("house_age", "Join tables on a key");
        win.settle();
    });
    take(&mut win, "by_age");
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("house_age");
    until_picking(&mut win, |win| win.palette("join-tables"));
    take(&mut win, "by_age");
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn a_join_started_on_a_column_the_other_lacks_is_on_the_first_both_hold() {
    let mut win = window();
    join_with_key(&mut win, "median_income");
    assert_eq!(win.making().unwrap().value("using"), Some("house_age"));
}

#[test]
fn join_tables_with_no_other_table_says_what_it_needs() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.cursor_on("house_age");
    for _ in 0..600 {
        win.press("&");
        if !reading_description(&win) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert!(win.app.spine_pick().is_none());
    assert!(win.making().is_none());
    assert_eq!(
        win.said().as_deref(),
        Some("Join tables on a key needs a second table in the Protocol. Add one first.")
    );
}

#[test]
fn join_tables_says_the_refusal_and_keeps_nothing() {
    let mut win = window();
    join_with_key(&mut win, "house_age");
    let before = win.snapshot();

    // An invalid SQL condition is refused and keeps nothing.
    retype(&mut win, CONDITION_FIELD, "no_such_col = by_age.house_age");
    let draft = win.making().expect("still being made");
    assert_eq!(
        draft.value("condition"),
        Some("no_such_col = by_age.house_age")
    );
    let said = win.said().unwrap_or_default();
    assert!(!said.is_empty(), "expected refusal message on status band");
    assert!(win.grid_faded());
    win.key(egui::Key::Enter);
    assert!(win.kept().is_empty());
    assert!(win.making().is_some());
    assert_eq!(win.snapshot(), before);
}

/// Prepare a two-CSV Protocol with `primary_file` as the root table, a
/// `read-file` step named `secondary_name` reading `secondary_file`, and an
/// optional `model.ossie.yaml` carrying semantic types (and zero relationships).
fn window_with_second_csv(
    primary_file: &str,
    primary_csv: &str,
    secondary_name: &str,
    secondary_file: &str,
    secondary_csv: &str,
    model_yaml: Option<&str>,
) -> OpWindow {
    OpWindow::on_inline_csv_prepared(primary_file, primary_csv, |dir| {
        let opened = data_file::open(&dir.join(primary_file).to_string_lossy())
            .expect("the primary CSV opens");
        opened.protocol.save_to(dir).expect("the Protocol saves");
        std::fs::write(dir.join(secondary_file), secondary_csv).expect("the secondary CSV writes");
        if let Some(yaml) = model_yaml {
            std::fs::write(dir.join("model.ossie.yaml"), yaml).expect("model.ossie.yaml writes");
        }
        let request = StepRequest {
            long_name: "read-file".to_string(),
            on: None,
            reads: Vec::new(),
            args: vec![("path".to_string(), format!("./{secondary_file}"))],
        };
        operation::record_step(&runner(), dir, secondary_name, &request)
            .unwrap_or_else(|e| panic!("arc records {secondary_name}: {e}"));
    })
}

/// Dataset descriptor for [`unlinked_model_yaml`].
struct ModelDatasetSpec<'a> {
    name: &'a str,
    source: &'a str,
    primary_key: &'a [&'a str],
    fields: &'a [(&'a str, Option<&'a str>)],
}

/// Build an Ossie model YAML with zero relationships and per-field FineType
/// metadata so tests exercise semantic-type agreement in `join-tables`.
fn unlinked_model_yaml(datasets: &[ModelDatasetSpec<'_>]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("version: 0.2.0.dev0\nname: geo\ndatasets:\n");
    for ds in datasets {
        let _ = writeln!(out, "- name: {}", ds.name);
        let _ = writeln!(out, "  source: {}", ds.source);
        if !ds.primary_key.is_empty() {
            out.push_str("  primary_key:\n");
            for col in ds.primary_key {
                let _ = writeln!(out, "  - {col}");
            }
        }
        out.push_str("  fields:\n");
        for (col, finetype) in ds.fields {
            let _ = writeln!(out, "  - name: {col}");
            let _ = writeln!(out, "    expression:\n      sql: {col}");
            out.push_str("    custom_extensions:\n    - vendor_name: MERIDIAN\n");
            match finetype {
                Some(label) => {
                    let _ = writeln!(
                        out,
                        "      data: '{{\"finetype\":\"{label}\",\"decided_by\":\"dovetail\"}}'"
                    );
                }
                None => {
                    out.push_str("      data: '{\"decided_by\":\"dovetail\"}'\n");
                }
            }
        }
        let _ = writeln!(
            out,
            "  custom_extensions:\n  - vendor_name: MERIDIAN\n    data: \
             '{{\"role\":\"unclear\",\"role_evidence\":[],\"excluded\":false,\
             \"decided_by\":\"dovetail\",\"source_file\":\"{}\",\"rows\":10}}'",
            ds.source
        );
    }
    out.push_str("relationships: []\n");
    out
}

#[test]
fn join_tables_picks_country_key_by_semantic_type_and_overlap_over_same_name_trap() {
    let cities_csv = concat!(
        "name,country,population\n",
        "Sydney,Australia,5312000\n",
        "Melbourne,Australia,5078000\n",
        "Tokyo,Japan,13960000\n",
        "Osaka,Japan,2752000\n",
        "Singapore,Singapore,5686000\n",
        "London,United Kingdom,8982000\n",
        "Paris,France,2161000\n",
        "Berlin,Germany,3645000\n",
        "Rome,Italy,2873000\n",
        "Madrid,Spain,3223000\n",
        "Toronto,Canada,2794000\n",
        "Ottawa,Canada,1017000\n",
    );
    let countries_csv = concat!(
        "name,iso2,region\n",
        "Australia,AU,Oceania\n",
        "Japan,JP,Asia\n",
        "Singapore,SG,Asia\n",
        "United Kingdom,GB,Europe\n",
        "France,FR,Europe\n",
        "Germany,DE,Europe\n",
        "Italy,IT,Europe\n",
        "Spain,ES,Europe\n",
        "Canada,CA,Americas\n",
        "Brazil,BR,Americas\n",
    );
    let model = unlinked_model_yaml(&[
        ModelDatasetSpec {
            name: "world_cities",
            source: "world_cities.csv",
            primary_key: &[],
            fields: &[
                ("name", Some("geography.location.city")),
                ("country", Some("geography.location.country")),
                ("population", None),
            ],
        },
        ModelDatasetSpec {
            name: "countries",
            source: "countries.csv",
            primary_key: &["name"],
            fields: &[
                ("name", Some("geography.location.country")),
                ("iso2", Some("geography.location.country_code")),
                ("region", Some("geography.location.region")),
            ],
        },
    ]);
    let mut win = window_with_second_csv(
        "world_cities.csv",
        cities_csv,
        "countries",
        "countries.csv",
        countries_csv,
        Some(&model),
    );
    // Start with the cursor on the trap column `name`.
    win.cursor_on("name");
    until_picking(&mut win, |win| win.press("&"));
    take(&mut win, "countries");

    let draft = win.making().expect("the join is being made");
    assert_eq!(
        draft.value("using"),
        None,
        "must not blindly default to USING (name)"
    );
    assert_eq!(
        draft.value("condition"),
        Some("world_cities.country = countries.\"name\"")
    );
    assert!(
        win.editor_text()
            .contains("ON world_cities.country = countries.\"name\""),
        "{}",
        win.editor_text()
    );
    let columns = win.grid_columns();
    assert!(
        columns.contains(&"countries_region".to_string()),
        "{columns:?}"
    );

    // Advanced SQL condition remains editable after the overlap-ranked pre-selection.
    retype(
        &mut win,
        CONDITION_FIELD,
        "world_cities.name = countries.name",
    );
    let draft = win.making().expect("still being made");
    assert_eq!(
        draft.value("condition"),
        Some("world_cities.name = countries.name")
    );

    retype(
        &mut win,
        CONDITION_FIELD,
        "world_cities.country = countries.name",
    );
    let draft = win.making().expect("still being made");
    assert_eq!(draft.value("using"), Some(""));
    assert_eq!(
        draft.value("condition"),
        Some("world_cities.country = countries.name")
    );
}

#[test]
fn join_tables_falls_back_without_selecting_near_zero_overlap_same_name_trap() {
    let cities_csv = concat!(
        "name,population\n",
        "Sydney,5312000\n",
        "Melbourne,5078000\n",
        "Tokyo,13960000\n",
        "Osaka,2752000\n",
        "Singapore,5686000\n",
        "London,8982000\n",
        "Paris,2161000\n",
        "Berlin,3645000\n",
        "Rome,2873000\n",
        "Madrid,3223000\n",
    );
    let countries_csv = concat!(
        "name,iso2,region\n",
        "Australia,AU,Oceania\n",
        "Japan,JP,Asia\n",
        "Singapore,SG,Asia\n",
        "United Kingdom,GB,Europe\n",
        "France,FR,Europe\n",
        "Germany,DE,Europe\n",
        "Italy,IT,Europe\n",
        "Spain,ES,Europe\n",
        "Canada,CA,Americas\n",
        "Brazil,BR,Americas\n",
    );
    let model = unlinked_model_yaml(&[
        ModelDatasetSpec {
            name: "cities",
            source: "cities.csv",
            primary_key: &[],
            fields: &[
                ("name", Some("geography.location.city")),
                ("population", None),
            ],
        },
        ModelDatasetSpec {
            name: "countries",
            source: "countries.csv",
            primary_key: &["name"],
            fields: &[
                ("name", Some("geography.location.country")),
                ("iso2", Some("geography.location.country_code")),
                ("region", Some("geography.location.region")),
            ],
        },
    ]);
    let mut win = window_with_second_csv(
        "cities.csv",
        cities_csv,
        "countries",
        "countries.csv",
        countries_csv,
        Some(&model),
    );
    win.cursor_on("name");
    until_picking(&mut win, |win| win.press("&"));
    let under = win
        .app
        .spine_pick()
        .and_then(|pick| pick.under_cursor())
        .map(|c| c.table.clone());
    assert_eq!(under.as_deref(), Some("countries"));
    win.key(egui::Key::Enter);
    assert!(win.making().is_some(), "{:?}", win.said());
    win.settle_reads();
    win.settle();

    // No candidate has meaningful overlap: neither `using` nor `condition` is pre-filled.
    let draft = win.making().expect("the join form stays open");
    assert_eq!(draft.value("using"), None);
    assert_eq!(draft.value("condition"), None);

    // A refused condition says why, and clearing it leaves neither its error
    // nor a profile behind.
    retype(&mut win, CONDITION_FIELD, "cities.nowhere = countries.name");
    win.settle();
    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    assert!(drawn.profile_error.is_some(), "the refusal is drawn");
    retype(&mut win, CONDITION_FIELD, "cities.name = countries.name");
    win.settle();
    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    assert!(drawn.verification_badge.is_some() && drawn.profile_error.is_none());
    for typed in [
        "cities.nowhere = countries.name",
        "cities.name = countries.name",
    ] {
        retype(&mut win, CONDITION_FIELD, typed);
        retype(&mut win, CONDITION_FIELD, "");
        win.key(egui::Key::Backspace);
        win.settle_reads();
        win.settle();
        let drawn = win.app.join_workbench_drawn().expect("workbench drew");
        assert_eq!(drawn.profile_error, None, "after clearing {typed:?}");
        assert_eq!(drawn.verification_badge, None, "after clearing {typed:?}");
    }

    // The analyst can still type a manual condition and preview it immediately.
    retype(&mut win, CONDITION_FIELD, "cities.name = countries.name");
    win.wait_for_preview();
    assert!(
        win.editor_text()
            .contains("ON cities.name = countries.name"),
        "{}",
        win.editor_text()
    );
}

#[test]
fn a_draft_changed_to_keys_that_cannot_compare_says_why_and_drops_the_old_profile() {
    let mut win = window_with_second_csv(
        "runways.csv",
        "airport_ident,surface\n1NJ9,turf\nKJFK,asphalt\nYSSY,asphalt\n",
        "airports",
        "airports.csv",
        "number,ident\n1,1NJ9\n2,KJFK\n3,YSSY\n",
        None,
    );
    win.cursor_on("airport_ident");
    until_picking(&mut win, |win| win.press("&"));
    win.key(egui::Key::Enter);
    win.settle_reads();
    win.settle();
    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    assert!(
        drawn.verification_badge.is_some() && drawn.profile_error.is_none(),
        "the matching keys draw a profile first: {:?}",
        drawn.profile_error
    );

    let picker = drawn
        .key_pickers
        .iter()
        .find(|(side, column, _)| *side == CleanSide::Right && column == "ident")
        .map(|(_, _, rect)| *rect)
        .unwrap_or_else(|| panic!("no picker shows airports.ident: {:?}", drawn.key_pickers));
    win.click(picker.center());
    win.settle();
    win.click_text("number");
    win.settle_reads();
    win.settle();

    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    let error = drawn.profile_error.as_deref().unwrap_or_default();
    assert!(
        error.starts_with(
            "Cannot join these columns: `runways.airport_ident` contains text such as '1NJ9', \
             but `airports.number` contains whole numbers."
        ),
        "{error}"
    );
    assert!(
        drawn.verification_badge.is_none(),
        "the profile of the earlier keys is gone"
    );
}

#[test]
fn join_tables_prefers_unique_parent_key_over_many_to_many_same_name_column() {
    let cities_csv = concat!(
        "name,country,region\n",
        "Sydney,Australia,Oceania\n",
        "Melbourne,Australia,Oceania\n",
        "Auckland,New Zealand,Oceania\n",
        "Tokyo,Japan,Asia\n",
        "Osaka,Japan,Asia\n",
        "Seoul,South Korea,Asia\n",
        "London,United Kingdom,Europe\n",
        "Paris,France,Europe\n",
        "Berlin,Germany,Europe\n",
        "Rome,Italy,Europe\n",
        "Madrid,Spain,Europe\n",
    );
    let countries_csv = concat!(
        "name,region\n",
        "Australia,Oceania\n",
        "New Zealand,Oceania\n",
        "Japan,Asia\n",
        "South Korea,Asia\n",
        "United Kingdom,Europe\n",
        "France,Europe\n",
        "Germany,Europe\n",
        "Italy,Europe\n",
        "Spain,Europe\n",
    );
    let mut win = window_with_second_csv(
        "cities.csv",
        cities_csv,
        "countries",
        "countries.csv",
        countries_csv,
        None,
    );
    // Start with cursor on the M:N shared column `region`.
    win.cursor_on("region");
    until_picking(&mut win, |win| win.press("&"));
    take(&mut win, "countries");

    let draft = win.making().expect("the join is being made");
    assert_eq!(draft.value("using"), None);
    assert_eq!(
        draft.value("condition"),
        Some("cities.country = countries.\"name\"")
    );
}

#[test]
fn join_tables_semantic_type_breaks_tie_between_equally_overlapping_unique_keys() {
    let left_csv = concat!(
        "code_a,code_b,amount\n",
        "AU,AU,10\n",
        "NZ,NZ,20\n",
        "JP,JP,30\n",
        "GB,GB,40\n",
        "FR,FR,50\n",
    );
    let right_csv = concat!(
        "alpha,beta,label\n",
        "AU,AU,Australia\n",
        "NZ,NZ,New Zealand\n",
        "JP,JP,Japan\n",
        "GB,GB,United Kingdom\n",
        "FR,FR,France\n",
    );
    let model = unlinked_model_yaml(&[
        ModelDatasetSpec {
            name: "left_tbl",
            source: "left_tbl.csv",
            primary_key: &[],
            fields: &[
                ("code_a", None),
                ("code_b", Some("geography.location.country_code")),
                ("amount", None),
            ],
        },
        ModelDatasetSpec {
            name: "right_tbl",
            source: "right_tbl.csv",
            primary_key: &[],
            fields: &[
                ("alpha", None),
                ("beta", Some("geography.location.country_code")),
                ("label", None),
            ],
        },
    ]);
    let mut win = window_with_second_csv(
        "left_tbl.csv",
        left_csv,
        "right_tbl",
        "right_tbl.csv",
        right_csv,
        Some(&model),
    );
    win.cursor_on("code_a");
    until_picking(&mut win, |win| win.press("&"));
    take(&mut win, "right_tbl");

    let draft = win.making().expect("the join is being made");
    assert_eq!(draft.value("using"), None);
    assert_eq!(
        draft.value("condition"),
        Some("left_tbl.code_b = right_tbl.beta")
    );
}

#[test]
fn join_tables_prefers_foreign_key_over_large_sequential_id_overlap() {
    use std::fmt::Write as _;
    let mut orders_csv = String::from("id,customer_id,amount\n");
    for id in 1..=2_000 {
        let customer_id = ((id - 1) % 500) + 1;
        let _ = writeln!(orders_csv, "{id},{customer_id},{}", id * 10);
    }
    let mut customers_csv = String::from("id,tier\n");
    for id in 1..=500 {
        let _ = writeln!(customers_csv, "{id},tier_{}", id % 4);
    }
    let mut win = window_with_second_csv(
        "orders.csv",
        &orders_csv,
        "customers",
        "customers.csv",
        &customers_csv,
        None,
    );
    // Start with cursor on `id` to ensure same-name sequential IDs do not win.
    win.cursor_on("id");
    until_picking(&mut win, |win| win.press("&"));
    take(&mut win, "customers");

    let draft = win.making().expect("the join is being made");
    assert_eq!(
        draft.value("using"),
        None,
        "must not pick USING (id) when orders.id spans 1..2000 and customers.id spans 1..500"
    );
    assert_eq!(
        draft.value("condition"),
        Some("orders.customer_id = customers.id")
    );
}

#[test]
fn join_tables_keep_during_sampling_does_not_stall_proposal() {
    let mut win = window();
    win.cursor_on("house_age");
    until_picking(&mut win, |win| win.press("&"));
    win.key(egui::Key::Enter);
    assert!(win.making().is_some(), "{:?}", win.said());

    // Pressing Enter while the async key proposal is arriving polls `DraftReads`
    // inside `keep_making`; the proposal must still be applied and previewed
    // rather than stalling with `pending_join_key_proposal` stuck true.
    let deadline = Instant::now() + Duration::from_secs(60);
    while win.making().is_some_and(|d| d.value("using").is_none()) {
        assert!(Instant::now() < deadline, "join proposal stalled");
        win.key(egui::Key::Enter);
        std::thread::sleep(Duration::from_millis(2));
    }
    win.settle_reads();
    if let Some(draft) = win.making() {
        assert_eq!(draft.value("using"), Some("house_age"));
        win.wait_for_preview();
    } else {
        // If `Enter` landed right after the preview answered, the step kept cleanly.
        assert_eq!(win.kept().len(), 1);
    }
}
