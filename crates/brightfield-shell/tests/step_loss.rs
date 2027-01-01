//! End-to-end window tests for what a step lost: the count on its row and on a
//! closed drawer's, the Step section's account with the rows or values one
//! click away, the repair it offers, and the chart's Reads line as a link to
//! the step it reads.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::GridCursor;
use brightfield_shell::inspector::Section;
use brightfield_shell::protocol::{
    NodeView, SpineRole, SpineRow, BACK_TO_TABLE, KEEP_REPAIR, LOSS_NEEDS_RUN,
    LOST_ROWS_MAY_DIFFER, SHOW_ROWS_LEFT_OUT, SHOW_VALUES_NOT_CONVERTED,
};
use brightfield_shell::step_loss::StepKind;
use brightfield_shell::trust;
use brightfield_shell::window::{Boot, CanvasHolds, RightRailTab, REPAIR_WAITS};

use crate::support::scenes::{self, press, Window};

const PATIENCE: Duration = Duration::from_secs(30);

/// One step of each kind over a table of six orders. Order 2 converts in
/// neither column the layout asks for, and order 5 has no amount at all.
const STEPS: &[(&str, &str)] = &[
    (
        "orders",
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM (VALUES \
         (1, '10', '2026-01-05', 'north'), (2, '£20', 'soon', 'north'), \
         (3, '30', '2026-02-07', 'south'), (4, '40', '2026-03-09', 'south'), \
         (5, NULL, '2026-04-01', 'south'), (1, '10', '2026-01-05', 'north')) \
         t(id, amount, day, region);\n",
    ),
    (
        "kept",
        "CREATE OR REPLACE TABLE kept AS SELECT * FROM orders WHERE amount <> '40';\n",
    ),
    (
        "fitted",
        "-- generated: map-schema on orders\n\
         -- operation: {\"arguments\":{\"mapping\":[\
         {\"from\":\"amount\",\"to\":\"total\",\"type\":\"DOUBLE\"},\
         {\"from\":\"day\",\"to\":\"day\",\"type\":\"DATE\",\"default\":\"'2026-12-31'\"}],\
         \"try_cast\":true},\"on\":\"orders\",\"operation\":\"map-schema\"}\n\
         CREATE OR REPLACE TABLE fitted AS SELECT TRY_CAST(amount AS DOUBLE) AS total, \
         coalesce(TRY_CAST(day AS DATE), CAST('2026-12-31' AS DATE)) AS day FROM orders;\n",
    ),
    (
        "typed",
        "-- generated: cast-column on orders\n\
         -- operation: {\"arguments\":{\"column\":\"id\",\"type\":\"VARCHAR\"},\
         \"on\":\"orders\",\"operation\":\"cast-column\"}\n\
         CREATE OR REPLACE TABLE typed AS SELECT * REPLACE (CAST(id AS VARCHAR) AS id) FROM orders;\n",
    ),
    (
        "distinct_orders",
        "-- generated: dedupe-rows on orders\n\
         -- operation: {\"arguments\":{},\"on\":\"orders\",\"operation\":\"dedupe-rows\"}\n\
         CREATE OR REPLACE TABLE distinct_orders AS SELECT DISTINCT * FROM orders;\n",
    ),
    (
        "ranked",
        "CREATE OR REPLACE TABLE ranked AS SELECT *, row_number() OVER (ORDER BY id) AS place \
         FROM orders QUALIFY place < 4;\n",
    ),
];

/// Write the Protocol of [`STEPS`] in a fresh folder, and run it as a run
/// outside the window would.
fn orders_protocol(name: &str) -> PathBuf {
    protocol_of(name, STEPS)
}

/// Write the Protocol of `steps`, each a name and its SQL, and run it.
fn protocol_of(name: &str, steps: &[(&str, &str)]) -> PathBuf {
    let dir = scenes::scratch().join(format!("loss-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).expect("the models folder");
    let mut manifest = format!("name: {name}\nengine: duckdb\ndb: local.duckdb\nsteps:\n");
    for (step, sql) in steps {
        manifest.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
        std::fs::write(dir.join(format!("models/{step}.sql")), sql).expect("a step writes");
    }
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("the manifest writes");
    run_outside(&dir);
    dir
}

fn run_outside(dir: &Path) {
    let ran = brightfield_shell::run::Run::begin(&scenes::runner(), dir, || {}).wait();
    assert!(ran.succeeded, "{}", ran.log);
}

fn open(dir: &Path) -> Window {
    let mut win = Window::open_with_runner(Boot::empty(), Some(scenes::runner()));
    tall(&mut win);
    win.open_path(&dir.join("arcform.yaml"));
    win.expand_spine();
    win
}

/// A screen the whole Step section stands on, since only what is drawn is read.
fn tall(win: &mut Window) {
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 2000.0));
}

fn trusted(name: &str) -> (PathBuf, Window) {
    let dir = orders_protocol(name);
    trust::Store::current().trust(&dir).expect("trusted");
    let win = open(&dir);
    (dir, win)
}

fn until(win: &mut Window, what: &str, mut done: impl FnMut(&Window) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        win.settle();
        if done(win) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: canvas {:?}, rows {:?}, {}",
            win.app.canvas_holds(),
            outputs(win),
            win.said()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Wait for the window to have read `step` as a filter. Its row says the same
/// until then as it does where no count is given.
fn read_as_a_filter(win: &mut Window, step: &str) {
    until(win, "the step read as a filter", |w| {
        let kinds = &w.app.protocol_model().step_readings().kinds;
        matches!(kinds.get(step), Some(StepKind::Filter { .. }))
    });
    win.settle();
}

fn rows(win: &Window) -> Vec<SpineRow> {
    win.app.protocol_model().spine().into_iter().collect()
}

fn outputs(win: &Window) -> Vec<(String, Option<String>)> {
    rows(win).into_iter().map(|r| (r.label, r.output)).collect()
}

/// What the row of the table `label` says it made.
fn output(win: &Window, label: &str) -> Option<String> {
    rows(win)
        .into_iter()
        .find(|r| r.label == label && r.role != SpineRole::Step)
        .and_then(|r| r.output)
}

/// The words the right rail drew.
fn rail(win: &Window) -> Vec<&str> {
    let words = win.drawn.iter().filter(|(at, _)| at.left() > 1000.0);
    words.map(|(_, t)| t.as_str()).collect()
}

fn says(win: &Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, t)| t == text)
}

fn says_part(win: &Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, t)| t.contains(text))
}

/// Click the row of the table `label`, with the Step section in view.
fn pick(win: &mut Window, label: &str) {
    let at = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.label == label && r.role != SpineRole::Step)
        .unwrap_or_else(|| panic!("no row for {label}: {:?}", outputs(win)))
        .name_rect
        .center();
    win.click(at);
    show_section(win, Section::Step);
}

fn show_section(win: &mut Window, section: Section) {
    win.app.set_right_rail_tab(RightRailTab::Inspector);
    win.settle();
    let sections = win.app.inspector_sections().to_vec();
    let open: Vec<Section> = sections
        .iter()
        .filter(|(s, open)| *open && *s != section)
        .map(|(s, _)| *s)
        .collect();
    for other in open {
        win.app.toggle_inspector_section(other);
    }
    if sections.contains(&(section, false)) {
        win.app.toggle_inspector_section(section);
    }
    win.settle();
    assert!(
        win.app.inspector_sections().contains(&(section, true)),
        "{:?}",
        win.app.inspector_sections()
    );
}

fn click_text(win: &mut Window, text: &str) {
    let at = win
        .drawn
        .iter()
        .find(|(_, t)| t == text)
        .unwrap_or_else(|| panic!("no {text:?} is drawn: {:?}", rail(win)))
        .0;
    win.click(at.center());
    win.settle();
}

/// The page the grid shows in place of a table: its columns, and each row's
/// text in the columns `wanted`.
fn grid_page(win: &Window, wanted: &[&str]) -> Option<Vec<Vec<String>>> {
    let page = win.app.chart_doc().grid_preview()?.page()?;
    let at: Vec<usize> = wanted
        .iter()
        .map(|name| page.columns.iter().position(|c| c.name == *name))
        .collect::<Option<_>>()?;
    let mut rows: Vec<Vec<String>> = page
        .rows
        .iter()
        .map(|row| at.iter().map(|i| row[*i].full().to_string()).collect())
        .collect();
    rows.sort();
    Some(rows)
}

fn cells(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| row.iter().map(|c| (*c).to_string()).collect())
        .collect()
}

/// Each kind of step says its rows, and only a filter and a layout say that
/// anything was lost. The Protocol was run outside the window, and the layout's
/// values are counted all the same, before its section is opened.
#[test]
fn each_kind_of_step_says_what_it_lost_and_no_other_does() {
    let (_, mut win) = trusted("kinds");
    until(&mut win, "the layout's count", |w| {
        output(w, "fitted").as_deref() == Some("6 rows, 2 values not converted")
    });
    assert_eq!(output(&win, "kept").as_deref(), Some("4 rows, 2 left out"));
    for (table, said) in [
        ("orders", "6 rows"),
        ("typed", "6 rows"),
        ("distinct_orders", "5 rows"),
        ("ranked", "3 rows"),
    ] {
        assert_eq!(output(&win, table).as_deref(), Some(said), "{table}");
    }

    // A step that gives other rows than it reads says both counts.
    pick(&mut win, "distinct_orders");
    assert!(says(&win, "6 rows in from orders"), "{:?}", rail(&win));
    assert!(says(&win, "5 rows out"));
    assert!(!rail(&win).iter().any(|t| t.contains("left out")));
    // A step read as none of these says what it made and no more.
    pick(&mut win, "ranked");
    assert!(says(&win, "3 rows out"));
    assert!(!rail(&win).iter().any(|t| t.contains(" in from ")));
}

/// The rows a filter left out are those its condition is false for and those it
/// is missing for, and the way back is in the same place.
#[test]
fn a_filters_left_out_rows_open_in_the_grid_with_the_missing_ones() {
    let (_, mut win) = trusted("filter");
    until(&mut win, "the filter's count", |w| {
        output(w, "kept").as_deref() == Some("4 rows, 2 left out")
    });
    pick(&mut win, "kept");
    assert!(says(&win, "6 rows in from orders"), "{:?}", rail(&win));
    assert!(says(&win, "4 rows out"));
    assert!(says(&win, "2 rows left out"));
    click_text(&mut win, SHOW_ROWS_LEFT_OUT);
    until(&mut win, "the rows left out", |w| w.app.shows_lost_rows());
    assert_eq!(
        grid_page(&win, &["id", "amount"]),
        Some(cells(&[&["4", "40"], &["5", "NULL"]]))
    );
    assert!(
        says(&win, "kept \u{b7} 2 rows left out"),
        "{:?}",
        rail(&win)
    );
    click_text(&mut win, BACK_TO_TABLE);
    assert!(!win.app.shows_lost_rows());

    // Leaving the step's grid lets its rows go.
    click_text(&mut win, SHOW_ROWS_LEFT_OUT);
    until(&mut win, "the rows again", |w| w.app.shows_lost_rows());
    pick(&mut win, "ranked");
    assert!(!win.app.shows_lost_rows());
}

/// From the graph, with no table's grid opened yet, the first click opens the
/// rows, though the window takes the step's table on the way.
#[test]
fn the_rows_left_out_open_at_the_first_click_from_the_graph() {
    let (_, mut win) = trusted("first_click");
    until(&mut win, "the filter's count", |w| {
        output(w, "kept").as_deref() == Some("4 rows, 2 left out")
    });
    let kept = win.app.protocol_model().table_made_by("kept").cloned();
    let kept = kept.expect("its table");
    win.app.protocol_model_mut().select_id(kept);
    win.settle();
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::Graph));
    show_section(&mut win, Section::Step);
    click_text(&mut win, SHOW_ROWS_LEFT_OUT);
    until(&mut win, "the rows left out", |w| w.app.shows_lost_rows());
    assert_eq!(grid_page(&win, &["id"]), Some(cells(&[&["4"], &["5"]])));
}

/// A typed source says the rows of each table it reads, whichever sorts first:
/// here one folded in stands before its own.
#[test]
fn a_typed_source_says_the_rows_of_each_table_it_reads() {
    let dir = protocol_of(
        "folded",
        &[
            (
                "raw",
                "CREATE OR REPLACE TABLE raw_orders AS SELECT i AS id FROM range(6) t(i);\n",
            ),
            (
                "areas",
                "CREATE OR REPLACE TABLE raw_areas AS SELECT i AS id FROM range(2) t(i);\n",
            ),
            (
                "orders",
                "CREATE OR REPLACE TABLE orders AS SELECT o.* FROM raw_orders o \
                 LEFT JOIN raw_areas a USING (id);\n",
            ),
            (
                "failed",
                "CREATE OR REPLACE TABLE orders__failed AS SELECT * FROM raw_orders LIMIT 1;\n",
            ),
        ],
    );
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the source's table", |w| {
        output(w, "orders").is_some_and(|o| o.starts_with("6 rows"))
    });
    pick(&mut win, "orders");
    assert!(says(&win, "6 rows in from raw_orders"), "{:?}", rail(&win));
    assert!(says(&win, "2 rows in from raw_areas"), "{:?}", rail(&win));
}

/// The run counts tables as it ends, so where a later step adds rows to a
/// filter's table, what the filter left out is counted by its condition.
#[test]
fn a_filter_whose_table_a_later_step_changes_still_says_what_it_left_out() {
    let dir = protocol_of(
        "upserted",
        &[
            STEPS[0],
            STEPS[1],
            (
                "more",
                "INSERT INTO kept SELECT * FROM orders WHERE id = 4;\n",
            ),
        ],
    );
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the filter's count", |w| {
        output(w, "kept").as_deref() == Some("5 rows, 2 left out")
    });
    // The row says what the table holds now, and the section what the step made.
    pick(&mut win, "kept");
    until(&mut win, "the section's count", |w| {
        says(w, "2 rows left out")
    });
    for said in ["6 rows in from orders", "4 rows out"] {
        assert!(says(&win, said), "{said}: {:?}", rail(&win));
    }
}

/// The run lowered the table and the step that did so has been changed since,
/// so it is the run's own record that says the count would be wrong.
#[test]
fn a_change_the_run_made_is_known_after_its_step_is_edited() {
    let dir = protocol_of(
        "edited_since",
        &[
            STEPS[0],
            STEPS[1],
            ("gone", "DELETE FROM orders WHERE id = 4;\n"),
        ],
    );
    let other = "CREATE OR REPLACE TABLE other AS SELECT 1 AS id;\n";
    std::fs::write(dir.join("models/gone.sql"), other).expect("the step writes");
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    read_as_a_filter(&mut win, "kept");
    assert_eq!(output(&win, "kept").as_deref(), Some("4 rows"));
}

/// A condition on chance has the run's count and no rows to show, since asking
/// it again may leave out others.
#[test]
fn the_rows_a_filter_on_chance_left_out_are_counted_and_not_shown() {
    let chance = "CREATE OR REPLACE TABLE kept AS SELECT * FROM orders \
                  WHERE random() >= 0 AND amount <> '40';\n";
    let dir = protocol_of("chance", &[STEPS[0], ("kept", chance)]);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the count", |w| {
        output(w, "kept").as_deref() == Some("4 rows, 2 left out")
    });
    pick(&mut win, "kept");
    until(&mut win, "why they are not shown", |w| {
        says(w, LOST_ROWS_MAY_DIFFER)
    });
    assert!(says(&win, "2 rows left out"), "{:?}", rail(&win));
    assert!(!says(&win, SHOW_ROWS_LEFT_OUT));
}

/// A step that has become a view is read before a count is started of a step
/// that reads through it.
#[test]
fn no_count_starts_until_each_step_has_been_read() {
    let fitted = STEPS[2].1.replace("orders", "recent");
    let steps = |makes: &str| {
        let recent = format!("CREATE OR REPLACE {makes} AS SELECT * FROM orders;\n");
        protocol_of(
            "becomes_a_view",
            &[
                STEPS[0],
                ("recent", recent.as_str()),
                ("fitted", fitted.as_str()),
                ("gone", "DELETE FROM orders WHERE id = 4;\n"),
            ],
        )
    };
    let dir = steps("TABLE recent");
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the layout's count", |w| {
        output(w, "fitted").as_deref() == Some("6 rows, 2 values not converted")
    });
    let started = win.app.step_loss_reads_started();
    let dir = steps("VIEW recent");
    win.open_path(&dir.join("arcform.yaml"));
    win.expand_spine();
    until(&mut win, "the view read", |w| {
        w.app
            .protocol_model()
            .step_readings()
            .views
            .contains("recent")
    });
    win.settle();
    assert_eq!(win.app.step_loss_reads_started(), started);
    assert_eq!(output(&win, "fitted").as_deref(), Some("6 rows"));
}

/// The rows a step read are gone once a later step changes the table it read,
/// so nothing is said of what it lost. A change made before it is in the count.
#[test]
fn a_step_whose_input_changes_later_is_given_no_count() {
    let dir = protocol_of(
        "input_changed",
        &[
            STEPS[0],
            ("raised", "UPDATE orders SET amount = '40' WHERE id = 3;\n"),
            STEPS[1],
        ],
    );
    let mut win = open(&dir);
    until(&mut win, "the count, with no query to make it", |w| {
        output(w, "kept").as_deref() == Some("3 rows, 3 left out")
    });
    drop(win);
    let dir = protocol_of(
        "input_changed_later",
        &[
            STEPS[0],
            STEPS[1],
            STEPS[2],
            (
                "lowered",
                "UPDATE orders SET amount = '1', day = '2026-01-01';\n",
            ),
            STEPS[4],
        ],
    );
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the summary's rows", |w| {
        output(w, "distinct_orders").as_deref() == Some("5 rows")
    });
    pick(&mut win, "kept");
    read_as_a_filter(&mut win, "kept");
    assert_eq!(output(&win, "kept").as_deref(), Some("4 rows"));
    assert_eq!(output(&win, "fitted").as_deref(), Some("6 rows"));
    assert!(!says(&win, SHOW_ROWS_LEFT_OUT));
}

/// The table a condition looks values up in is one the step reads, too.
#[test]
fn a_filter_whose_lookup_changes_later_is_given_no_count() {
    let lookup = "CREATE OR REPLACE TABLE active AS SELECT 'north' AS region;\n";
    let kept = "CREATE OR REPLACE TABLE kept AS SELECT * FROM orders \
                WHERE region IN (SELECT region FROM active);\n";
    let steps = [
        STEPS[0],
        ("active", lookup),
        ("kept", kept),
        ("opened", "INSERT INTO active SELECT 'south';\n"),
        (
            "more",
            "INSERT INTO kept SELECT * FROM orders WHERE id = 4;\n",
        ),
        STEPS[2],
    ];
    for (name, steps) in [("lookup", &steps[..4]), ("lookup_both", &steps[..])] {
        let dir = protocol_of(name, steps);
        trust::Store::current().trust(&dir).expect("trusted");
        let mut win = open(&dir);
        if steps.len() > 4 {
            until(&mut win, "the counts after the filter's", |w| {
                output(w, "fitted").as_deref() == Some("6 rows, 2 values not converted")
            });
        }
        pick(&mut win, "kept");
        read_as_a_filter(&mut win, "kept");
        let made = output(&win, "kept");
        assert!(
            matches!(made.as_deref(), Some("3 rows" | "4 rows")),
            "{made:?}"
        );
        assert!(!says(&win, SHOW_ROWS_LEFT_OUT));
    }
}

/// A step that writes over the table it reads, and one whose table a later
/// step makes again from nothing, leave no rows to count from.
#[test]
fn a_step_whose_input_is_written_over_is_given_no_count() {
    let over = "CREATE OR REPLACE TABLE orders AS SELECT * FROM orders WHERE amount <> '40';\n";
    let again = "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id, '10' AS amount;\n";
    let itself: &[_] = &[STEPS[0], ("trimmed", over)];
    let later: &[_] = &[STEPS[0], STEPS[1], ("again", again)];
    for (name, steps, label, rows) in [
        ("over_itself", itself, "orders", "4 rows"),
        ("made_again", later, "kept", "4 rows"),
    ] {
        let dir = protocol_of(name, steps);
        trust::Store::current().trust(&dir).expect("trusted");
        let mut win = open(&dir);
        pick(&mut win, label);
        read_as_a_filter(&mut win, steps[1].0);
        assert_eq!(output(&win, label).as_deref(), Some(rows), "{name}");
        assert!(!says(&win, SHOW_ROWS_LEFT_OUT), "{name}");
    }
}

/// A view's rows are those of its table as it stands, so a later change of the
/// table is one of the view. A table made from it holds the rows it was made of.
#[test]
fn a_filter_of_a_view_is_given_no_count_once_its_table_changes() {
    let kept = "CREATE OR REPLACE TABLE kept AS SELECT * FROM recent WHERE amount <> '40';\n";
    let gone = "DELETE FROM orders WHERE id = 4;\n";
    for (name, recent, says_made) in [
        ("of_a_view", "VIEW", "4 rows"),
        ("of_a_table", "TABLE", "4 rows, 2 left out"),
    ] {
        let recent = format!("CREATE OR REPLACE {recent} recent AS SELECT * FROM orders;\n");
        let steps = [
            STEPS[0],
            ("recent", recent.as_str()),
            ("kept", kept),
            ("gone", gone),
        ];
        let dir = protocol_of(name, &steps);
        trust::Store::current().trust(&dir).expect("trusted");
        let mut win = open(&dir);
        pick(&mut win, "kept");
        read_as_a_filter(&mut win, "kept");
        assert_eq!(output(&win, "kept").as_deref(), Some(says_made), "{name}");
        assert_eq!(
            says(&win, SHOW_ROWS_LEFT_OUT),
            says_made != "4 rows",
            "{name}"
        );
    }
}

/// No query is started for a count that a view's changed table rules out, and
/// a table made in the same step as a view keeps the count of its reader.
#[test]
fn only_a_view_passes_on_a_change_of_its_table() {
    let fitted = STEPS[2].1.replace("orders", "recent");
    let view = "CREATE OR REPLACE VIEW recent AS SELECT * FROM orders;\n";
    let gone = "DELETE FROM orders WHERE id = 4;\n";
    let steps = [
        STEPS[0],
        ("recent", view),
        ("fitted", fitted.as_str()),
        ("gone", gone),
    ];
    let dir = protocol_of("fitted_view", &steps);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the layout step read", |w| {
        let kinds = &w.app.protocol_model().step_readings().kinds;
        matches!(kinds.get("fitted"), Some(StepKind::Layout(_)))
    });
    win.settle();
    assert_eq!(win.app.step_loss_reads_started(), 0);
    assert_eq!(output(&win, "fitted").as_deref(), Some("6 rows"));
    drop(win);

    let both = "CREATE OR REPLACE TABLE held AS SELECT * FROM orders;\n\
                CREATE OR REPLACE VIEW recent AS SELECT * FROM orders;\n";
    let kept = "CREATE OR REPLACE TABLE kept AS SELECT * FROM held WHERE amount <> '40';\n";
    let steps = [STEPS[0], ("both", both), ("kept", kept), ("gone", gone)];
    let dir = protocol_of("beside_a_view", &steps);
    let mut win = open(&dir);
    until(&mut win, "the filter's count", |w| {
        output(w, "kept").as_deref() == Some("4 rows, 2 left out")
    });
}

/// A step file put back as it ran is not out of date, with no table held.
#[test]
fn a_step_put_back_as_it_ran_has_its_count_again() {
    let (dir, mut win) = trusted("put_back");
    let model = dir.join("models/kept.sql");
    let ran = std::fs::read_to_string(&model).expect("the step");
    let counted = |w: &Window| output(w, "kept").as_deref() == Some("4 rows, 2 left out");
    until(&mut win, "the filter's count", counted);
    std::fs::write(&model, ran.replace("'40'", "'30'")).expect("the edit writes");
    win.open_path(&dir.join("arcform.yaml"));
    win.expand_spine();
    until(&mut win, "the step out of date", |w| !counted(w));
    std::fs::write(&model, ran).expect("the step is put back");
    win.open_path(&dir.join("arcform.yaml"));
    win.expand_spine();
    until(&mut win, "the filter's count again", counted);
    assert!(win.app.protocol_model().source().is_none());
}

/// A filter's condition may use a run parameter. The rows it left out are
/// those of the value the run was given, and not of one typed since.
#[test]
fn a_filter_on_a_run_parameter_shows_the_rows_that_run_left_out() {
    let steps = [
        STEPS[0],
        (
            "picked",
            "CREATE OR REPLACE TABLE picked AS SELECT id, region FROM orders \
             WHERE region = getenv('ARC_PARAM_REGION');\n",
        ),
        (
            "added",
            "CREATE OR REPLACE TABLE added AS SELECT id, region FROM orders \
             WHERE region = getenv('ARC_PARAM_REGION');\n",
        ),
        ("more", "INSERT INTO added SELECT 9, 'south';\n"),
    ];
    let dir = protocol_of("parameter", &steps);
    let manifest = dir.join("arcform.yaml");
    let text = std::fs::read_to_string(&manifest).expect("the manifest");
    let params = "params:\n  region:\n    default: north\nsteps:\n";
    std::fs::write(&manifest, text.replace("steps:\n", params)).expect("it writes");
    run_outside(&dir);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the filters' counts", |w| {
        output(w, "picked").as_deref() == Some("3 rows, 3 left out")
            && output(w, "added").as_deref() == Some("4 rows, 3 left out")
    });
    brightfield_shell::run_params::give(&dir, "region", "south");
    pick(&mut win, "picked");
    click_text(&mut win, SHOW_ROWS_LEFT_OUT);
    until(&mut win, "the rows left out", |w| w.app.shows_lost_rows());
    assert_eq!(
        grid_page(&win, &["id", "region"]),
        Some(cells(&[&["3", "south"], &["4", "south"], &["5", "south"]]))
    );
    brightfield_shell::run_params::give(&dir, "region", "");
}

/// A filter converts no value, so a count of it that fails says rows.
#[test]
fn a_filter_that_could_not_be_counted_speaks_of_rows() {
    let dir = protocol_of(
        "uncounted",
        &[
            STEPS[0],
            (
                "kept",
                "CREATE OR REPLACE TABLE kept AS SELECT * FROM orders \
                 WHERE region <> getenv('BRIGHTFIELD_TEST_NOT_SET');\n",
            ),
            (
                "more",
                "INSERT INTO kept SELECT * FROM orders WHERE id = 4;\n",
            ),
        ],
    );
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the failed count", |w| {
        output(w, "kept").is_some_and(|said| said.contains("could not be counted"))
    });
    pick(&mut win, "kept");
    // Opening the table reads the Protocol again, and the count with it.
    until(&mut win, "the reason in the section", |w| {
        let said = rail(w).join(" ");
        assert!(!said.contains("convert"), "{said}");
        said.contains("The rows left out could not be counted")
    });
}

/// A step file changed on disk while the Protocol is open is out of date once
/// a table is opened, too.
#[test]
fn a_step_changed_while_it_is_open_says_to_run_it_with_its_table_held() {
    let (dir, mut win) = trusted("changed_open");
    until(&mut win, "the filter's count", |w| {
        output(w, "kept").as_deref() == Some("4 rows, 2 left out")
    });
    std::fs::write(
        dir.join("models/kept.sql"),
        "CREATE OR REPLACE TABLE kept AS SELECT * FROM orders WHERE amount <> '30';\n",
    )
    .expect("the edit writes");
    pick(&mut win, "kept");
    assert!(
        win.app.protocol_model().source().is_some(),
        "a table is held"
    );
    assert!(says(&win, LOSS_NEEDS_RUN), "{:?}", rail(&win));
    assert!(!says(&win, SHOW_ROWS_LEFT_OUT));
}

/// One row that fails in two columns is two values, and one a default took the
/// place of is among them, as it was written.
#[test]
fn a_layouts_values_open_as_they_were_whatever_replaced_them() {
    let (_, mut win) = trusted("layout");
    until(&mut win, "the layout's count", |w| {
        output(w, "fitted").as_deref() == Some("6 rows, 2 values not converted")
    });
    pick(&mut win, "fitted");
    click_text(&mut win, SHOW_VALUES_NOT_CONVERTED);
    until(&mut win, "the values", |w| w.app.shows_lost_rows());
    assert_eq!(
        grid_page(&win, &["column", "value", "id"]),
        Some(cells(&[&["day", "soon", "2"], &["total", "£20", "2"]]))
    );
}

/// An untrusted Protocol's row says why its values are not counted, a filter's
/// count still comes from the run's record, and no query is started, not by
/// opening it nor by asking for the rows. Trust counts them.
#[test]
fn a_restricted_protocol_starts_no_query() {
    let dir = orders_protocol("restricted");
    let mut win = open(&dir);
    assert!(win.app.restricted().is_some());
    until(&mut win, "the steps' kinds", |w| {
        output(w, "fitted").as_deref() == Some("6 rows, not counted until this Protocol is trusted")
    });
    assert_eq!(output(&win, "kept").as_deref(), Some("4 rows, 2 left out"));
    pick(&mut win, "kept");
    assert!(says(&win, "2 rows left out"), "{:?}", rail(&win));
    assert!(!says(&win, SHOW_ROWS_LEFT_OUT));
    pick(&mut win, "fitted");
    for _ in 0..20 {
        win.settle();
    }
    assert_eq!(win.app.step_loss_reads_started(), 0);

    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    until(&mut win, "the count once trusted", |w| {
        output(w, "fitted").as_deref() == Some("6 rows, 2 values not converted")
    });
    assert_eq!(win.app.step_loss_reads_started(), 1, "counted once");
}

/// Trust taken away while the window holds the Protocol stops the queries, and
/// the section says why in place of the rows.
#[test]
fn a_protocol_whose_trust_was_withdrawn_starts_no_query() {
    let (dir, mut win) = trusted("withdrawn");
    until(&mut win, "the layout's count", |w| {
        output(w, "fitted").as_deref() == Some("6 rows, 2 values not converted")
    });
    pick(&mut win, "fitted");
    assert!(says(&win, SHOW_VALUES_NOT_CONVERTED));
    let started = win.app.step_loss_reads_started();
    trust::Store::current()
        .revoke_protocol(&dir)
        .expect("revoked");
    until(&mut win, "the button to go", |w| {
        !says(w, SHOW_VALUES_NOT_CONVERTED)
    });
    assert!(win.app.restricted().is_none(), "the window still holds it");
    pick(&mut win, "kept");
    assert!(!says(&win, SHOW_ROWS_LEFT_OUT), "{:?}", rail(&win));
    assert_eq!(win.app.step_loss_reads_started(), started);
}

/// A step changed since the run hides its counts and says to run it.
#[test]
fn a_step_changed_since_the_run_says_to_run_it() {
    let (dir, _) = trusted("stale");
    std::fs::write(
        dir.join("models/kept.sql"),
        "CREATE OR REPLACE TABLE kept AS SELECT * FROM orders WHERE amount <> '30';\n",
    )
    .expect("the edit writes");
    let mut win = open(&dir);
    until(&mut win, "the other counts", |w| {
        output(w, "fitted").as_deref() == Some("6 rows, 2 values not converted")
    });
    assert!(!output(&win, "kept").is_some_and(|o| o.contains("left out")));
    pick(&mut win, "kept");
    assert!(says(&win, LOSS_NEEDS_RUN), "{:?}", rail(&win));
}

/// A CSV of a year's orders, with March's days written as the others are not,
/// and three amounts with a pound sign.
fn year_of_orders(name: &str) -> PathBuf {
    let dir = scenes::scratch().join(format!("loss-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the folder");
    let mut text = String::from("day,amount\n");
    for month in 1..=12u32 {
        for day in 1..=20u32 {
            let written = if month == 3 && day <= 5 {
                format!("the {day} of March")
            } else {
                format!("2025-{month:02}-{day:02}")
            };
            let pound = if month == 6 && day <= 3 { "£" } else { "" };
            text.push_str(&format!("{written},{pound}{}.5\n", 100 + day * month));
        }
    }
    let csv = dir.join("orders.csv");
    std::fs::write(&csv, text).expect("the file writes");
    csv
}

/// Record `types` as those chosen for the columns of the one table in `dir`.
fn choose_types(dir: &Path, types: &[(&str, &str)]) {
    use brightfield_shell::column_record::{read_record, write_record};
    let package = dir.join("packages/orders/datapackage.json");
    let mut record = read_record(&package, "orders")
        .expect("the package reads")
        .expect("it records the table");
    for (column, finetype) in types {
        let field = record.fields.entry((*column).to_string()).or_default();
        field.label = Some((*finetype).to_string());
        field.nominated = true;
    }
    write_record(&package, "orders", &record).expect("the package writes");
}

/// Open `csv` as a Protocol, with its columns typed as FineType types them:
/// this build's own reading of a file leaves both as text.
fn open_csv(csv: &Path) -> Window {
    let mut win = Window::open_with_runner(Boot::empty(), Some(scenes::runner()));
    win.open_path(csv);
    let dir = win.app.open_protocol_dir().expect("a Protocol");
    drop(win);
    choose_types(
        &dir,
        &[
            ("day", "datetime.date.iso"),
            ("amount", "representation.numeric.decimal_number"),
        ],
    );
    brightfield_shell::data_file::reload_one_table(&dir, &scenes::runner()).expect("reloads");
    let mut win = Window::open_with_runner(Boot::empty(), Some(scenes::runner()));
    tall(&mut win);
    win.open_path(&dir);
    win.expand_spine();
    until(&mut win, "the file's Protocol", |w| {
        output(w, "orders").is_some_and(|o| o.contains("not converted"))
    });
    win
}

/// Press Tab until the control at `rect` has the keyboard, then Enter.
fn enter_by_keyboard(win: &mut Window, rect: impl Fn(&Window) -> Option<egui::Rect>) {
    for _ in 0..400 {
        win.key(egui::Key::Tab);
        let focused = win
            .ctx
            .memory(egui::Memory::focused)
            .and_then(|id| win.ctx.read_response(id));
        if let (Some(focused), Some(rect)) = (focused, rect(win)) {
            if focused.rect.expand(1.0).contains(rect.center()) && focused.rect.height() < 60.0 {
                win.frame(egui::Modifiers::NONE, vec![press(egui::Key::Enter)]);
                win.settle();
                return;
            }
        }
    }
    panic!("Tab never reached the control: {:?}", rail(win));
}

/// **Find a missing month**: from a chart to the table it reads, whose step
/// says how many values did not convert, to those values, which are March's.
/// `by_keyboard` drives it with Tab and Enter and no pointer.
fn find_the_missing_month(by_keyboard: bool) {
    let csv = year_of_orders(if by_keyboard { "month-keys" } else { "month" });
    let mut win = open_csv(&csv);
    assert_eq!(
        output(&win, "orders").as_deref(),
        Some("240 rows, 8 values not converted")
    );
    assert!(win.app.chart_doc().live_dashboard().is_some());
    show_section(&mut win, Section::Reads);
    if by_keyboard {
        enter_by_keyboard(&mut win, |w| w.app.inspector_reads_link().map(|l| l.1));
    } else {
        let (_, rect) = win.app.inspector_reads_link().expect("the line is a link");
        win.click(rect.center());
    }
    show_section(&mut win, Section::Step);
    assert!(says(&win, "8 values not converted"), "{:?}", rail(&win));
    if by_keyboard {
        enter_by_keyboard(&mut win, |w| {
            let mut drawn = w.drawn.iter();
            drawn
                .find(|(_, t)| t == SHOW_VALUES_NOT_CONVERTED)
                .map(|d| d.0)
        });
    } else {
        click_text(&mut win, SHOW_VALUES_NOT_CONVERTED);
    }
    let failed = win
        .app
        .protocol_model()
        .not_converted_table("silver_orders")
        .cloned();
    assert!(failed.is_some());
    assert_eq!(win.app.canvas_holds().node(), failed.as_ref());
    until(&mut win, "March's days", |w| {
        w.drawn.iter().any(|(_, t)| t == "the 1 of March")
    });
}

#[test]
fn a_missing_month_is_found_with_the_pointer() {
    find_the_missing_month(false);
}

#[test]
fn a_missing_month_is_found_from_the_keyboard() {
    find_the_missing_month(true);
}

/// The data file's Protocol in `dir`, run and opened with `steps` added to it.
fn with_steps(dir: &Path, steps: &[(&str, &str)]) -> Window {
    let manifest = dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest).expect("the manifest");
    for (step, sql) in steps {
        text.push_str(&format!("- name: {step}\n  sql: models/{step}.sql\n"));
        std::fs::write(dir.join(format!("models/{step}.sql")), sql).expect("the step writes");
    }
    std::fs::write(&manifest, text).expect("the manifest writes");
    run_outside(dir);
    let mut win = Window::open_with_runner(Boot::empty(), Some(scenes::runner()));
    tall(&mut win);
    win.open_path(dir);
    win.expand_spine();
    win
}

/// A step added to a data file's Protocol says what it lost, as one in a
/// Protocol of its own does.
#[test]
fn the_steps_saved_after_a_data_file_say_what_they_lost() {
    let win = open_csv(&year_of_orders("saved"));
    let dir = win.app.open_protocol_dir().expect("the Protocol's folder");
    drop(win);
    let steps = [
        (
            "dear",
            "CREATE OR REPLACE TABLE \"dear\" AS\nSELECT * FROM orders WHERE amount > 200\n",
        ),
        (
            "fitted",
            "-- generated: map-schema on orders\n\
             -- operation: {\"arguments\":{\"mapping\":[\
             {\"from\":\"amount\",\"to\":\"small\",\"type\":\"UTINYINT\"}],\
             \"try_cast\":true},\"on\":\"orders\",\"operation\":\"map-schema\"}\n\
             CREATE OR REPLACE TABLE \"fitted\" AS\nSELECT TRY_CAST(amount AS UTINYINT) AS small \
             FROM orders\n",
        ),
    ];
    let mut win = with_steps(&dir, &steps);
    until(&mut win, "both counts", |w| {
        output(w, "dear").as_deref() == Some("62 rows, 178 left out")
            && output(w, "fitted").as_deref() == Some("240 rows, 23 values not converted")
    });
    pick(&mut win, "dear");
    until(&mut win, "the way to the rows", |w| {
        says(w, SHOW_ROWS_LEFT_OUT)
    });
    click_text(&mut win, SHOW_ROWS_LEFT_OUT);
    until(&mut win, "the rows", |w| w.app.shows_lost_rows());
}

/// Press `key` on the grid's first cell, and give what the window said.
fn press_on_the_first_cell(win: &mut Window, key: &'static str) -> String {
    let grid = brightfield_workbench::PaneKey::new(brightfield_shell::data_grid::DATA);
    assert!(win.app.focus_pane(grid));
    win.settle();
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();
    win.press(key);
    win.app.operation_said().unwrap_or_default().to_string()
}

/// No operation starts on the values a step could not convert, which are not
/// its table's rows, and one does once its table is back in the grid. The
/// values can still be copied.
#[test]
fn an_operation_does_not_start_on_the_values_a_step_lost() {
    let win = open_csv(&year_of_orders("operations"));
    let dir = win.app.open_protocol_dir().expect("the Protocol's folder");
    drop(win);
    let fitted = "-- generated: map-schema on orders\n\
         -- operation: {\"arguments\":{\"mapping\":[\
         {\"from\":\"amount\",\"to\":\"small\",\"type\":\"UTINYINT\"}],\
         \"try_cast\":true},\"on\":\"orders\",\"operation\":\"map-schema\"}\n\
         CREATE OR REPLACE TABLE \"fitted\" AS\nSELECT TRY_CAST(amount AS UTINYINT) AS small \
         FROM orders\n";
    let mut win = with_steps(&dir, &[("fitted", fitted)]);
    until(&mut win, "the count", |w| {
        output(w, "fitted").as_deref() == Some("240 rows, 23 values not converted")
    });
    pick(&mut win, "fitted");
    until(&mut win, "the way to the values", |w| {
        says(w, SHOW_VALUES_NOT_CONVERTED)
    });
    click_text(&mut win, SHOW_VALUES_NOT_CONVERTED);
    until(&mut win, "the values", |w| {
        w.app.shows_lost_rows() && grid_page(w, &["value"]).is_some()
    });
    let refused = "these rows are not in fitted; go back to its table to work on it";
    assert_eq!(press_on_the_first_cell(&mut win, "shift-r"), refused);
    assert!(win.app.making().is_none());
    assert!(win.app.shows_lost_rows());
    win.commands.clear();
    press_on_the_first_cell(&mut win, "*");
    let copied = win.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(text) => Some(text.as_str()),
        _ => None,
    });
    assert!(
        copied.is_some_and(|text| text.starts_with("column\tvalue")),
        "{copied:?}"
    );

    click_text(&mut win, BACK_TO_TABLE);
    until(&mut win, "the step's table", |w| !w.app.shows_lost_rows());
    // The key does nothing until arc has described the operation.
    let deadline = Instant::now() + PATIENCE;
    while win.app.making().is_none() {
        let said = press_on_the_first_cell(&mut win, "shift-r");
        assert_ne!(said, refused);
        assert!(Instant::now() < deadline, "no form opened: {said}");
    }
}

/// The Reads line of a chart among several opens its table's grid, and Chart
/// then goes back to that chart rather than to all of them.
#[test]
fn chart_returns_to_the_panel_its_reads_line_was_followed_from() {
    // The scenes set where trust and databases are kept, so they come first.
    scenes::scratch();
    let ran = crate::support::agent_protocol::ran_fixture("co2-per-capita");
    trust::Store::current().trust(&ran.dir).expect("trusted");
    let mut win = open(&ran.dir);
    let panel = |w: &Window| w.app.panel_tiles().and_then(|tiles| tiles.selected());
    until(&mut win, "the panels", |w| {
        let panels = w.app.panel_tiles().and_then(|tiles| tiles.panels());
        panels.is_some_and(|p| p.tiles.get(1).is_some_and(|tile| tile.outcome.is_ok()))
    });
    assert!(win.app.open_panel_with_grid(1));
    until(&mut win, "the panel", |w| panel(w) == Some(1));
    // The right rail is folded over a Protocol that opens on its panels.
    assert!(win.app.inspector_sections().is_empty());
    win.choose("toggle-inspector-rail");
    show_section(&mut win, Section::Reads);
    let (_, link) = win.app.inspector_reads_link().expect("the line is a link");
    win.click(link.center());
    win.settle();
    let canvas = win.app.canvas_holds();
    let is_grid = matches!(&canvas, CanvasHolds::View { view, .. } if *view == NodeView::Grid);
    assert!(is_grid, "{canvas:?}");
    assert_eq!(panel(&win), None);
    win.app.open_queue().ask_verb("show-chart");
    until(&mut win, "the panel again", |w| panel(w) == Some(1));
}

/// A step whose file was edited by hand is offered no repair, since keeping
/// one writes the file again.
#[test]
fn a_typed_source_edited_by_hand_is_offered_no_repair() {
    let win = open_csv(&year_of_orders("edited_source"));
    let dir = win.app.open_protocol_dir().expect("the Protocol's folder");
    drop(win);
    let file = dir.join("models/02_silver_orders.sql");
    let sql = std::fs::read_to_string(&file).expect("the step");
    let edited = format!("-- Amounts are in pounds.\n{sql}");
    std::fs::write(&file, &edited).expect("the step writes");
    run_outside(&dir);
    let mut win = Window::open_with_runner(Boot::empty(), Some(scenes::runner()));
    tall(&mut win);
    win.open_path(&dir);
    win.expand_spine();
    until(&mut win, "the count", |w| {
        output(w, "orders").as_deref() == Some("240 rows, 8 values not converted")
    });
    pick(&mut win, "orders");
    until(&mut win, "a repair looked for", |w| {
        w.app.step_loss_reads_started() > 0
    });
    win.settle();
    assert!(says(&win, "8 values not converted"), "{:?}", rail(&win));
    assert!(!says(&win, "Preview reading them in amount"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), edited);
}

/// The amounts with a pound sign are offered as a change of the column's type,
/// previewed as it would read them, and kept in the model with a run.
#[test]
fn amounts_with_a_pound_sign_are_repaired_by_an_edit_of_the_step() {
    let mut win = open_csv(&year_of_orders("pounds"));
    pick(&mut win, "orders");
    let offer = "Preview reading them in amount";
    until(&mut win, "the repair", |w| says(w, offer));
    let dir = win.app.open_protocol_dir().expect("the Protocol's folder");
    let manifest = dir.join("arcform.yaml");
    let text = std::fs::read_to_string(&manifest).expect("the manifest");
    let named = "- name: silver_orders\n";
    assert!(text.contains(named), "{text}");
    let described = format!("{named}  description: Amounts are in pounds.\n");
    std::fs::write(&manifest, text.replace(named, &described)).expect("the manifest writes");
    // The change cannot be kept until its preview is on screen.
    let file = dir.join("models/02_silver_orders.sql");
    let before = std::fs::read_to_string(&file).expect("the step");
    let db = arc::spec::protocol_db_path(&dir).expect("the database");
    let gate = brightfield_engine::ProtocolDbGate::for_db(&db);
    let a_run = gate.begin_run_guard();
    click_text(&mut win, offer);
    assert!(!win.app.shows_lost_rows());
    click_text(&mut win, KEEP_REPAIR);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    drop(a_run);
    until(&mut win, "the preview", |w| w.app.shows_lost_rows());
    assert_eq!(
        grid_page(&win, &["value", "read as"]),
        Some(cells(&[
            &["£106.5", "106.50"],
            &["£112.5", "112.50"],
            &["£118.5", "118.50"]
        ]))
    );
    click_text(&mut win, KEEP_REPAIR);
    until(&mut win, "the step run again", |w| {
        output(w, "orders").as_deref() == Some("240 rows, 5 values not converted")
    });
    let silver = std::fs::read_to_string(&file);
    assert!(silver.expect("the step").contains("DECIMAL(18,2)"));
    let text = std::fs::read_to_string(&manifest).expect("the manifest");
    assert!(
        text.contains("description: Amounts are in pounds."),
        "{text}"
    );
    // Reload types the file afresh, and keeps the choice.
    let runner = scenes::runner();
    let (_, mut protocol) =
        brightfield_shell::data_file::reload_one_table(&dir, &runner).expect("reloads");
    let silver = || {
        let steps = std::fs::read_dir(dir.join("models")).expect("the steps");
        let mut of_orders = steps.flatten().filter(|step| {
            step.file_name()
                .to_string_lossy()
                .ends_with("silver_orders.sql")
        });
        let step = of_orders.next().expect("the step").path();
        std::fs::read_to_string(step).expect("the step reads")
    };
    assert!(silver().contains("DECIMAL(18,2)"));
    let canvas = win.app.canvas_holds();
    assert!(!matches!(canvas, CanvasHolds::Graph), "{canvas:?}");
    // So does adding a second file, which gives the Protocol its model file.
    drop(win);
    // A join to the country table gives it one before that, without the type.
    let types = brightfield_shell::discovery::StandIn;
    let model = brightfield_shell::discovery::sample_pass(&types, &protocol).expect("a model");
    let text = brightfield_ossie::write(&model);
    assert!(!text.contains("finance.currency.amount"));
    brightfield_shell::discovery::write_model_file(&dir, &text).expect("the model writes");
    let people = dir.with_file_name("people.csv");
    std::fs::write(&people, "id,name\n1,Ana\n2,Bo\n").expect("the file writes");
    brightfield_shell::own_files::add_sources_with(
        &mut protocol,
        &[people],
        &[],
        &runner,
        &brightfield_shell::discovery::StandIn,
    )
    .expect("the file is added");
    let model = std::fs::read_to_string(protocol.dir.join("model.ossie.yaml"));
    assert!(model
        .expect("the model")
        .contains("finance.currency.amount"));
    assert!(silver().contains("DECIMAL(18,2)"));
}

/// The repair of `amount`, previewed in `win`.
fn preview_the_repair(win: &mut Window) {
    pick(win, "orders");
    let offer = "Preview reading them in amount";
    until(win, "the repair", |w| says(w, offer));
    click_text(win, offer);
    until(win, "the preview", |w| w.app.shows_lost_rows());
}

/// The files of the Protocol in `dir` a repair writes, as they stand.
fn repaired_files(dir: &Path) -> Vec<(PathBuf, String)> {
    let models = std::fs::read_dir(dir.join("models")).expect("the steps");
    let mut files: Vec<PathBuf> = models.flatten().map(|file| file.path()).collect();
    files.push(dir.join("arcform.yaml"));
    files.push(dir.join("packages/orders/datapackage.json"));
    files.sort();
    let read = |file: PathBuf| {
        let text = std::fs::read_to_string(&file).expect("the file reads");
        (file, text)
    };
    files.into_iter().map(read).collect()
}

/// A repair a later step does not run with is taken back, and the Protocol
/// stands as it did.
#[test]
fn a_repair_a_later_step_fails_with_is_taken_back() {
    let win = open_csv(&year_of_orders("taken-back"));
    let dir = win.app.open_protocol_dir().expect("the Protocol's folder");
    drop(win);
    let picky = "CREATE OR REPLACE TABLE \"picky\" AS\nSELECT CASE WHEN typeof(amount) = \
                 'DECIMAL(18,2)' THEN error('amounts of money') ELSE amount END AS amount \
                 FROM orders\n";
    let mut win = with_steps(&dir, &[("picky", picky)]);
    preview_the_repair(&mut win);
    let before = repaired_files(&dir);
    click_text(&mut win, KEEP_REPAIR);
    assert!(says_part(&win, "amount was not changed"), "{:?}", win.drawn);
    assert_eq!(repaired_files(&dir), before);
    until(&mut win, "the table as it was", |w| {
        output(w, "orders").as_deref() == Some("240 rows, 8 values not converted")
            && output(w, "picky").as_deref() == Some("240 rows")
    });
}

/// A repair is not kept while a run is reading the files it would write, and
/// can be once the run is over.
#[test]
fn a_repair_waits_for_the_run_under_way() {
    let mut win = open_csv(&year_of_orders("waits"));
    let dir = win.app.open_protocol_dir().expect("the Protocol's folder");
    preview_the_repair(&mut win);
    let before = repaired_files(&dir);
    // The run waits for its turn while another holds the folder.
    let turn = brightfield_shell::run_lock::try_take(&dir).expect("no run holds the folder");
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx));
    win.settle();
    assert!(win.app.run_in_progress());
    assert!(says(&win, REPAIR_WAITS), "{:?}", rail(&win));
    click_text(&mut win, KEEP_REPAIR);
    assert!(win.app.run_in_progress());
    assert_eq!(repaired_files(&dir), before);
    drop(turn);
    until(&mut win, "the run to end", |w| !w.app.run_in_progress());
    preview_the_repair(&mut win);
    click_text(&mut win, KEEP_REPAIR);
    until(&mut win, "the step run again", |w| {
        output(w, "orders").as_deref() == Some("240 rows, 5 values not converted")
    });
}

/// A closed drawer's row says what the steps in it lost, and says no more once
/// it is open and each step says its own.
#[test]
fn a_closed_drawer_says_what_the_steps_in_it_lost() {
    let dir = orders_protocol("drawer");
    let manifest = std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest");
    let manifest = manifest.replace(
        "sql: models/kept.sql\n",
        "sql: models/kept.sql\n    group: ingest/report\n    tags: [plumbing]\n",
    )
        + "  - name: report\n    sql: models/report.sql\n    group: ingest/report\n    \
         tags: [plumbing]\n";
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("the manifest writes");
    std::fs::write(
        dir.join("models/report.sql"),
        "CREATE OR REPLACE TABLE report AS SELECT * FROM kept;\n",
    )
    .expect("the step writes");
    run_outside(&dir);
    trust::Store::current().trust(&dir).expect("trusted");
    let mut win = open(&dir);
    let lost = |w: &Window| -> Vec<Option<String>> {
        let drawers = rows(w).into_iter();
        drawers
            .filter(|r| r.role == SpineRole::PlumbingDrawer)
            .map(|r| r.lost)
            .collect()
    };
    until(&mut win, "the drawer's words", |w| {
        lost(w) == [Some("2 rows left out".to_string())]
    });
    win.app.protocol_model_mut().expand_all_folds();
    assert!(lost(&win).iter().all(Option::is_none), "{:?}", lost(&win));
    assert_eq!(output(&win, "kept").as_deref(), Some("4 rows, 2 left out"));
}

/// Over several tables the change is made in the model behind the grid, which
/// is where the types of its columns are kept.
#[test]
fn a_repair_among_several_tables_is_kept_in_the_model() {
    let csv = year_of_orders("several");
    let folder = csv.parent().expect("a folder");
    std::fs::write(folder.join("regions.csv"), "region,manager\n1,Ann\n2,Bo\n").expect("a table");
    let mut win = Window::open_with_runner(Boot::empty(), Some(scenes::runner()));
    tall(&mut win);
    win.open_path(folder);
    win.expand_spine();
    let retype =
        brightfield_shell::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::Retype {
            dataset: "orders".to_string(),
            field: "amount".to_string(),
            finetype: "representation.numeric.decimal_number".to_string(),
        });
    win.app
        .model_pane_mut()
        .expect("the model opens")
        .dispatch(retype);
    let ctx = win.ctx.clone();
    assert!(win.app.open_model_in_grid(
        &ctx,
        &brightfield_render::model_scene::Selection::Dataset("orders".into())
    ));
    show_section(&mut win, Section::Step);
    let offer = "Preview reading them in amount";
    until(&mut win, "the repair", |w| says(w, offer));
    click_text(&mut win, offer);
    until(&mut win, "the preview", |w| w.app.shows_lost_rows());
    // Keeping it writes the steps of both tables, so one edited by hand stops it.
    let dir = win.app.open_protocol_dir().expect("the Protocol's folder");
    let other = dir.join("models/02_silver_regions.sql");
    let written = std::fs::read_to_string(&other).expect("the other table's step");
    let edited = format!("-- Ann looks after two.\n{written}");
    std::fs::write(&other, &edited).expect("the step writes");
    click_text(&mut win, KEEP_REPAIR);
    assert!(says_part(&win, "amount was not changed"), "{:?}", win.drawn);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), edited);
    std::fs::write(&other, &written).expect("the step writes");
    click_text(&mut win, KEEP_REPAIR);
    until(&mut win, "the step run again", |w| {
        w.app.model_pane().is_some_and(|pane| {
            let orders = pane.model.datasets.iter().find(|d| d.name == "orders");
            orders.is_some_and(|d| {
                d.fields.iter().any(|f| {
                    f.name == "amount"
                        && f.meta.finetype.as_deref() == Some("finance.currency.amount")
                })
            })
        })
    });
}

/// The rows asked for in a step's pane open at the first click, though the grid
/// behind the pane is of another table, which is let go on the way.
#[test]
fn rows_asked_for_in_a_step_open_over_another_tables_grid() {
    let csv = year_of_orders("another_table");
    let folder = csv.parent().expect("a folder");
    std::fs::write(folder.join("regions.csv"), "region,manager\n1,Ann\n2,Bo\n").expect("a table");
    let mut win = Window::open_with_runner(Boot::empty(), Some(scenes::runner()));
    win.open_path(folder);
    let pane = win.app.model_pane().expect("the model opens");
    let dir = pane.protocol.dir.clone();
    drop(win);
    let kept = "CREATE OR REPLACE TABLE kept AS SELECT * FROM regions WHERE manager = 'Ann';\n";
    let mut win = with_steps(&dir, &[("kept", kept)]);
    let ctx = win.ctx.clone();
    let orders = brightfield_render::model_scene::Selection::Dataset("orders".into());
    assert!(win.app.open_model_in_grid(&ctx, &orders));
    win.settle();
    win.expand_spine();
    let row = win.app.spine_rows().iter().find(|r| r.matches_step("kept"));
    let mark = row.and_then(|r| r.step_rect).expect("the step's mark");
    win.click(mark.center());
    win.settle();
    let step = "kept".to_string();
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Step { step });
    assert_eq!(win.app.model_grid_table(), Some("orders"));
    show_section(&mut win, Section::Step);
    until(&mut win, "the filter's count", |w| {
        says(w, SHOW_ROWS_LEFT_OUT)
    });
    click_text(&mut win, SHOW_ROWS_LEFT_OUT);
    until(&mut win, "the rows left out", |w| w.app.shows_lost_rows());
    assert_eq!(win.app.model_grid_table(), Some("kept"));
    assert_eq!(grid_page(&win, &["manager"]), Some(cells(&[&["Bo"]])));
}
