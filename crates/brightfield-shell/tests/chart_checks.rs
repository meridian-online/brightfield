//! End-to-end verification of Brightfield's builder sound choices and
//! composition-time chart quality checks.
//!
//! GPU-free throughout: runs the real `compose_spec_str`, `LiveDashboard`,
//! `ChannelSettings`, and `MeridianApp::headless_with_layout` paths.

use brightfield_conformance::CheckRule;
use brightfield_engine::coordinator::Interaction;
use brightfield_engine::{AxisExtent, NavigationExtent};
use brightfield_protocol::layout::Flow;
use brightfield_render::ink::ChartInk;
use brightfield_render::scale::own_diverging_range;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::{compose_spec_str, LiveDashboard};
use brightfield_shell::shelf::{
    ChannelSettings, Ends, RowEdit, SettingValue, ShelfChannels, RANGE_ROW, SCALE_ROW, SCHEME_ROW,
};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::edit::plot_at_path;
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_spec::vocab::MarkKind;
use brightfield_workbench::channel::ShelfChannel;
use meridian_egui::{NotificationId, Severity};

fn window_over(source: &str) -> MeridianApp {
    let composed = compose_spec_str(source, None).expect("fixture composes");
    MeridianApp::headless_with_layout(Boot::charts(composed), default_layout(), Mode::Light)
}

fn live_window_over(source: &str) -> MeridianApp {
    let dir = std::env::temp_dir().join(format!("bf-chart-checks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("check.yaml");
    std::fs::write(&path, source).expect("write spec");
    let boot = Boot::open(path.to_str().expect("utf-8"), Flow::default(), None)
        .expect("fixture opens live");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    let _ = std::fs::remove_dir_all(&dir);
    app
}

fn step_frame(app: &mut MeridianApp, ctx: &egui::Context) {
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
}

fn rgba_to_hex(c: [f32; 4]) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]))
}

fn check_banners(app: &MeridianApp) -> Vec<&meridian_egui::Notification> {
    app.notifications()
        .iter()
        .filter(|n| n.severity == Severity::Info)
        .collect()
}

/// Why the shelf's scheme row does not apply to the one chart `source` writes,
/// read against the scales `app` drew it with, and `None` when the row applies.
fn shelf_scheme_reason(source: &str, app: &MeridianApp) -> Option<String> {
    let spec = parse_spec(source, Format::Yaml).expect("parses").spec;
    let plot = plot_at_path(&spec, "root").expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let handle = &app.chart_doc().composed.plots[0];
    let settings = ChannelSettings::of_plot_marked(
        &spec,
        plot,
        "root",
        &channels,
        &handle.scales,
        &handle.marks,
    );
    settings
        .rows(ShelfChannel::Colour)
        .iter()
        .find(|r| r.name == SCHEME_ROW)
        .expect("colour's scheme row")
        .reason
        .clone()
}

// ---------------------------------------------------------------------------
// 1. Zero-baseline checks
// ---------------------------------------------------------------------------

#[test]
fn zero_baseline_log_symlog_and_omitted_domain_draw_and_raise_info_banner() {
    let cases = [
        (
            "barY with yScale: log",
            "mark: barY\n    data: { from: t }\n    x: cat\n    y: val",
            "yScale: log",
            "This chart uses a log scale on its vertical axis, where bar lengths cannot be \
             compared proportionally. Switch the axis scale to linear in the chart shelf.",
        ),
        (
            "barY with yScale: symlog",
            "mark: barY\n    data: { from: t }\n    x: cat\n    y: val",
            "yScale: symlog",
            "This chart uses a symlog scale on its vertical axis, where bar lengths cannot be \
             compared proportionally. Switch the axis scale to linear in the chart shelf.",
        ),
        (
            "barY with yScale: sqrt",
            "mark: barY\n    data: { from: t }\n    x: cat\n    y: val",
            "yScale: sqrt",
            "This chart uses a power scale on its vertical axis, where bar lengths cannot be \
             compared proportionally. Switch the axis scale to linear in the chart shelf.",
        ),
        (
            "barY with yDomain: [10, 40]",
            "mark: barY\n    data: { from: t }\n    x: cat\n    y: val",
            "yDomain: [10, 40]",
            "This chart's vertical axis starts at 10 instead of 0, which can exaggerate \
             differences in bar height. Clear the axis range in the chart shelf to include zero.",
        ),
        (
            "barX with xScale: log",
            "mark: barX\n    data: { from: t }\n    x: val\n    y: cat",
            "xScale: log",
            "This chart uses a log scale on its horizontal axis, where bar lengths cannot be \
             compared proportionally. Switch the axis scale to linear in the chart shelf.",
        ),
        (
            "barX with xDomain: [10, 40]",
            "mark: barX\n    data: { from: t }\n    x: val\n    y: cat",
            "xDomain: [10, 40]",
            "This chart's horizontal axis starts at 10 instead of 0, which can exaggerate \
             differences in bar length. Clear the axis range in the chart shelf to include zero.",
        ),
        (
            "areaY with yDomain: [10, 40]",
            "mark: areaY\n    data: { from: t }\n    x: seq\n    y: val",
            "yDomain: [10, 40]",
            "This chart's vertical axis starts at 10 instead of 0, which can exaggerate \
             differences in the filled area's height. Clear the axis range in the chart shelf \
             to include zero.",
        ),
        (
            "areaY with yScale: log",
            "mark: areaY\n    data: { from: t }\n    x: seq\n    y: val",
            "yScale: log",
            "This chart uses a log scale on its vertical axis, where filled areas cannot be \
             compared proportionally. Switch the axis scale to linear in the chart shelf.",
        ),
        (
            "areaX with xDomain: [10, 40]",
            "mark: areaX\n    data: { from: t }\n    x: val\n    y: seq",
            "xDomain: [10, 40]",
            "This chart's horizontal axis starts at 10 instead of 0, which can exaggerate \
             differences in the filled area's width. Clear the axis range in the chart shelf \
             to include zero.",
        ),
        (
            "areaY over a rectY histogram with yDomain: [1, 4]",
            "mark: rectY\n    data: { from: t }\n    x: { bin: seq }\n    y: { count: }\n  - mark: areaY\n    data: { from: t }\n    x: seq\n    y: val",
            "yDomain: [1, 4]",
            "This chart's vertical axis starts at 1 instead of 0, which can exaggerate \
             differences in the size of the bars and filled areas. Clear the axis range in the \
             chart shelf to include zero.",
        ),
        (
            "rectY histogram with yScale: symlog",
            "mark: rectY\n    data: { from: t }\n    x: { bin: seq }\n    y: { count: }",
            "yScale: symlog",
            "This chart uses a symlog scale on its vertical axis, where bar lengths cannot be \
             compared proportionally. Switch the axis scale to linear in the chart shelf.",
        ),
        (
            "rectY histogram with yDomain: [1, 4]",
            "mark: rectY\n    data: { from: t }\n    x: { bin: seq }\n    y: { count: }",
            "yDomain: [1, 4]",
            "This chart's vertical axis starts at 1 instead of 0, which can exaggerate \
             differences in bar height. Clear the axis range in the chart shelf to include zero.",
        ),
    ];

    for (label, mark_yaml, attr_yaml, expected_line) in cases {
        let spec = format!(
            "data:\n  t:\n    - {{ cat: A, seq: 1, val: 15 }}\n    - {{ cat: B, seq: 2, val: 25 }}\n    - {{ cat: C, seq: 3, val: 35 }}\n    - {{ cat: C, seq: 3, val: 35 }}\nplot:\n  - {mark_yaml}\n{attr_yaml}\n"
        );
        let app = window_over(&spec);
        assert!(
            !app.chart_doc().composed.plots.is_empty(),
            "{label}: chart must still draw"
        );
        assert!(
            app.load_diagnostics().blocking().is_empty(),
            "{label}: check must not be blocking"
        );
        assert!(
            app.load_diagnostics().advisory().is_empty(),
            "{label}: check must not appear in the advisories: {:?}",
            app.load_diagnostics().advisory()
        );
        assert!(
            app.load_diagnostics().notes().is_empty(),
            "{label}: check must not appear in panel notes"
        );
        let banners = check_banners(&app);
        assert_eq!(banners.len(), 1, "{label}: expected 1 Info check banner");
        assert_eq!(banners[0].title, CheckRule::ZeroBaseline.heading());
        let body = banners[0].body.as_deref().unwrap_or("");
        assert_eq!(body, expected_line, "{label}");
        // A chart with no bar on the axis is not told about bars.
        if label.starts_with("area") && !label.contains("rectY") {
            assert!(!body.contains("bar"), "{label}: `bar` in:\n{body}");
        }
        // A check line is about the window, so it shows no YAML key, no
        // component path and no surface prefix.
        for leaked in ["root", "plot `", "Scale`", "Domain`"] {
            assert!(!body.contains(leaked), "{label}: `{leaked}` in:\n{body}");
        }
        assert_eq!(
            app.notifications().len(),
            1,
            "{label}: expected no warning/error banners beside the check banner"
        );
    }
}

#[test]
fn two_offending_plots_share_one_zero_baseline_banner_with_two_lines() {
    let spec = r#"
data:
  t:
    - { cat: A, val: 15 }
    - { cat: B, val: 30 }
hconcat:
  - name: revenue
    plot:
      - mark: barY
        data: { from: t }
        x: cat
        y: val
    yScale: log
  - name: units
    plot:
      - mark: barY
        data: { from: t }
        x: cat
        y: val
    yDomain: [10, 40]
"#;
    let app = window_over(spec);
    let banners = check_banners(&app);
    assert_eq!(
        banners.len(),
        1,
        "two plots under one rule share one banner"
    );
    assert_eq!(banners[0].title, CheckRule::ZeroBaseline.heading());
    let body = banners[0].body.as_deref().unwrap_or("");
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(lines.len(), 2, "expected 2 lines in banner body:\n{body}");
    assert_eq!(
        lines[0],
        "revenue uses a log scale on its vertical axis, where bar lengths cannot be compared \
         proportionally. Switch the axis scale to linear in the chart shelf."
    );
    assert_eq!(
        lines[1],
        "units starts its vertical axis at 10 instead of 0, which can exaggerate differences in \
         bar height. Clear the axis range in the chart shelf to include zero."
    );
    assert!(
        !body.contains("root") && !body.contains("hconcat"),
        "{body}"
    );
}

/// A chart is named by its title before its `name`, an unnamed one among
/// several by its place, and a range that lies below zero is said to end
/// short of it.
#[test]
fn a_check_line_names_the_chart_as_a_reader_knows_it() {
    let spec = r##"
data:
  t:
    - { cat: A, val: -15, x: 1, y: 1 }
    - { cat: B, val: -30, x: 2, y: 2 }
vconcat:
  - name: rev
    title: Revenue
    plot:
      - mark: barY
        data: { from: t }
        x: cat
        y: val
    yDomain: [-40, -10]
  - plot:
      - mark: dot
        data: { from: t }
        x: x
        y: y
        fill: cat
    colorRange: ["#d62728", "#2ca02c"]
"##;
    let composed = compose_spec_str(spec, None).expect("composes");
    let zero = composed.diagnostics.checks_for(CheckRule::ZeroBaseline);
    assert_eq!(zero.len(), 1, "{:?}", composed.diagnostics.checks());
    assert_eq!(
        zero[0].to_string(),
        "Revenue ends its vertical axis at -10 instead of 0, which can exaggerate differences \
         in bar height. Clear the axis range in the chart shelf to include zero."
    );
    assert_eq!(zero[0].wire_name, "yDomain");
    let palette = composed.diagnostics.checks_for(CheckRule::RedGreenPalette);
    assert_eq!(palette.len(), 1, "{:?}", composed.diagnostics.checks());
    assert_eq!(
        palette[0].to_string(),
        "In Chart 2, colours 1 (#d62728) and 2 (#2ca02c) look too similar with red-green colour \
         blindness. Change one of them, or remove the custom colours (`colorRange`) from the \
         chart's file to use Brightfield's default colours."
    );
    assert_eq!(palette[0].wire_name, "colorRange");
}

#[test]
fn position_marks_histogram_x_log_and_zero_inclusive_domains_raise_no_check() {
    let clean_specs = [
        (
            "dot with yScale: log and yDomain: [10, 40]",
            "plot:\n  - mark: dot\n    data: { from: t }\n    x: seq\n    y: val\nyScale: log\nyDomain: [10, 40]\n",
        ),
        (
            "lineY with yDomain: [10, 40]",
            "plot:\n  - mark: lineY\n    data: { from: t }\n    x: seq\n    y: val\nyDomain: [10, 40]\n",
        ),
        (
            "histogram rectY with xScale: log on binned x-axis",
            "plot:\n  - mark: rectY\n    data: { from: t }\n    x: { bin: seq }\n    y: { count: }\nxScale: log\n",
        ),
        (
            "barY with yDomain: [0, 40] includes zero",
            "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: val\nyDomain: [0, 40]\n",
        ),
        (
            "barY with yDomain: [-10, 40] spans zero",
            "plot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: val\nyDomain: [-10, 40]\n",
        ),
    ];

    for (label, body) in clean_specs {
        let spec = format!(
            "data:\n  t:\n    - {{ cat: A, seq: 1, val: 15 }}\n    - {{ cat: B, seq: 10, val: 25 }}\n    - {{ cat: C, seq: 100, val: 35 }}\n{body}"
        );
        let composed = compose_spec_str(&spec, None).expect("composes");
        assert!(
            composed.diagnostics.checks().is_empty(),
            "{label} must raise zero checks, got: {:?}",
            composed.diagnostics.checks()
        );
    }
}

#[test]
fn pan_or_zoom_on_a_bar_chart_does_not_raise_zero_baseline_check() {
    let spec = r#"
data:
  t:
    - { cat: A, val: 15 }
    - { cat: B, val: 25 }
    - { cat: C, val: 35 }
plot:
  - mark: barY
    data: { from: t }
    x: cat
    y: val
"#;
    let mut live = LiveDashboard::load_str(spec, None).expect("loads live");
    let first = live.present().expect("first present");
    assert!(first.diagnostics.checks().is_empty());

    // Simulate a reader panning/zooming y to [12, 30], omitting zero in the viewport.
    let zoomed = live
        .apply(Interaction::Navigate {
            plot: ComponentPath("root".to_string()),
            extent: NavigationExtent {
                x: None,
                y: Some(AxisExtent::new("val", 12.0, 30.0)),
            },
        })
        .expect("navigates");
    assert!(
        zoomed.diagnostics.checks().is_empty(),
        "viewport zoom on a bar chart must not trigger zero-baseline check: {:?}",
        zoomed.diagnostics.checks()
    );
}

// ---------------------------------------------------------------------------
// 2. Red-green colour-blind palette checks
// ---------------------------------------------------------------------------

#[test]
fn red_green_categorical_stepped_continuous_and_diverging_ranges_are_reported() {
    let cases = [
        (
            "categorical adjacent red-green",
            "mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    fill: cat",
            "colorRange: [\"#d62728\", \"#2ca02c\"]",
            &["Colours 1 (#d62728) and 2 (#2ca02c) look too similar"][..],
        ),
        (
            "categorical first-four non-adjacent red-green (slots 1 and 3)",
            "mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    fill: cat",
            "colorRange: [\"#d62728\", \"#1f77b4\", \"#2ca02c\", \"#f2c94c\"]",
            &["Colours 1 (#d62728) and 3 (#2ca02c) look too similar"][..],
        ),
        (
            "stepped quantize red-green",
            "mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    fill: z",
            "colorScale: quantize\ncolorRange: [\"#d62728\", \"#2ca02c\"]",
            &["Colours 1 (#d62728) and 2 (#2ca02c) look too similar"][..],
        ),
        (
            "continuous sequential red-green endpoints",
            "mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    fill: z",
            "colorRange: [\"#d62728\", \"#2ca02c\"]",
            &["Colours 1 (#d62728) and 2 (#2ca02c) look too similar"][..],
        ),
        (
            "diverging red-white-green outer endpoints",
            "mark: dot\n    data: { from: t }\n    x: x\n    y: y\n    fill: z",
            "colorScale: diverging\ncolorRange: [\"#d62728\", \"#ffffff\", \"#2ca02c\"]",
            &["Colours 1 (#d62728) and 3 (#2ca02c) look too similar"][..],
        ),
    ];

    for (label, mark_yaml, attrs, expected_substrings) in cases {
        let spec = format!(
            "data:\n  t:\n    - {{ x: 1, y: 1, z: -1, cat: A }}\n    - {{ x: 2, y: 2, z: 0, cat: B }}\n    - {{ x: 3, y: 3, z: 1, cat: C }}\nplot:\n  - {mark_yaml}\n{attrs}\n"
        );
        let app = window_over(&spec);
        assert!(
            !app.chart_doc().composed.plots.is_empty(),
            "{label}: chart must still draw"
        );
        let banners = check_banners(&app);
        assert_eq!(banners.len(), 1, "{label}: expected 1 Info check banner");
        assert_eq!(banners[0].title, CheckRule::RedGreenPalette.heading());
        let body = banners[0].body.as_deref().unwrap_or("");
        assert_eq!(
            body.lines().count(),
            1,
            "{label}: at most one RedGreenPalette line per plot:\n{body}"
        );
        for sub in expected_substrings {
            assert!(
                body.starts_with(sub),
                "{label}: expected `{sub}` to open the banner body:\n{body}"
            );
        }
        // The shelf's scheme row does not apply to a colour that paints
        // names, so that line's remedy is in the chart's file and names the
        // key it is written under. A ramp's remedy is the shelf's scheme row.
        let paints_names = label.starts_with("categorical");
        let reason = shelf_scheme_reason(&spec, &app);
        assert_eq!(
            reason.is_some(),
            paints_names,
            "{label}: the shelf's scheme row applies only to a ramp: {reason:?}"
        );
        if paints_names {
            assert!(
                body.ends_with(
                    " with red-green colour blindness. Change one of them, or remove the \
                     custom colours (`colorRange`) from the chart's file to use Brightfield's \
                     default colours."
                ),
                "{label}:\n{body}"
            );
            for absent in ["shelf", "palette", "scheme"] {
                assert!(!body.contains(absent), "{label}: `{absent}` in:\n{body}");
            }
        } else {
            assert!(
                body.ends_with(
                    " with red-green colour blindness. Pick a colour-blind-safe palette in the \
                     chart shelf."
                ),
                "{label}:\n{body}"
            );
            assert!(!body.contains("colorRange"), "{label}:\n{body}");
        }
        for leaked in ["root", "plot `", "ΔE"] {
            assert!(!body.contains(leaked), "{label}: `{leaked}` in:\n{body}");
        }
    }
}

#[test]
fn defaults_harbour_own_diverging_smooth_ramps_and_turbo_raise_no_check() {
    let harbour_light: Vec<String> = ChartInk::LIGHT
        .categorical
        .iter()
        .map(|c| format!("\"{}\"", rgba_to_hex(*c)))
        .collect();
    let harbour_dark: Vec<String> = ChartInk::DARK
        .categorical
        .iter()
        .map(|c| format!("\"{}\"", rgba_to_hex(*c)))
        .collect();
    let own_div: Vec<String> = own_diverging_range()
        .iter()
        .map(|c| format!("\"{}\"", rgba_to_hex(*c)))
        .collect();

    let clean_cases = [
        (
            "default Harbour categorical",
            "fill: cat",
            String::new(),
        ),
        (
            "explicit Harbour light colorRange",
            "fill: cat",
            format!("colorRange: [{}]", harbour_light.join(", ")),
        ),
        (
            "explicit Harbour dark colorRange",
            "fill: cat",
            format!("colorRange: [{}]", harbour_dark.join(", ")),
        ),
        (
            "Brightfield own blue-red diverging pair",
            "fill: z",
            format!(
                "colorScale: diverging\ncolorRange: [{}]",
                own_div.join(", ")
            ),
        ),
        (
            "smooth 10-stop viridis-like sequential ramp",
            "fill: z",
            "colorRange: [\"#440154\", \"#482878\", \"#3e4989\", \"#31688e\", \"#26828e\", \"#1f9e89\", \"#35b779\", \"#6ece58\", \"#b5de2b\", \"#fde725\"]".to_string(),
        ),
        (
            "turbo stays offered and unchecked",
            "fill: z",
            "colorScheme: turbo".to_string(),
        ),
    ];

    for (label, fill_line, attrs) in clean_cases {
        let spec = format!(
            "data:\n  t:\n    - {{ x: 1, y: 1, z: -1, cat: A }}\n    - {{ x: 2, y: 2, z: 0, cat: B }}\n    - {{ x: 3, y: 3, z: 1, cat: C }}\nplot:\n  - mark: dot\n    data: {{ from: t }}\n    x: x\n    y: y\n    {fill_line}\n{attrs}\n"
        );
        let composed = compose_spec_str(&spec, None).expect("composes");
        assert!(
            composed.diagnostics.checks().is_empty(),
            "{label} must raise zero checks, got: {:?}",
            composed.diagnostics.checks()
        );
    }
}

// ---------------------------------------------------------------------------
// 3. Builder scale picker on zero-baseline axes
// ---------------------------------------------------------------------------

#[test]
fn shelf_scale_row_leaves_log_and_symlog_off_zero_baseline_value_axes() {
    let bar_y_spec = parse_spec(
        "data:\n  t:\n    - { cat: A, val: 10 }\nplot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: val\n",
        Format::Yaml,
    )
    .expect("parses")
    .spec;
    let plot = plot_at_path(&bar_y_spec, "root").expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("channels");
    let settings = ChannelSettings::of_plot_marked(
        &bar_y_spec,
        plot,
        "root",
        &channels,
        &brightfield_render::scale::ScaleSet::new(),
        &[MarkKind::BarY],
    );
    let y_scale = settings
        .rows(ShelfChannel::Y)
        .iter()
        .find(|r| r.name == SCALE_ROW)
        .expect("y scale row");
    assert_eq!(y_scale.value, "linear");
    assert!(
        !y_scale.steps(),
        "barY value axis offers linear only, so stepping is off at linear"
    );
    assert_eq!(y_scale.stepped(1), None);
    assert_eq!(y_scale.stepped(-1), None);

    // Histogram (rectY): y is linear-only, x (binned axis) still offers log and symlog.
    let hist_spec = parse_spec(
        "data:\n  t:\n    - { seq: 1 }\nplot:\n  - mark: rectY\n    data: { from: t }\n    x: { bin: seq }\n    y: { count: }\n",
        Format::Yaml,
    )
    .expect("parses")
    .spec;
    let hist_plot = plot_at_path(&hist_spec, "root").expect("plot");
    let hist_channels = ShelfChannels::of_plot(hist_plot).expect("channels");
    let hist_settings = ChannelSettings::of_plot_marked(
        &hist_spec,
        hist_plot,
        "root",
        &hist_channels,
        &brightfield_render::scale::ScaleSet::new(),
        &[MarkKind::RectY],
    );
    let hist_x = hist_settings
        .rows(ShelfChannel::X)
        .iter()
        .find(|r| r.name == SCALE_ROW)
        .expect("x scale row");
    let hist_y = hist_settings
        .rows(ShelfChannel::Y)
        .iter()
        .find(|r| r.name == SCALE_ROW)
        .expect("y scale row");
    assert!(hist_x.steps(), "histogram x-axis still steps to log/symlog");
    assert_eq!(
        hist_x.stepped(1),
        Some(SettingValue::Word("log".to_string()))
    );
    assert!(!hist_y.steps(), "histogram y-axis offers linear only");

    // Hand-written barY with yScale: log displays log as set and steps back to linear.
    let log_bar_spec = parse_spec(
        "data:\n  t:\n    - { cat: A, val: 10 }\nplot:\n  - mark: barY\n    data: { from: t }\n    x: cat\n    y: val\nyScale: log\n",
        Format::Yaml,
    )
    .expect("parses")
    .spec;
    let log_plot = plot_at_path(&log_bar_spec, "root").expect("plot");
    let log_channels = ShelfChannels::of_plot(log_plot).expect("channels");
    let log_settings = ChannelSettings::of_plot_marked(
        &log_bar_spec,
        log_plot,
        "root",
        &log_channels,
        &brightfield_render::scale::ScaleSet::new(),
        &[MarkKind::BarY],
    );
    let log_y = log_settings
        .rows(ShelfChannel::Y)
        .iter()
        .find(|r| r.name == SCALE_ROW)
        .expect("y scale row");
    assert_eq!(log_y.value, "log");
    assert!(log_y.set);
    assert!(log_y.steps());
    assert_eq!(
        log_y.stepped(-1),
        Some(SettingValue::Word("linear".to_string()))
    );
    assert_eq!(
        log_y.stepped(1),
        Some(SettingValue::Word("linear".to_string()))
    );
}

// ---------------------------------------------------------------------------
// 4. Live banner refresh on shelf edits & undo without re-raising advisories
// ---------------------------------------------------------------------------

#[test]
fn shelf_edits_and_undo_refresh_check_banners_without_reraising_dismissed_advisories() {
    let spec = r#"
data:
  t:
    - { cat: A, val: 15 }
    - { cat: B, val: 25 }
    - { cat: C, val: 35 }
plot:
  - mark: barY
    data: { from: t }
    x: cat
    y: val
    sort: { y: -x }
yScale: log
"#;
    let mut app = live_window_over(spec);
    let ctx = egui::Context::default();

    // Load raises both the amber advisory banner (for `sort`) and the blue
    // zero-baseline check banner (for `yScale: log`).
    assert!(
        app.notifications()
            .iter()
            .any(|n| n.severity == Severity::Warning),
        "expected amber advisory banner on load"
    );
    assert_eq!(check_banners(&app).len(), 1);
    assert_eq!(
        check_banners(&app)[0].title,
        CheckRule::ZeroBaseline.heading()
    );

    // Dismiss the amber advisory banner.
    assert!(app.dismiss_notification(NotificationId::new("spec-advisories")));
    assert!(
        !app.notifications()
            .iter()
            .any(|n| n.severity == Severity::Warning),
        "amber advisory banner should be dismissed"
    );

    // Step yScale back to linear through the shelf: clears the blue check banner
    // without re-raising the dismissed amber advisory banner.
    let edited = app.chart_doc_mut().set_axis_row(
        0,
        &RowEdit {
            channel: ShelfChannel::Y,
            row: SCALE_ROW,
            value: SettingValue::Word("linear".to_string()),
        },
    );
    assert!(edited, "set_axis_row should return yScale to linear");
    step_frame(&mut app, &ctx);
    assert!(
        check_banners(&app).is_empty(),
        "fixing yScale to linear must clear the zero-baseline check banner"
    );
    assert!(
        !app.notifications()
            .iter()
            .any(|n| n.severity == Severity::Warning),
        "dismissed advisory banner must not re-appear after a shelf edit"
    );

    // Type a zero-less range on the bar's value axis: allowed, updates chart,
    // and raises the blue zero-baseline check banner immediately.
    let ranged = app.chart_doc_mut().set_axis_row(
        0,
        &RowEdit {
            channel: ShelfChannel::Y,
            row: RANGE_ROW,
            value: SettingValue::Ends(Ends::new(10.0, 40.0).expect("valid ends")),
        },
    );
    assert!(ranged, "range row must accept zero-less ends on a bar axis");
    step_frame(&mut app, &ctx);
    let banners = check_banners(&app);
    assert_eq!(
        banners.len(),
        1,
        "typing a zero-less bar range must raise the check banner immediately"
    );
    assert_eq!(banners[0].title, CheckRule::ZeroBaseline.heading());
    assert!(
        banners[0]
            .body
            .as_deref()
            .unwrap_or("")
            .starts_with("This chart's vertical axis starts at 10 instead of 0"),
        "banner body: {:?}",
        banners[0].body
    );

    // Dismissing the check banner stays dismissed on a subsequent unchanged frame.
    let check_id = NotificationId::composite("spec-check", CheckRule::ZeroBaseline.id_suffix());
    assert!(app.dismiss_notification(check_id));
    step_frame(&mut app, &ctx);
    assert!(
        check_banners(&app).is_empty(),
        "a dismissed check banner must not re-appear when nothing changed"
    );

    // Undo restores linear with auto range; then breaking again re-raises the banner.
    assert!(app.chart_doc_mut().undo_shelf_edit().is_some());
    step_frame(&mut app, &ctx);
    assert!(check_banners(&app).is_empty());

    let ranged_again = app.chart_doc_mut().set_axis_row(
        0,
        &RowEdit {
            channel: ShelfChannel::Y,
            row: RANGE_ROW,
            value: SettingValue::Ends(Ends::new(12.0, 38.0).expect("valid ends")),
        },
    );
    assert!(ranged_again);
    step_frame(&mut app, &ctx);
    assert_eq!(
        check_banners(&app).len(),
        1,
        "re-introducing a zero-less range after clearing must raise the banner again"
    );

    // Undoing that edit clears the check banner immediately.
    assert!(app.chart_doc_mut().undo_shelf_edit().is_some());
    step_frame(&mut app, &ctx);
    assert!(
        check_banners(&app).is_empty(),
        "undoing a zero-less range must clear the check banner"
    );
    assert!(
        !app.notifications()
            .iter()
            .any(|n| n.severity == Severity::Warning),
        "dismissed advisory banner must stay dismissed across undo"
    );
}
