//! Window end-to-end tests for spec-declared `input: menu` and `input: slider`
//! widgets drawn on the chart page.

use crate::support::harness::screen;
use brightfield_engine::RecordBatch;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::ast::SpecValue;

fn open_window(yaml: &str) -> MeridianApp {
    let mut live = LiveDashboard::load_str(yaml, None).expect("spec loads live");
    let composed = live.present().expect("first paint");
    let mut boot = Boot::charts(composed);
    boot.live = Some(live);
    MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
}

fn frame(app: &mut MeridianApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(screen()),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.draw(ui));
}

fn click(app: &mut MeridianApp, ctx: &egui::Context, pos: egui::Pos2) {
    frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
    frame(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
    );
    frame(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
    );
    frame(app, ctx, Vec::new());
}

fn mark_rows(app: &mut MeridianApp, mark: usize) -> usize {
    app.chart_doc_mut()
        .live_coordinator()
        .expect("live")
        .chart_rows(mark)
        .expect("mark rows")
        .iter()
        .map(RecordBatch::num_rows)
        .sum()
}

/// A data-derived `input: menu` renders on the page with an All entry,
/// publishes a selection clause when a value is chosen, narrows a bound plot,
/// and clears back to all rows when All is chosen.
#[test]
fn page_menu_draws_filters_a_bound_plot_and_clears_on_all() {
    const SPEC: &str = r#"
params:
  cat: { select: intersect }
data:
  t:
    - { sport: aquatics, x: 1, y: 10 }
    - { sport: aquatics, x: 2, y: 20 }
    - { sport: archery, x: 3, y: 30 }
vconcat:
  - input: menu
    label: Sport
    as: $cat
    from: t
    column: sport
  - plot:
      - mark: dot
        data: { from: t, filterBy: $cat }
        x: x
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    // Drawn on the page with real area.
    let menu_key = "root/vconcat[0]/input[menu]";
    let rect = app
        .chart_doc()
        .page_inputs
        .rect_for(menu_key)
        .expect("menu drew on the page");
    assert!(rect.width() > 20.0 && rect.height() > 8.0, "{rect:?}");
    assert_eq!(mark_rows(&mut app, 0), 3, "unfiltered at All");

    // Verify options include All + both distinct sports.
    let labels: Vec<String> = app
        .chart_doc()
        .page_inputs
        .menus
        .values()
        .next()
        .expect("menu model")
        .options
        .iter()
        .map(|o| o.label.clone())
        .collect();
    assert_eq!(labels, vec!["All", "aquatics", "archery"]);

    // Click the menu to open its popup, then click the rendered "aquatics"
    // option through the window harness.
    let menu_path = "root/vconcat[0]";
    click(&mut app, &ctx, rect.center());
    let aquatics_rect = app
        .chart_doc()
        .page_inputs
        .menu_option_rects
        .get(menu_path)
        .and_then(|opts| {
            opts.iter()
                .find(|(label, _)| label == "aquatics")
                .map(|(_, r)| *r)
        })
        .expect("ComboBox popup opened and rendered 'aquatics'");
    click(&mut app, &ctx, aquatics_rect.center());

    assert_eq!(mark_rows(&mut app, 0), 2, "plot narrowed to aquatics");
    let held = app
        .chart_doc()
        .live_dashboard()
        .unwrap()
        .session()
        .current_selections()
        .get("cat")
        .expect("clause published on $cat");
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].1.to_string(), "\"sport\" = 'aquatics'");

    // Reopen the popup and click the rendered "All" option -> clears clause
    // and restores all 3 rows.
    let rect_after = app
        .chart_doc()
        .page_inputs
        .rect_for(menu_key)
        .expect("menu rect after pick");
    click(&mut app, &ctx, rect_after.center());
    let all_rect = app
        .chart_doc()
        .page_inputs
        .menu_option_rects
        .get(menu_path)
        .and_then(|opts| {
            opts.iter()
                .find(|(label, _)| label == "All")
                .map(|(_, r)| *r)
        })
        .expect("ComboBox popup reopened and rendered 'All'");
    click(&mut app, &ctx, all_rect.center());
    assert_eq!(mark_rows(&mut app, 0), 3, "plot restored on All");
}

/// A menu with `filterBy:` refreshes its option list when an upstream menu
/// narrows that selection, and a menu with `listMatch: any` filters list
/// columns and clears when the empty choice is picked.
#[test]
fn menu_honours_filter_by_and_list_match_in_live_window() {
    const SPEC: &str = r#"
params:
  f: { select: crossfilter }
  tag_sel: { select: intersect }
data:
  t:
    query: |
      SELECT 'Dream' AS team, 'Rhyne' AS player, ['guard', 'shooter'] AS tags, 1 AS x, 1 AS y
      UNION ALL
      SELECT 'Aces', 'Aja', ['forward'], 2, 2
      UNION ALL
      SELECT 'Aces', 'Kelsey', ['guard'], 3, 3
vconcat:
  - hconcat:
      - input: menu
        label: Team
        from: t
        column: team
        as: $f
      - input: menu
        label: Player
        from: t
        column: player
        filterBy: $f
        as: $f
      - input: menu
        label: Tag
        from: t
        column: tags
        listMatch: any
        as: $tag_sel
  - plot:
      - mark: dot
        data: { from: t, filterBy: $tag_sel }
        x: x
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    // Initially Player lists All + 3 players.
    let player_labels = |app: &MeridianApp| -> Vec<String> {
        app.chart_doc()
            .page_inputs
            .menus
            .get("root/vconcat[0]/hconcat[1]")
            .expect("player menu")
            .options
            .iter()
            .map(|o| o.label.clone())
            .collect()
    };
    assert_eq!(player_labels(&app), vec!["All", "Aja", "Kelsey", "Rhyne"]);

    // Choose Aces in Team -> Player menu refreshes to All + Aja + Kelsey.
    let choose_aces = app
        .chart_doc_mut()
        .page_inputs
        .menus
        .get_mut("root/vconcat[0]/hconcat[0]")
        .unwrap()
        .choose_value(&SpecValue::String("Aces".to_string()))
        .expect("choose Aces");
    assert!(app.chart_doc_mut().apply_input_action(choose_aces));
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(player_labels(&app), vec!["All", "Aja", "Kelsey"]);

    // Tag menu unnested the list column: All, forward, guard, shooter.
    let tag_labels: Vec<String> = app
        .chart_doc()
        .page_inputs
        .menus
        .get("root/vconcat[0]/hconcat[2]")
        .expect("tag menu")
        .options
        .iter()
        .map(|o| o.label.clone())
        .collect();
    assert_eq!(tag_labels, vec!["All", "forward", "guard", "shooter"]);

    // Choose "guard" -> 2 rows match.
    let choose_guard = app
        .chart_doc_mut()
        .page_inputs
        .menus
        .get_mut("root/vconcat[0]/hconcat[2]")
        .unwrap()
        .choose_value(&SpecValue::String("guard".to_string()))
        .expect("choose guard");
    assert!(app.chart_doc_mut().apply_input_action(choose_guard));
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 2, "two rows carry 'guard' in tags");

    // Choose All -> clears clause, restores all 3 rows.
    let clear_tag = app
        .chart_doc_mut()
        .page_inputs
        .menus
        .get_mut("root/vconcat[0]/hconcat[2]")
        .unwrap()
        .choose(0)
        .expect("clear tag");
    assert!(app.chart_doc_mut().apply_input_action(clear_tag));
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 3, "all three rows back on All");
}

/// A menu declaring an initial `value:` opens with its selection clause active
/// (matching `sorted-bars.yaml`).
#[test]
fn menu_initial_value_filters_on_open() {
    const SPEC: &str = r#"
data:
  t:
    - { sport: aquatics, x: 1, y: 10 }
    - { sport: archery, x: 2, y: 20 }
    - { sport: archery, x: 3, y: 30 }
vconcat:
  - input: menu
    label: Sport
    as: $query
    from: t
    column: sport
    value: aquatics
  - plot:
      - mark: dot
        data: { from: t, filterBy: $query }
        x: x
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 1, "opened filtered to aquatics");
}

/// A `select: interval` slider without literal `min`/`max` derives its range
/// and 1/500th step from DuckDB, draws on the page, and drags cleanly.
#[test]
fn page_slider_derives_range_and_drags_on_the_page() {
    const SPEC: &str = r#"
params:
  q: { select: single }
data:
  t:
    query: "SELECT (i + 1) * 10 AS batch, i AS y FROM range(10) AS r(i)"
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: batch
    label: Max Batch
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: batch
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let slider_key = "root/vconcat[0]/input[slider]";
    let rect = app
        .chart_doc()
        .page_inputs
        .rect_for(slider_key)
        .expect("slider drew on the page");
    assert!(rect.width() > 20.0 && rect.height() > 4.0, "{rect:?}");

    let model = app
        .chart_doc()
        .page_inputs
        .sliders
        .get("root/vconcat[0]")
        .expect("slider model");
    assert_eq!(model.min, 10.0);
    assert_eq!(model.max, 100.0);
    assert!((model.step.expect("default step") - 90.0 / 500.0).abs() < 1e-9);
    assert_eq!(mark_rows(&mut app, 0), 10, "all 10 rows at max");

    // Drag the slider track on the page toward the left (~15% of the widget).
    let y = rect.center().y;
    let start = egui::pos2(rect.left() + rect.width() * 0.45, y);
    let end = egui::pos2(rect.left() + rect.width() * 0.12, y);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
    );
    for step in 1..=4 {
        let t = step as f32 / 4.0;
        let x = start.x + (end.x - start.x) * t;
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(egui::pos2(x, y))],
        );
    }
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
    );
    for _ in 0..4 {
        frame(&mut app, &ctx, Vec::new());
    }

    assert!(
        mark_rows(&mut app, 0) < 10,
        "dragging page slider narrowed the plot"
    );
}

/// A `select: point` slider is accepted without parse errors and publishes an
/// equality predicate over the bound column.
#[test]
fn page_slider_select_point_publishes_point_clause() {
    const SPEC: &str = r#"
params:
  p: { select: single }
data:
  t:
    - { k: 1, y: 10 }
    - { k: 2, y: 20 }
    - { k: 3, y: 30 }
vconcat:
  - input: slider
    select: point
    as: $p
    from: t
    column: k
    step: 1
    value: 2
    label: Pick K
  - plot:
      - mark: dot
        data: { from: t, filterBy: $p }
        x: k
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    assert_eq!(
        mark_rows(&mut app, 0),
        1,
        "select: point slider at value 2 keeps exactly 1 row"
    );
}

/// Regression: a scalar-param slider declaring static `value:` in YAML keeps
/// its updated value in `Composed::params` rather than snapping back to the
/// static boot value on re-compose.
#[test]
fn param_slider_with_static_value_keeps_updated_param_value() {
    const SPEC: &str = r#"
params:
  threshold: 5
data:
  t:
    - { x: 1, y: 1 }
    - { x: 10, y: 10 }
vconcat:
  - input: slider
    as: $threshold
    min: 0
    max: 10
    value: 5
    label: Threshold
  - plot:
      - mark: dot
        data: { from: t }
        x: x
        y: y
    width: 400
    height: 200
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    assert!(app.chart_doc_mut().set_param("threshold", 8.0));
    frame(&mut app, &ctx, Vec::new());
    let param = app
        .chart_doc()
        .composed
        .params
        .iter()
        .find(|p| p.name == "threshold")
        .expect("param control");
    assert_eq!(
        param.value, 8.0,
        "Composed::params must reflect the live param value, not static value:"
    );
}

/// Regression: an initial menu `value:` registers in `active_selections` so
/// `selection_active()` reports it and `clear_selection()` retracts it.
#[test]
fn menu_initial_value_is_clearable_via_clear_selection() {
    const SPEC: &str = r#"
data:
  t:
    - { sport: aquatics, x: 1, y: 10 }
    - { sport: archery, x: 2, y: 20 }
    - { sport: archery, x: 3, y: 30 }
vconcat:
  - input: menu
    label: Sport
    as: $query
    from: t
    column: sport
    value: aquatics
  - plot:
      - mark: dot
        data: { from: t, filterBy: $query }
        x: x
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 1, "opened filtered to aquatics");
    assert!(
        app.chart_doc().selection_active(),
        "seeded menu selection must be visible to selection_active()"
    );
    app.chart_doc_mut().clear_selection();
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(
        mark_rows(&mut app, 0),
        3,
        "clear_selection() must retract initial menu clause"
    );
}

/// Regression: when a downstream `filterBy` menu's chosen value disappears
/// after an upstream menu changes, the stale clause is retracted from the
/// session rather than emptying subscribed plots.
#[test]
fn filter_by_menu_retracts_stale_clause_when_upstream_choice_changes() {
    const SPEC: &str = r#"
params:
  f: { select: crossfilter }
data:
  t:
    - { team: Dream, player: Rhyne, x: 1, y: 1 }
    - { team: Aces, player: Aja, x: 2, y: 2 }
    - { team: Aces, player: Kelsey, x: 3, y: 3 }
vconcat:
  - hconcat:
      - input: menu
        label: Team
        from: t
        column: team
        as: $f
      - input: menu
        label: Player
        from: t
        column: player
        filterBy: $f
        as: $f
  - plot:
      - mark: dot
        data: { from: t, filterBy: $f }
        x: x
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    // Pick Dream, then Rhyne (1 row).
    let choose_dream = app
        .chart_doc_mut()
        .page_inputs
        .menus
        .get_mut("root/vconcat[0]/hconcat[0]")
        .unwrap()
        .choose_value(&SpecValue::String("Dream".to_string()))
        .unwrap();
    assert!(app.chart_doc_mut().apply_input_action(choose_dream));
    frame(&mut app, &ctx, Vec::new());

    let choose_rhyne = app
        .chart_doc_mut()
        .page_inputs
        .menus
        .get_mut("root/vconcat[0]/hconcat[1]")
        .unwrap()
        .choose_value(&SpecValue::String("Rhyne".to_string()))
        .unwrap();
    assert!(app.chart_doc_mut().apply_input_action(choose_rhyne));
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 1);

    // Switch Team to Aces -> Rhyne is no longer in Player's options; stale
    // Rhyne clause must be cleared so Aces's 2 rows render.
    let choose_aces = app
        .chart_doc_mut()
        .page_inputs
        .menus
        .get_mut("root/vconcat[0]/hconcat[0]")
        .unwrap()
        .choose_value(&SpecValue::String("Aces".to_string()))
        .unwrap();
    assert!(app.chart_doc_mut().apply_input_action(choose_aces));
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(
        mark_rows(&mut app, 0),
        2,
        "switching Team to Aces must retract stale Player=Rhyne clause"
    );
}

/// Dragging a `filterBy` data-derived interval slider through `IntervalDrags`
/// (as the Inspector or Controls rail does) retains the dragged handle value
/// across subsequent `draw_page_inputs` / `sync_page_inputs` frames, while a
/// subsequent upstream `filterBy` range shift that invalidates the dragged
/// value reconciles both `IntervalDrags` and DuckDB.
#[test]
fn filter_by_slider_rail_drag_survives_sync_and_reconciles_on_range_shift() {
    const SPEC: &str = r#"
params:
  cat: { select: intersect }
  q: { select: intersect }
data:
  t:
    - { kind: low, v: 10, y: 1 }
    - { kind: low, v: 40, y: 2 }
    - { kind: low, v: 50, y: 3 }
    - { kind: high, v: 100, y: 4 }
    - { kind: high, v: 200, y: 5 }
vconcat:
  - hconcat:
      - input: menu
        as: $cat
        from: t
        column: kind
        value: low
      - input: slider
        select: interval
        as: $q
        from: t
        column: v
        filterBy: $cat
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: v
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let slider_path = "root/vconcat[0]/hconcat[1]";
    let intervals = app.chart_doc().composed.intervals.clone();
    assert_eq!(intervals.len(), 1);
    let ctrl = intervals[0].clone();

    // Drag the slider to 40.0 via the rail's IntervalDrags path.
    app.chart_doc_mut().note_interval_drag(&ctrl, 40.0);
    assert_eq!(app.chart_doc_mut().pump_interval_drags(&intervals), 1);

    // Run frames so `draw_page_inputs` -> `sync_page_inputs` observes the new
    // generation; the rail drag must not snap back to 50.0.
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(
        app.chart_doc().interval_drags.peek(ctrl.key()),
        Some(40.0),
        "rail drag must not snap back after sync_page_inputs"
    );
    assert_eq!(
        app.chart_doc()
            .page_inputs
            .sliders
            .get(slider_path)
            .unwrap()
            .value,
        40.0
    );

    // Switch the upstream category menu to `high` (range [100, 200]): 40.0 is
    // now out of range, so sync_page_inputs must reconcile the handle to 200.0
    // and clear the stale [10, 40] selection clause.
    let choose_high = app
        .chart_doc_mut()
        .page_inputs
        .menus
        .get_mut("root/vconcat[0]/hconcat[0]")
        .unwrap()
        .choose_value(&SpecValue::String("high".to_string()))
        .unwrap();
    assert!(app.chart_doc_mut().apply_input_action(choose_high));
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    assert_eq!(
        app.chart_doc().interval_drags.peek(ctrl.key()),
        Some(200.0),
        "out-of-range shift must reconcile interval_drags to new max"
    );
    assert!(
        app.chart_doc()
            .live_dashboard()
            .unwrap()
            .session()
            .current_selections()
            .get("q")
            .is_none_or(Vec::is_empty),
        "stale slider selection clause must be retracted when range shifts past it"
    );
}

/// Two data-derived `filterBy` sliders bound to the same scalar parameter with
/// disjoint ranges (`[0, 10]` vs `[20, 30]`) must converge cleanly without
/// infinite recursion and record a diagnostic.
#[test]
fn disjoint_filter_by_sliders_on_same_param_converge_with_diagnostic() {
    const SPEC: &str = r#"
params:
  p: 15
  sel: { select: intersect }
data:
  low:
    - { v: 0, y: 1 }
    - { v: 10, y: 2 }
  high:
    - { v: 20, y: 3 }
    - { v: 30, y: 4 }
vconcat:
  - hconcat:
      - input: slider
        as: $p
        from: low
        column: v
        filterBy: $sel
      - input: slider
        as: $p
        from: high
        column: v
        filterBy: $sel
  - plot:
      - mark: dot
        data: { from: low }
        x: v
        y: y
    width: 300
    height: 180
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    // Advance the session generation via a parameter write to trigger
    // post-build slider reconciliation across both disjoint sliders.
    assert!(app.chart_doc_mut().apply_input_action(
        brightfield_model::inputs::InputAction::SetParam {
            name: "p".to_string(),
            value: SpecValue::Float(15.0),
        }
    ));
    frame(&mut app, &ctx, Vec::new());
    assert!(
        app.chart_doc().interaction_fault().is_some(),
        "disjoint sliders on the same param must surface a diagnostic rather than looping"
    );
}

/// A data-derived scalar-parameter slider whose source is empty or missing
/// must be omitted from `Composed::params` rather than pushing placeholder
/// `[0, 1]` bounds into the controls rail.
#[test]
fn param_slider_with_unavailable_data_range_is_omitted_from_composed_params() {
    const SPEC: &str = r#"
params:
  cutoff: 5
data:
  t:
    - { v: null, y: 1 }
vconcat:
  - input: slider
    as: $cutoff
    from: t
    column: v
  - plot:
      - mark: dot
        data: { from: t }
        x: y
        y: y
    width: 300
    height: 180
"#;
    let mut live = LiveDashboard::load_str(SPEC, None).expect("spec loads");
    let composed = live.present().expect("presents");
    assert!(
        composed.params.is_empty(),
        "unavailable data-derived param slider must not publish placeholder [0, 1] control: {:?}",
        composed.params
    );
}

/// Releasing a dragged page slider clears `is_input_dragging()` on the next
/// frame even when the right inspector rail is not showing Parameters, so a
/// subsequent `input: table` row hover still publishes its selection clause.
#[test]
fn releasing_page_slider_without_inspector_rail_allows_table_hover() {
    const SPEC: &str = r#"
params:
  q: { select: intersect }
  hover: { select: intersect }
data:
  t:
    - { name: Alice, v: 10, y: 1 }
    - { name: Bob, v: 50, y: 2 }
    - { name: Charlie, v: 100, y: 3 }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: v
  - input: table
    from: t
    as: $hover
    columns: [name, v]
    width: 360
    height: 120
  - plot:
      - mark: dot
        data: { from: t, filterBy: $hover }
        x: v
        y: y
    width: 360
    height: 160
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let slider_rect = app
        .chart_doc()
        .page_inputs
        .rect_for("root/vconcat[0]/input[slider]")
        .expect("page slider drew");
    let y = slider_rect.center().y;
    let start = egui::pos2(slider_rect.left() + slider_rect.width() * 0.6, y);
    let end = egui::pos2(slider_rect.left() + slider_rect.width() * 0.3, y);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
    );
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
    );
    frame(&mut app, &ctx, Vec::new());
    assert!(
        !app.chart_doc().is_input_dragging(),
        "releasing a page slider must clear is_input_dragging() on the next frame"
    );

    // Hover row 0 of the table across two stationary frames -> publishes $hover.
    let row0 = app
        .chart_doc()
        .page_inputs
        .table_rects
        .get("root/vconcat[1]")
        .and_then(|d| d.rows.first().map(|(_, r)| *r))
        .expect("table row 0 rect");
    let pos = row0.center();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(
        mark_rows(&mut app, 0),
        1,
        "table hover must still publish after releasing a page slider"
    );
}

/// Restoring a parked live session holding a slider selection clause preserves
/// that clause and handle value instead of overwriting it with the spec default,
/// and `clear_selection()` resets the slider handle back to its resting bound.
#[test]
fn selection_slider_preserves_restored_clause_and_resets_on_clear_selection() {
    const SPEC: &str = r#"
params:
  q: { select: intersect }
data:
  t:
    - { v: 10, y: 1 }
    - { v: 40, y: 2 }
    - { v: 100, y: 3 }
vconcat:
  - input: slider
    select: interval
    as: $q
    from: t
    column: v
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: v
        y: y
    width: 360
    height: 180
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let intervals = app.chart_doc().composed.intervals.clone();
    let ctrl = intervals[0].clone();
    // 46.0 lies on the derived (100 - 10) / 500 = 0.18 step grid (10 + 200 * 0.18).
    app.chart_doc_mut().note_interval_drag(&ctrl, 46.0);
    assert_eq!(app.chart_doc_mut().pump_interval_drags(&intervals), 1);
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 2, "narrowed to [10, 46]");

    // Simulate restoring a parked session whose live session already holds the
    // narrowed slider clause into a fresh document (empty page_inputs & drags).
    let mut restored_live = LiveDashboard::load_str(SPEC, None).expect("spec loads");
    let _ = restored_live.present().expect("initial present");
    let _ = restored_live
        .apply(brightfield_engine::coordinator::Interaction::Select {
            name: "q".to_string(),
            contributor: brightfield_spec::analysis::ComponentPath(ctrl.key().to_string()),
            predicate: brightfield_sql::ir::Predicate::Interval {
                column: "\"v\"".to_string(),
                lo: brightfield_sql::ir::ScalarValue::Float(10.0),
                hi: brightfield_sql::ir::ScalarValue::Float(46.0),
                meta: None,
            },
        })
        .expect("seed held slider clause");
    let restored_composed = restored_live.present().expect("restored present");
    let mut boot = Boot::charts(restored_composed);
    boot.live = Some(restored_live);
    let mut restored_app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx2 = egui::Context::default();
    frame(&mut restored_app, &ctx2, Vec::new());
    frame(&mut restored_app, &ctx2, Vec::new());
    assert_eq!(
        mark_rows(&mut restored_app, 0),
        2,
        "restoring a parked session must preserve the slider's narrowed clause"
    );
    assert_eq!(
        restored_app.chart_doc().interval_drags.peek(ctrl.key()),
        Some(46.0),
        "restored slider handle keeps the held bound"
    );

    // Global Clear Selection retracts the clause and resets the handle to max.
    restored_app.chart_doc_mut().clear_selection();
    frame(&mut restored_app, &ctx2, Vec::new());
    assert_eq!(
        mark_rows(&mut restored_app, 0),
        3,
        "all rows restored after clear"
    );
    assert_eq!(
        restored_app.chart_doc().interval_drags.peek(ctrl.key()),
        Some(100.0),
        "slider handle resets to resting upper bound after clear_selection"
    );
}

/// A selection slider declared inside a `plot:` (not a composition-level page
/// input) still preserves its restored session clause across the first rail
/// frame and resets its handle when retracted.
#[test]
fn plot_nested_selection_slider_preserves_restored_clause_and_resets_on_clear() {
    const SPEC: &str = r#"
params:
  q: { select: intersect }
data:
  t:
    - { v: 10, y: 1 }
    - { v: 40, y: 2 }
    - { v: 100, y: 3 }
plot:
  - mark: dot
    data: { from: t, filterBy: $q }
    x: v
    y: y
  - input: slider
    select: interval
    as: $q
    column: v
    min: 10
    max: 100
    step: 1
    value: 60
width: 360
height: 180
"#;
    let mut restored_live = LiveDashboard::load_str(SPEC, None).expect("spec loads");
    let initial = restored_live.present().expect("initial present");
    assert_eq!(
        initial.intervals.len(),
        1,
        "plot-nested slider is present in composed.intervals"
    );
    let ctrl = initial.intervals[0].clone();
    let _ = restored_live
        .apply(brightfield_engine::coordinator::Interaction::Select {
            name: "q".to_string(),
            contributor: ctrl.contributor.clone(),
            predicate: brightfield_sql::ir::Predicate::Interval {
                column: "\"v\"".to_string(),
                lo: brightfield_sql::ir::ScalarValue::Float(10.0),
                hi: brightfield_sql::ir::ScalarValue::Float(40.0),
                meta: None,
            },
        })
        .expect("seed held plot-nested slider clause");
    let restored_composed = restored_live.present().expect("restored present");
    let mut boot = Boot::charts(restored_composed);
    boot.live = Some(restored_live);
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    assert!(
        app.chart_doc().page_inputs.sliders.is_empty(),
        "plot-nested slider has no composition-level PageSliderModel"
    );
    assert_eq!(
        mark_rows(&mut app, 0),
        2,
        "first rail frame must preserve the restored plot-nested slider clause"
    );
    assert_eq!(
        app.chart_doc().interval_drags.peek(ctrl.key()),
        Some(40.0),
        "restored plot-nested slider handle keeps the held bound"
    );

    // Retracting via Clear Selection resets the handle back to resting max.
    app.chart_doc_mut().clear_selection();
    frame(&mut app, &ctx, Vec::new());
    assert_eq!(mark_rows(&mut app, 0), 3, "all rows restored after clear");
    assert_eq!(
        app.chart_doc().interval_drags.peek(ctrl.key()),
        Some(100.0),
        "plot-nested slider handle resets to resting upper bound after clear"
    );
}
