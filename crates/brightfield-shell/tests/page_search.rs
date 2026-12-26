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

    // Clear via the search model -> restores all 3 rows.
    let model = app
        .chart_doc_mut()
        .page_inputs
        .searches
        .get_mut("root/vconcat[0]")
        .unwrap();
    model.note_text(String::new());
    let clear = model.take_pending_action().expect("clear action");
    assert!(app.chart_doc_mut().apply_input_action(clear));
    frame(&mut app, &ctx, Vec::new());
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
