//! **Table footer `where` and `order by` controls and top-toolbar Filter rows /
//! Sort rows work whenever a table pane is active at 1440x900**, in both
//! dashboard split view and full-width grid view, without requiring a prior
//! click on a grid cell.

use crate::support::harness::{button, housing};

use brightfield_engine::{RowsAudience, RowsView};
use brightfield_keys::ribbon::Stage;
use brightfield_keys::Availability;
use brightfield_shell::app::GridLayout;
use brightfield_shell::design::Mode;
use brightfield_shell::grid_foot::{FootDrawn, FootField};
use brightfield_shell::operation_ui::{self, Start};
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::ribbon::RibbonPick;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use egui_kittest::Harness;

const VIEWPORT: egui::Vec2 = egui::vec2(1440.0, 900.0);

fn open_housing() -> Harness<'static, MeridianApp> {
    let path = housing();
    let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("housing sample opens");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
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

/// **When the rows footer is absent or `where` is held read-only**, controls
/// reflect their real availability: non-rows layouts disable Filter/Sort rows
/// with a plain reason, and a held recorded `where` is non-interactive while
/// `order by` stays clickable.
#[test]
fn unavailable_footer_and_non_rows_layout_stay_non_interactive() {
    let mut harness = open_housing();

    // In Charts layout the rows table and its footer are not drawn.
    harness.state_mut().set_grid_layout(GridLayout::Charts);
    settle(&mut harness);
    assert!(harness.state().chart_doc().foot_drawn().is_none());
    assert_eq!(
        harness.state().availability_of("filter-rows-at-cursor"),
        Some(Availability::Missing(
            "Filter rows needs a table's rows.".to_owned()
        ))
    );
    assert_eq!(
        harness.state().availability_of("sort-rows-at-cursor"),
        Some(Availability::Missing(
            "Sort rows needs a table's rows.".to_owned()
        ))
    );

    // Returning to Rows re-enables both toolbar commands immediately.
    harness.state_mut().set_grid_layout(GridLayout::Rows);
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
            "where is already recorded as filtered_by_house_age; record or empty order by to change it".to_owned()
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
