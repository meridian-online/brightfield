//! Window end-to-end tests for spec-declared `input: search` widgets drawn on
//! the chart page.

use crate::support::harness::screen;
use brightfield_engine::RecordBatch;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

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

/// Typing into an `input: search` box on the page publishes a `Match` clause
/// (`contains`, case-insensitive), narrows a bound plot, and clearing restores
/// the unfiltered rows.
#[test]
fn page_search_draws_types_narrows_plot_and_clears() {
    const SPEC: &str = r#"
params:
  q: { select: intersect }
data:
  t:
    - { name: "Michael Phelps", x: 1, y: 10 }
    - { name: "Usain Bolt", x: 2, y: 20 }
    - { name: "Katie Ledecky", x: 3, y: 30 }
vconcat:
  - input: search
    label: Name
    as: $q
    from: t
    column: name
    type: contains
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: x
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let search_key = "root/vconcat[0]/input[search]";
    let rect = app
        .chart_doc()
        .page_inputs
        .rect_for(search_key)
        .expect("search input drew on the page");
    assert!(rect.width() > 20.0 && rect.height() > 8.0, "{rect:?}");
    assert_eq!(mark_rows(&mut app, 0), 3, "unfiltered before typing");

    // Focus the search text box and type "phelps".
    click(&mut app, &ctx, rect.center());
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("phelps".to_string())],
    );
    frame(&mut app, &ctx, Vec::new());

    assert_eq!(mark_rows(&mut app, 0), 1, "plot narrowed to Michael Phelps");
    let held = app
        .chart_doc()
        .live_dashboard()
        .unwrap()
        .session()
        .current_selections()
        .get("q")
        .expect("clause published on $q");
    assert_eq!(held.len(), 1);
    assert_eq!(
        held[0].1.to_string(),
        "contains(lower(\"name\"), lower('phelps'))"
    );

    // The `×` clear button is registered in both page_inputs.rects (for
    // on_chrome hit protection) and named controls, and clicking it restores
    // all 3 rows.
    let clear_rect = app
        .chart_doc()
        .page_inputs
        .rect_for("root/vconcat[0]/input[search]/clear")
        .expect("clear button registered in page_inputs.rects");
    assert!(
        app.chart_doc()
            .page_inputs
            .contains_pointer(clear_rect.center()),
        "pointer over × clear button is protected by page_inputs.contains_pointer"
    );
    assert!(
        app.chart_doc()
            .controls
            .iter()
            .any(|c| c.name == "Clear search"),
        "× clear button is exposed as a named control"
    );
    click(&mut app, &ctx, clear_rect.center());
    assert_eq!(mark_rows(&mut app, 0), 3, "all rows restored after clear");
}

/// `type: prefix`, `type: suffix`, and `type: regexp` each publish the matching
/// SQL predicate and filter a bound plot accordingly.
#[test]
fn page_search_supports_prefix_suffix_and_regexp() {
    for (kind, typed, expected_rows) in [
        ("prefix", "Al", 1),
        ("suffix", "ce", 1),
        ("regexp", "^(Al|Bo)", 2),
    ] {
        let spec = format!(
            r#"
params:
  q: {{ select: intersect }}
data:
  t:
    - {{ name: Alice, x: 1, y: 1 }}
    - {{ name: Bob, x: 2, y: 2 }}
    - {{ name: Charlie, x: 3, y: 3 }}
vconcat:
  - input: search
    as: $q
    from: t
    column: name
    type: {kind}
  - plot:
      - mark: dot
        data: {{ from: t, filterBy: $q }}
        x: x
        y: y
    width: 400
    height: 200
"#
        );
        let mut app = open_window(&spec);
        let ctx = egui::Context::default();
        frame(&mut app, &ctx, Vec::new());
        frame(&mut app, &ctx, Vec::new());

        let rect = app
            .chart_doc()
            .page_inputs
            .rect_for("root/vconcat[0]/input[search]")
            .expect("search box");
        click(&mut app, &ctx, rect.center());
        frame(&mut app, &ctx, vec![egui::Event::Text(typed.to_string())]);
        frame(&mut app, &ctx, Vec::new());
        assert_eq!(
            mark_rows(&mut app, 0),
            expected_rows,
            "type: {kind} with '{typed}'"
        );
    }
}

/// Clicking a rendered autocomplete suggestion keeps the popup alive across
/// press-and-release, updates `model.query`, publishes the bound selection,
/// narrows the plot, and closes the popup; clicking elsewhere dismisses an
/// open popup without mutating the query.
#[test]
fn page_search_clicking_suggestion_populates_query_and_updates_selection() {
    const SPEC: &str = r#"
params:
  q: { select: intersect }
data:
  t:
    - { name: "Michael Phelps", x: 1, y: 10 }
    - { name: "Usain Bolt", x: 2, y: 20 }
    - { name: "Katie Ledecky", x: 3, y: 30 }
vconcat:
  - input: search
    label: Name
    as: $q
    from: t
    column: name
    type: contains
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: x
        y: y
    width: 400
    height: 220
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let search_path = "root/vconcat[0]";
    let search_key = "root/vconcat[0]/input[search]";
    let rect = app
        .chart_doc()
        .page_inputs
        .rect_for(search_key)
        .expect("search input drew on the page");
    assert_eq!(mark_rows(&mut app, 0), 3);

    // Focus the search box so the suggestion popup opens.
    click(&mut app, &ctx, rect.center());
    let suggestion_rect = app
        .chart_doc()
        .page_inputs
        .search_suggestion_rects
        .get(search_path)
        .and_then(|items| {
            items
                .iter()
                .find(|(label, _)| label == "Usain Bolt")
                .map(|(_, r)| *r)
        })
        .expect("autocomplete suggestion 'Usain Bolt' rendered in open popup");

    // Click the rendered suggestion item across press + release frames.
    click(&mut app, &ctx, suggestion_rect.center());

    assert_eq!(
        app.chart_doc()
            .page_inputs
            .searches
            .get(search_path)
            .expect("search model")
            .query,
        "Usain Bolt",
        "clicking a suggestion populates model.query"
    );
    assert_eq!(
        mark_rows(&mut app, 0),
        1,
        "clicking a suggestion updates the bound selection and narrows the plot"
    );
    let held = app
        .chart_doc()
        .live_dashboard()
        .unwrap()
        .session()
        .current_selections()
        .get("q")
        .expect("clause published on $q");
    assert_eq!(
        held[0].1.to_string(),
        "contains(lower(\"name\"), lower('Usain Bolt'))"
    );
    assert!(
        !app.chart_doc()
            .page_inputs
            .search_suggestion_rects
            .contains_key(search_path),
        "popup closes after picking a suggestion"
    );

    // Re-open the popup by clicking the search box, then dismiss it by clicking
    // outside both the text edit and the popup.
    let rect_after = app
        .chart_doc()
        .page_inputs
        .rect_for(search_key)
        .expect("search box after pick");
    click(&mut app, &ctx, rect_after.center());
    assert!(
        app.chart_doc()
            .page_inputs
            .search_suggestion_rects
            .contains_key(search_path),
        "popup opens again on re-clicking search box (rect={rect:?}, rect_after={rect_after:?}, suggestions={:?}, matches={:?}, rects={:?})",
        app.chart_doc()
            .page_inputs
            .searches
            .get(search_path)
            .map(|m| &m.suggestions),
        app.chart_doc()
            .page_inputs
            .searches
            .get(search_path)
            .map(|m| m.matching_suggestions(8)),
        app.chart_doc().page_inputs.rects,
    );
    click(
        &mut app,
        &ctx,
        egui::pos2(rect_after.right() + 200.0, rect_after.center().y),
    );
    assert!(
        !app.chart_doc()
            .page_inputs
            .search_suggestion_rects
            .contains_key(search_path),
        "clicking outside dismisses the suggestion popup"
    );
    assert_eq!(
        app.chart_doc()
            .page_inputs
            .searches
            .get(search_path)
            .unwrap()
            .query,
        "Usain Bolt",
        "dismissing by clicking outside preserves the query"
    );
}

/// When a narrow `input: search` with a long label clips its `×` clear button
/// past the widget's allocated rect beside a plot, the clipped clear button
/// must not register an invisible hit rect over the adjacent sibling.
#[test]
fn narrow_page_search_does_not_register_clipped_clear_button_over_sibling() {
    const SPEC: &str = r#"
params:
  q: { select: intersect }
data:
  t:
    - { name: "Michael Phelps", x: 1, y: 10 }
    - { name: "Usain Bolt", x: 2, y: 20 }
hconcat:
  - input: search
    label: "Very Long Search Label That Pushes Clear Past Width"
    as: $q
    from: t
    column: name
    width: 140
  - plot:
      - mark: dot
        data: { from: t, filterBy: $q }
        x: x
        y: y
    width: 300
    height: 180
"#;
    let mut app = open_window(SPEC);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    let search_path = "root/hconcat[0]";
    let search_key = "root/hconcat[0]/input[search]";
    // Seed a non-empty query so draw_search renders the `×` clear button.
    {
        let model = app
            .chart_doc_mut()
            .page_inputs
            .searches
            .get_mut(search_path)
            .expect("search model");
        model.query = "phelps".to_string();
    }
    frame(&mut app, &ctx, Vec::new());
    frame(&mut app, &ctx, Vec::new());

    assert!(
        app.chart_doc()
            .page_inputs
            .rect_for(&format!("{search_key}/clear"))
            .is_none(),
        "clear button pushed past widget width must not register a hit rect over the sibling plot"
    );
    assert!(
        !app.chart_doc()
            .controls
            .iter()
            .any(|c| c.name == "Clear search"),
        "clipped clear button must not register an unclickable NamedControl"
    );
}
