//! **A mark option only the window reads changes what the pointer reads out.**
//!
//! `brightfield-render`'s probe of the same name draws a chart with and without
//! each option said to be read. The options listed in its `WINDOW_OPTIONS`
//! change the readout under a resting pointer and not the drawing, so they are
//! held here: the same chart is opened in a window with and without each one,
//! and the lines it reads out must differ. An option added to that list is
//! added to [`CASES`].

use brightfield_render::channel::Channel;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::support::{mark_option_support, Support};

/// An option, and a chart it acts on.
struct Case {
    mark: &'static str,
    key: &'static str,
    value: &'static str,
    /// The chart without the option. Its mark is the last one written.
    chart: &'static str,
    /// Where the pointer rests, in the chart's own units.
    at: (f64, f64),
    /// What the readout holds with the option set, and not without it.
    says: &'static str,
}

const CASES: [Case; 2] = [
    Case {
        mark: "geo",
        key: "tip",
        value: "true",
        chart: r#"data:
  shapes:
    - { name: Square, geom: '{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}' }
plot:
  - mark: geo
    data: { from: shapes }
    fill: steelblue
"#,
        at: (5.0, 5.0),
        says: "Square",
    },
    Case {
        mark: "dot",
        key: "channels",
        value: "{ town: name }",
        chart: "data:
  towns:
    - { name: Ash, east: 1.5, north: 2.5 }
    - { name: Birch, east: 4.5, north: 7.5 }
    - { name: Cedar, east: 8.5, north: 3.5 }
plot:
  - mark: dot
    data: { from: towns }
    x: east
    y: north
",
        at: (4.5, 7.5),
        says: "Birch",
    },
];

/// The lines a window over `spec` reads out under a pointer resting at `at`.
fn read_out(spec: &str, at: (f64, f64)) -> Vec<String> {
    let mut live = LiveDashboard::load_str(spec, None).unwrap_or_else(|e| panic!("{e}\n{spec}"));
    let composed = live.present().expect("the chart composes");
    let mut boot = Boot::charts(composed);
    boot.live = Some(live);
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let ctx = egui::Context::default();
    let frame = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 820.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..4 {
        frame(&mut app, Vec::new());
    }

    let page = app.chart_doc().raster_rect.expect("the page was drawn");
    let plot = &app.chart_doc().composed.plots[0];
    let place = |channel, value| {
        plot.scales
            .get(channel)
            .expect("the plot has the scale")
            .map_f64(value)
    };
    #[allow(clippy::cast_possible_truncation)]
    let pointer = egui::pos2(
        page.min.x + (plot.rect.x + place(Channel::X, at.0)) as f32,
        page.min.y + (plot.rect.y + place(Channel::Y, at.1)) as f32,
    );
    frame(&mut app, vec![egui::Event::PointerMoved(pointer)]);
    for _ in 0..2 {
        frame(&mut app, Vec::new());
    }
    app.chart_doc()
        .hover_readout
        .as_ref()
        .map(|readout| readout.lines.clone())
        .unwrap_or_default()
}

#[test]
fn each_option_only_the_window_reads_changes_the_readout() {
    for case in CASES {
        let name = format!("{}: {}", case.mark, case.key);
        assert_eq!(
            mark_option_support(case.mark, case.key),
            Support::Read,
            "{name}"
        );
        let says = |lines: &[String]| lines.iter().any(|line| line.contains(case.says));

        let without = read_out(case.chart, case.at);
        assert!(!says(&without), "{name} is not set: {without:?}");
        let set = format!("{}    {}: {}\n", case.chart, case.key, case.value);
        let with = read_out(&set, case.at);
        assert!(says(&with), "{name} is set: {with:?}");
    }
}
