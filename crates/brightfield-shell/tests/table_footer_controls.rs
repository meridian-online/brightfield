//! **Table footer `where` and `order by` controls and top-toolbar Filter rows /
//! Sort rows work whenever a table pane is active at 1440x900**, in both
//! dashboard split view and full-width grid view, without requiring a prior
//! click on a grid cell.

use crate::support::harness::{button, housing, runner};

use brightfield_engine::{RowsAudience, RowsView};
use brightfield_keys::ribbon::Stage;
use brightfield_keys::Availability;
use brightfield_shell::design::Mode;
use brightfield_shell::grid_foot::{FootDrawn, FootField};
use brightfield_shell::operation_ui::{self, Start};
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::ribbon::RibbonPick;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;
use egui_kittest::Harness;

const VIEWPORT: egui::Vec2 = egui::vec2(1440.0, 900.0);

fn open_housing() -> Harness<'static, MeridianApp> {
    open_file(&housing(), Mode::Light)
}

/// A 14-column airports-style CSV written into a fresh temporary folder, in
/// the shape of the first-hour exploration the footer must serve. The folder
/// is removed when the returned guard drops.
fn airports_csv() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("airports.csv");
    let mut csv = String::from(
        "id,ident,type,name,latitude_deg,longitude_deg,elevation_ft,continent,iso_country,iso_region,municipality,scheduled_service,gps_code,home_link\n",
    );
    for i in 0..240 {
        csv.push_str(&format!(
            "{i},A{i:03},small_airport,Airport {i},{}.5,{}.25,{},NA,US,US-CA,Town {i},no,K{i:03},https://example.org/{i}\n",
            i % 80,
            i % 170,
            i * 7 % 3000
        ));
    }
    std::fs::write(&path, csv).expect("write csv");
    (dir, path)
}

fn open_file(path: &std::path::Path, mode: Mode) -> Harness<'static, MeridianApp> {
    let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("sample opens");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), mode);
    let mut harness = Harness::builder()
        .with_size(VIEWPORT)
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    settle(&mut harness);
    if harness.state().ribbon().collapsed {
        harness.state().open_queue().ask_verb("toggle-ribbon");
        settle(&mut harness);
    }
    harness
}

fn settle(harness: &mut Harness<'_, MeridianApp>) {
    for _ in 0..4 {
        harness.step();
    }
}

fn click_at(harness: &mut Harness<'_, MeridianApp>, pos: egui::Pos2) {
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.push(button(pos, true));
    harness.step();
    harness.input_mut().events.push(button(pos, false));
    settle(harness);
}

fn press_key(harness: &mut Harness<'_, MeridianApp>, key: egui::Key, modifiers: egui::Modifiers) {
    harness.input_mut().modifiers = modifiers;
    harness.input_mut().events.push(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    });
    harness.step();
    harness.input_mut().modifiers = egui::Modifiers::NONE;
    settle(harness);
}

fn type_and_enter(harness: &mut Harness<'_, MeridianApp>, text: &str) {
    harness
        .input_mut()
        .events
        .push(egui::Event::Text(text.to_owned()));
    harness.step();
    press_key(harness, egui::Key::Enter, egui::Modifiers::NONE);
}

fn foot_drawn(harness: &Harness<'_, MeridianApp>) -> FootDrawn {
    harness
        .state()
        .chart_doc()
        .foot_drawn()
        .expect("the table footer drew")
        .clone()
}

fn ribbon_command_rect(harness: &Harness<'_, MeridianApp>, longname: &str) -> egui::Rect {
    harness
        .state()
        .ribbon_command_rects()
        .iter()
        .find(|(name, _)| *name == longname)
        .map(|(_, rect)| *rect)
        .unwrap_or_else(|| {
            panic!(
                "ribbon did not draw {longname:?}; drew {:?}",
                harness
                    .state()
                    .ribbon_command_rects()
                    .iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
            )
        })
}

fn ribbon_tab_rect(harness: &Harness<'_, MeridianApp>, pick: RibbonPick) -> egui::Rect {
    harness
        .state()
        .ribbon_tab_rects()
        .iter()
        .find(|(p, _)| *p == pick)
        .map(|(_, rect)| *rect)
        .unwrap_or_else(|| panic!("ribbon did not draw tab {pick:?}"))
}

fn assert_toolbar_filter_and_sort_enabled(harness: &Harness<'_, MeridianApp>) {
    let app = harness.state();
    for (verb, label) in [
        ("filter-rows-at-cursor", "Filter rows"),
        ("sort-rows-at-cursor", "Sort rows"),
    ] {
        assert_eq!(
            app.availability_of(verb),
            Some(Availability::Available),
            "{verb} should be available whenever a table pane is active"
        );
        let rect = ribbon_command_rect(harness, verb);
        assert!(
            app.named_controls()
                .iter()
                .any(|c| c.name == label && c.rect == rect),
            "{label} ({verb}) should be registered as an enabled toolbar control at {rect:?}"
        );
    }
}

fn engine_row_count(harness: &mut Harness<'_, MeridianApp>, condition: &str) -> u64 {
    let doc = harness.state_mut().chart_doc_mut();
    let mark = doc.live_dashboard().map_or(0, LiveDashboard::rows_mark);
    let session = doc.live_coordinator().expect("live session").session();
    session
        .step_rows_count_where(mark, RowsAudience::Reader, condition)
        .expect("engine counts filtered rows")
}

fn first_row_house_age(harness: &mut Harness<'_, MeridianApp>) -> String {
    let doc = harness.state_mut().chart_doc_mut();
    let mark = doc.live_dashboard().map_or(0, LiveDashboard::rows_mark);
    let view = doc.grid_view().clone();
    let session = doc.live_coordinator().expect("live session").session();
    let literal = session
        .cell_literal(mark, RowsAudience::Reader, &view, 0, "house_age")
        .expect("row 0 house_age reads");
    format!("{literal:?}")
}

/// **In dashboard split view at 1440x900 with no cell clicked yet**, toolbar
/// Filter rows / Sort rows are enabled and clicking `order by`, beside it,
/// `where`, or the toolbar buttons opens a focused input that applies on Enter.
#[test]
fn split_view_footer_and_toolbar_filter_and_sort_work_without_prior_cell_click() {
    let mut harness = open_housing();
    // Switch from the calm Grid opening to the dashboard split view so the
    // chart and rows sit side by side with no cell clicked yet.
    harness.state().open_queue().ask_verb("show-chart");
    harness.state().open_queue().ask_verb("split-canvas");
    settle(&mut harness);
    assert!(
        harness.state().split_partner().is_some(),
        "dashboard split view should be open"
    );
    assert!(
        harness.state().chart_doc().grid_cursor.is_none(),
        "starts with no grid cell clicked"
    );
    assert_toolbar_filter_and_sort_enabled(&harness);

    // Clicking the `order by` word directly opens and focuses the sort input.
    let foot = foot_drawn(&harness);
    assert!(foot.where_interactive && foot.order_interactive);
    assert!(foot.order_word_rect.is_positive());
    click_at(&mut harness, foot.order_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, "")),
        "clicking 'order by' must open the order by input"
    );
    assert!(
        harness.state().chart_doc().grid_foot().holds_keys(),
        "order by input must hold keyboard focus after clicking 'order by'"
    );

    type_and_enter(&mut harness, "house_age desc");
    assert_eq!(harness.state().chart_doc().foot_asking(), None);
    assert_eq!(
        harness.state().chart_doc().grid_view().order.as_deref(),
        Some("house_age desc")
    );
    let foot = foot_drawn(&harness);
    assert!(foot.order_dot);
    assert_eq!(foot.order_text, "house_age desc");
    assert!(
        first_row_house_age(&mut harness).contains("52"),
        "sorting house_age desc must put the maximum value (52) in row 0, got {}",
        first_row_house_age(&mut harness)
    );

    // Clicking immediately beside `order by` (in the gap right after the word)
    // opens and focuses `order by` again.
    let beside_order = egui::pos2(foot.order_word_rect.right() + 2.0, foot.rect.center().y);
    click_at(&mut harness, beside_order);
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, "house_age desc"))
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());

    // Clicking the `where` word while `order by` is open switches focus to
    // `where` and accepts a filter expression on Enter.
    click_at(&mut harness, foot.where_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::Where, "")),
        "clicking 'where' must open the where input"
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());

    type_and_enter(&mut harness, "house_age > 30");
    assert_eq!(harness.state().chart_doc().foot_asking(), None);
    assert_eq!(
        harness.state().chart_doc().grid_view().condition.as_deref(),
        Some("house_age > 30")
    );
    let expected_rows = engine_row_count(&mut harness, "house_age > 30");
    assert!(expected_rows > 0 && expected_rows < 240);
    assert_eq!(
        harness
            .state()
            .chart_doc()
            .grid_drawn()
            .expect("grid drew")
            .rows,
        expected_rows
    );
    assert!(foot_drawn(&harness).where_dot);

    // Toolbar Sort rows and Filter rows also open and focus their footer
    // fields directly even with `grid_cursor == None`.
    assert!(harness.state().chart_doc().grid_cursor.is_none());
    let sort_btn = ribbon_command_rect(&harness, "sort-rows-at-cursor");
    click_at(&mut harness, sort_btn.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, "house_age desc"))
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
    press_key(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(harness.state().chart_doc().foot_asking(), None);

    let filter_btn = ribbon_command_rect(&harness, "filter-rows-at-cursor");
    click_at(&mut harness, filter_btn.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::Where, "house_age > 30"))
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
    press_key(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
}

/// **In full-width grid view at 1440x900 with no cell clicked yet**, toolbar
/// Filter rows / Sort rows enable on both the Shape and Grid tabs, and
/// clicking `order by`, `where`, or the toolbar buttons works end-to-end.
#[test]
fn full_grid_view_footer_and_toolbar_filter_and_sort_work_without_prior_cell_click() {
    let mut harness = open_housing();
    // Switch to full-width Grid view (`cmd-alt-g`) without clicking any cell.
    press_key(
        &mut harness,
        egui::Key::G,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    );
    assert!(
        harness.state().chart_doc().grid_cursor.is_none(),
        "full-grid view starts with no grid cell clicked"
    );
    assert_toolbar_filter_and_sort_enabled(&harness);

    // Also verify the contextual Grid tab lists both commands enabled.
    let context_tab = ribbon_tab_rect(&harness, RibbonPick::Context);
    click_at(&mut harness, context_tab.center());
    assert_toolbar_filter_and_sort_enabled(&harness);

    // Click `order by` word directly, type an order, and apply on Enter.
    let foot = foot_drawn(&harness);
    assert!(foot.order_word_rect.is_positive());
    click_at(&mut harness, foot.order_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, ""))
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
    type_and_enter(&mut harness, "house_age desc");
    assert_eq!(
        harness.state().chart_doc().grid_view().order.as_deref(),
        Some("house_age desc")
    );
    assert!(first_row_house_age(&mut harness).contains("52"));

    // Click `where` word directly, type a condition, and apply on Enter.
    let foot = foot_drawn(&harness);
    click_at(&mut harness, foot.where_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::Where, ""))
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
    type_and_enter(&mut harness, "house_age > 30");
    let expected_rows = engine_row_count(&mut harness, "house_age > 30");
    assert_eq!(
        harness
            .state()
            .chart_doc()
            .grid_drawn()
            .expect("grid drew")
            .rows,
        expected_rows
    );

    // Switch back to Shape tab and verify clicking toolbar Sort rows / Filter
    // rows opens and focuses the footer inputs with no cell selected.
    let shape_tab = ribbon_tab_rect(&harness, RibbonPick::Stage(Stage::Shape));
    click_at(&mut harness, shape_tab.center());
    assert_toolbar_filter_and_sort_enabled(&harness);

    let sort_btn = ribbon_command_rect(&harness, "sort-rows-at-cursor");
    click_at(&mut harness, sort_btn.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, "house_age desc"))
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
    press_key(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);

    let filter_btn = ribbon_command_rect(&harness, "filter-rows-at-cursor");
    click_at(&mut harness, filter_btn.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::Where, "house_age > 30"))
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
}

/// **When `where` is held read-only**, controls reflect their real
/// availability: a held recorded `where` is non-interactive while `order by`
/// stays clickable.
#[test]
fn a_held_where_stays_non_interactive_while_order_by_stays_clickable() {
    let mut harness = open_housing();
    settle(&mut harness);
    assert_toolbar_filter_and_sort_enabled(&harness);

    // Holding a recorded `where` alongside a pending `order by` makes `where`
    // non-interactive while `order by` stays interactive.
    harness
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(RowsView {
            condition: Some("house_age > 30".to_owned()),
            order: Some("house_age desc".to_owned()),
        });
    harness
        .state_mut()
        .chart_doc_mut()
        .mark_grid_condition_recorded("filtered_by_house_age".to_owned());
    settle(&mut harness);

    let foot = foot_drawn(&harness);
    assert!(
        !foot.where_interactive,
        "a held recorded where must not be interactive"
    );
    assert!(
        foot.order_interactive,
        "order by must remain interactive while where is held recorded"
    );
    assert_eq!(
        harness.state().availability_of("filter-rows-at-cursor"),
        Some(Availability::Missing(
            "This filter is already saved as filtered_by_house_age. Save or clear the sort before \
             changing it."
                .to_owned()
        )),
        "Filter rows must be greyed with the held-condition reason while where is held read-only"
    );
    assert_eq!(
        harness.state().availability_of("sort-rows-at-cursor"),
        Some(Availability::Available),
        "Sort rows must remain available while where is held read-only"
    );
    click_at(&mut harness, foot.where_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        None,
        "clicking non-interactive held where must not open it"
    );
    click_at(&mut harness, foot.order_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, "house_age desc")),
        "clicking order by must still open while where is held recorded"
    );
}

/// **Starting Sort rows on a named column with no grid cursor** pre-fills
/// `order by` with that column spelled as SQL and sets `asked_column()`, while
/// starting on an absent column refuses with the missing-column notice and
/// leaves the foot row closed.
#[test]
fn column_targeted_foot_operation_without_cursor_prefills_or_refuses_missing_column() {
    let mut harness = open_housing();
    assert!(harness.state().chart_doc().grid_cursor.is_none());

    let sort_spec = operation_ui::by_verb("sort-rows-at-cursor").expect("sort-rows is built");
    let ctx = harness.ctx.clone();
    assert!(
        harness.state_mut().start_operation_spec(
            &ctx,
            sort_spec,
            Start::FootField(FootField::OrderBy),
            Some("median_income"),
        ),
        "starting Sort rows on a shown column without a cursor should succeed"
    );
    settle(&mut harness);
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, "median_income"))
    );
    assert_eq!(
        harness.state().chart_doc().grid_foot().asked_column(),
        Some("median_income")
    );
    press_key(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(harness.state().chart_doc().foot_asking(), None);

    // Starting on a column absent from the grid refuses with the not-shown
    // sentence even when `grid_cursor` is `None`.
    assert!(harness.state().chart_doc().grid_cursor.is_none());
    let started = harness.state_mut().start_operation_spec(
        &ctx,
        sort_spec,
        Start::FootField(FootField::OrderBy),
        Some("no_such_column"),
    );
    assert!(!started, "absent column must not start Sort rows");
    assert_eq!(harness.state().chart_doc().foot_asking(), None);
    let said = harness
        .state()
        .operation_said()
        .expect("refusal sentence must be recorded");
    assert!(
        said.contains("no_such_column"),
        "refusal sentence must name the missing column, got {said:?}"
    );
}

fn collect_clipped_text(
    shape: &egui::Shape,
    clip: egui::Rect,
    out: &mut Vec<(egui::Rect, egui::Rect, String)>,
) {
    match shape {
        egui::Shape::Text(text) => {
            let rect = text.visual_bounding_rect();
            out.push((rect, clip, text.galley.text().to_owned()));
        }
        egui::Shape::Vec(shapes) => {
            for s in shapes {
                collect_clipped_text(s, clip, out);
            }
        }
        _ => {}
    }
}

/// **Clicking `Sort rows` in the ribbon with a cell selected** lets the reader
/// type a new sort expression (`altitude desc` + Return) immediately without
/// manually selecting all first, gives the `order by` input adequate room, and
/// renders the Inspector's operation help without raw backticks or mid-sentence
/// clipping.
#[test]
fn sort_rows_from_ribbon_accepts_immediate_typing_and_renders_clean_inspector_help() {
    let dir = std::env::temp_dir().join(format!("bf-sort-rows-repro-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir creates");
    let csv_path = dir.join("peaks.csv");
    std::fs::write(
        &csv_path,
        "name,altitude,latitude,longitude,region\n\
         Kosciuszko,2228,-36.4559,148.2636,NSW\n\
         Townsend,2209,-36.4214,148.2597,NSW\n\
         Bogong,1986,-36.7325,147.3056,VIC\n\
         Ossa,1617,-41.8708,146.0333,TAS\n\
         Everest,8849,27.9881,86.9250,NP\n",
    )
    .expect("csv writes");

    let boot = Boot::data_file(csv_path.to_str().expect("utf-8 path")).expect("csv opens");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
        .running_with(Some(runner()));
    let mut harness = Harness::builder()
        .with_size(VIEWPORT)
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
    settle(&mut harness);
    if harness.state().ribbon().collapsed {
        harness.state().open_queue().ask_verb("toggle-ribbon");
        settle(&mut harness);
    }
    // Open dashboard split view as well so the grid pane is narrower (1440x900
    // split view where the footer is tightest).
    harness.state().open_queue().ask_verb("show-chart");
    harness.state().open_queue().ask_verb("split-canvas");
    settle(&mut harness);
    assert!(harness.state().split_partner().is_some());

    // Click `order by` while empty then press Escape first so egui's persistent
    // TextEditState holds a stale cursor at index 0 - the exact precondition
    // that used to leave the caret before pre-filled `"name"` on Sort rows.
    let initial_foot = foot_drawn(&harness);
    click_at(&mut harness, initial_foot.order_word_rect.center());
    press_key(&mut harness, egui::Key::Escape, egui::Modifiers::NONE);

    // Click row 0, col 0 (`name`, a DuckDB keyword that quotes as `"name"`).
    let drawn = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("grid drew")
        .clone();
    let (_, head, head_clip) = drawn
        .header_cells
        .iter()
        .find(|(c, ..)| *c == 0)
        .expect("col 0 header");
    let (_, row_rect, row_clip) = drawn
        .row_cells
        .iter()
        .find(|(r, ..)| *r == 0)
        .expect("row 0");
    let cell0 = egui::pos2(
        head.intersect(*head_clip).center().x,
        row_rect.intersect(*row_clip).center().y,
    );
    click_at(&mut harness, cell0);
    assert!(harness.state().chart_doc().grid_cursor.is_some());

    // Click `Sort rows` in the top ribbon.
    let sort_btn = ribbon_command_rect(&harness, "sort-rows-at-cursor");
    click_at(&mut harness, sort_btn.center());

    // Wait for arc's description of `sort-rows` to land in the Inspector.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        harness.step();
        let ready = matches!(
            harness.state().chart_doc().described(),
            brightfield_shell::operation_panel::Described::Ready(_)
        );
        if ready || std::time::Instant::now() > deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    settle(&mut harness);

    let foot = foot_drawn(&harness);
    let input_width = (foot.order_rect.right() - foot.order_word_rect.right()).max(0.0);
    let cursor = egui::TextEdit::load_state(&harness.ctx, FootField::OrderBy.id())
        .and_then(|s| s.cursor.char_range())
        .expect("order by editor holds a cursor range");
    let (sel_a, sel_b) = (cursor.primary.index.0, cursor.secondary.index.0);
    assert_eq!(
        (sel_a.min(sel_b), sel_a.max(sel_b)),
        (0, "\"name\"".chars().count()),
        "pre-filled `\"name\"` must be selected whole rather than leaving a caret at 0"
    );

    // Inspect the clipped shapes drawn in the Inspector rail.
    let inspector_rect = harness
        .state()
        .region_rect(INSPECTOR_RAIL)
        .expect("inspector rail drew");
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, VIEWPORT)),
        ..Default::default()
    };
    let ctx = harness.ctx.clone();
    let out = ctx.run_ui(raw, |ui| harness.state_mut().draw(ui));
    let mut rail_texts = Vec::new();
    for clipped in &out.shapes {
        if clipped.clip_rect.intersects(inspector_rect) {
            collect_clipped_text(&clipped.shape, clipped.clip_rect, &mut rail_texts);
        }
    }
    let rail_texts: Vec<_> = rail_texts
        .into_iter()
        .filter(|(rect, _, _)| inspector_rect.intersects(*rect))
        .collect();

    // 1. Adequate input width for typing a sort expression (not a 50 px sliver).
    assert!(
        input_width >= 150.0,
        "order by input is too cramped ({input_width:.1} px); order_rect={:?}, order_word_rect={:?}",
        foot.order_rect,
        foot.order_word_rect
    );

    // 2. Inspector Operation help renders without raw markdown backticks and
    //    without vertical mid-sentence clipping.
    assert!(
        rail_texts.iter().any(|(_, _, t)| t.contains("ORDER BY")),
        "Inspector should show Sort rows description mentioning ORDER BY: {rail_texts:?}"
    );
    let mut saw_directions_sentence = false;
    for (rect, clip, text) in &rail_texts {
        assert!(
            !text.contains('`'),
            "Inspector Operation help must not render raw markdown backticks: {text:?}"
        );
        if text.contains("directions listed") {
            saw_directions_sentence = true;
            assert!(
                text.contains("word, not a limit."),
                "order_by description text incomplete: {text:?}"
            );
            assert!(
                rect.bottom() <= clip.bottom() + 1.0,
                "order_by description is vertically clipped ({rect:?} vs {clip:?}): {text:?}"
            );
        }
    }
    assert!(
        saw_directions_sentence,
        "Inspector should render the full order_by help prose: {rail_texts:?}"
    );
    assert!(
        rail_texts
            .iter()
            .any(|(rect, clip, t)| t == "descending" && rect.bottom() <= clip.bottom() + 1.0),
        "Inspector should show offered directions unclipped below the order_by help"
    );

    // 3. Immediately type `altitude desc` + Return without manually selecting all.
    type_and_enter(&mut harness, "altitude desc");
    assert_eq!(
        harness.state().chart_doc().grid_foot().said(),
        None,
        "typing `altitude desc` + Return must not produce a SQL parser error"
    );
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        None,
        "Enter should apply the sort and close the foot field"
    );
    assert_eq!(
        harness.state().chart_doc().grid_view().order.as_deref(),
        Some("altitude desc")
    );
    let first_name = {
        let doc = harness.state_mut().chart_doc_mut();
        let mark = doc.live_dashboard().map_or(0, LiveDashboard::rows_mark);
        let view = doc.grid_view().clone();
        let session = doc.live_coordinator().expect("live session").session();
        format!(
            "{:?}",
            session
                .cell_literal(mark, RowsAudience::Reader, &view, 0, "name")
                .expect("row 0 name reads")
        )
    };
    assert!(
        first_name.contains("Everest"),
        "sorting altitude desc should place Everest (8849) in row 0, got {first_name}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// **On a 14-column CSV in dark mode and dashboard split view**, clicking the
/// `order by` word and the `where` word directly, with no toolbar button,
/// focuses a working sort and filter input.
#[test]
fn wide_csv_split_view_direct_footer_label_clicks_focus_inputs() {
    let (_dir, csv) = airports_csv();
    let mut harness = open_file(&csv, Mode::Dark);
    harness.state().open_queue().ask_verb("show-chart");
    harness.state().open_queue().ask_verb("split-canvas");
    settle(&mut harness);
    assert!(harness.state().split_partner().is_some());

    let foot = foot_drawn(&harness);
    assert!(foot.where_interactive && foot.order_interactive);
    click_at(&mut harness, foot.order_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::OrderBy, "")),
        "clicking the order by label must open the sort input"
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
    type_and_enter(&mut harness, "elevation_ft desc");
    assert_eq!(
        harness.state().chart_doc().grid_view().order.as_deref(),
        Some("elevation_ft desc")
    );

    let foot = foot_drawn(&harness);
    click_at(&mut harness, foot.where_word_rect.center());
    assert_eq!(
        harness.state().chart_doc().foot_asking(),
        Some((FootField::Where, "")),
        "clicking the where label must open the filter input"
    );
    assert!(harness.state().chart_doc().grid_foot().holds_keys());
    type_and_enter(&mut harness, "elevation_ft > 1000");
    assert_eq!(
        harness.state().chart_doc().grid_view().condition.as_deref(),
        Some("elevation_ft > 1000")
    );
}
