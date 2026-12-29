//! Multi-chart dashboard layout bounding-box regressions at `1440x900` across
//! Light and Dark modes: Epoch AI Models, Online Retail II, and a five-view
//! authored airports dashboard.
//!
//! Asserts directly against the renderer's planned bounding boxes carried on
//! each composed [`PlotHandle`]:
//! - zero intersection between rotated Y-axis titles and chart headlines;
//! - zero collision and a positive horizontal gap between adjacent headlines in
//!   horizontal concats;
//! - zero vertical or 2D overlap between adjacent Y-axis category labels and
//!   bar count / crossfilter `X / Y` fraction labels in 8-row horizontal bar
//!   charts;
//! - no raw expression or scientific-notation region label overprinting scatter
//!   points on Epoch AI Models.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use brightfield_engine::coordinator::Interaction;
use brightfield_engine::SqlPredicate;
use brightfield_protocol::layout::Flow;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::PlotHandle;
use brightfield_shell::regions::{place_names, qualifying_layer};
use brightfield_shell::starts;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::analysis::ComponentPath;
use brightfield_sql::ir::ScalarValue;
use kurbo::Rect;

use crate::support::agent_protocol;
use crate::support::harness::runner;
use crate::support::shipped_protocol;

static CONFIG: Mutex<()> = Mutex::new(());

#[must_use = "the scratch config directory is held for the guard's lifetime"]
fn scratch_config(name: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let held = CONFIG.lock().unwrap_or_else(PoisonError::into_inner);
    agent_protocol::arc_stores();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("dashboard_layout_bounds")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch config dir");
    std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &dir);
    (held, dir)
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

fn harness_over(
    boot: Boot,
    mode: Mode,
    size: egui::Vec2,
) -> egui_kittest::Harness<'static, MeridianApp> {
    let app = MeridianApp::headless_with_layout(boot, default_layout(), mode)
        .running_with(Some(runner()));
    let mut harness = egui_kittest::Harness::builder()
        .with_size(size)
        .build_ui_state(
            |ui, app: &mut MeridianApp| {
                app.draw(ui);
            },
            app,
        );
    for _ in 0..4 {
        harness.step();
    }
    harness
}

fn settle_regions(harness: &mut egui_kittest::Harness<'static, MeridianApp>) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while harness.state().chart_doc().regions_pending() {
        assert!(Instant::now() < deadline, "regions worker did not finish");
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    harness.step();
}

fn assert_plot_titles_clear_y_axis_titles(context: &str, plots: &[PlotHandle]) {
    let mut checked = 0usize;
    for (idx, plot) in plots.iter().enumerate() {
        if let (Some(heading), Some(y_title)) =
            (plot.title_box, plot.axes.y.and_then(|axis| axis.title))
        {
            checked += 1;
            assert!(
                !rects_intersect(heading, y_title) && y_title.y0 >= heading.y1 - 1e-6,
                "{context}: plot {idx} ({}) y-axis title {y_title:?} intersected heading {heading:?}",
                plot.path
            );
        }
    }
    assert!(
        checked > 0,
        "{context}: expected at least one titled plot with a y-axis title"
    );
}

fn assert_adjacent_headings_clear(context: &str, plots: &[PlotHandle]) {
    let page_headings: Vec<(usize, &str, Rect, Rect)> = plots
        .iter()
        .enumerate()
        .filter_map(|(idx, plot)| {
            let local = plot.title_box?;
            let page = Rect::new(
                plot.rect.x + local.x0,
                plot.rect.y + local.y0,
                plot.rect.x + local.x1,
                plot.rect.y + local.y1,
            );
            let tile = Rect::new(
                plot.rect.x,
                plot.rect.y,
                plot.rect.x + plot.rect.width,
                plot.rect.y + plot.rect.height,
            );
            Some((idx, plot.path.as_str(), page, tile))
        })
        .collect();

    for i in 0..page_headings.len() {
        for j in (i + 1)..page_headings.len() {
            let (ia, pa_path, ha, ta) = page_headings[i];
            let (ib, pb_path, hb, tb) = page_headings[j];
            assert!(
                !rects_intersect(ha, hb),
                "{context}: headings of plot {ia} ({pa_path}) {ha:?} and plot {ib} ({pb_path}) {hb:?} intersected"
            );
            let same_band = ha.y0 < hb.y1 && hb.y0 < ha.y1;
            if same_band && ta.x1 <= tb.x0 + 1.0 {
                let gap = hb.x0 - ha.x1;
                assert!(
                    gap >= 6.0,
                    "{context}: horizontal gap between plot {ia} ({pa_path}) {ha:?} and plot {ib} ({pb_path}) {hb:?} was only {gap:.1}px"
                );
            } else if same_band && tb.x1 <= ta.x0 + 1.0 {
                let gap = ha.x0 - hb.x1;
                assert!(
                    gap >= 6.0,
                    "{context}: horizontal gap between plot {ib} ({pb_path}) {hb:?} and plot {ia} ({pa_path}) {ha:?} was only {gap:.1}px"
                );
            }
        }
    }
}

fn assert_barx_labels_non_overlapping(
    context: &str,
    plot: &PlotHandle,
    require_all_rows: Option<usize>,
) {
    if let Some(expected) = require_all_rows {
        assert_eq!(
            plot.y_tick_label_boxes.len(),
            expected,
            "{context}: expected {expected} y-axis category labels on {}, got {:?}",
            plot.path,
            plot.y_tick_label_boxes
                .iter()
                .map(|(t, _)| t)
                .collect::<Vec<_>>()
        );
    } else {
        assert!(
            !plot.y_tick_label_boxes.is_empty(),
            "{context}: expected at least one y-axis category label on {}",
            plot.path
        );
    }
    for i in 0..plot.y_tick_label_boxes.len() {
        for j in (i + 1)..plot.y_tick_label_boxes.len() {
            let (la, a) = &plot.y_tick_label_boxes[i];
            let (lb, b) = &plot.y_tick_label_boxes[j];
            assert!(
                !(a.y0 < b.y1 && b.y0 < a.y1),
                "{context}: y-axis category labels {la:?} ({a:?}) and {lb:?} ({b:?}) overlapped vertically"
            );
        }
    }

    if let Some(expected) = require_all_rows {
        assert_eq!(
            plot.bar_label_boxes.len(),
            expected,
            "{context}: expected {expected} bar count labels on {}, got {:?}",
            plot.path,
            plot.bar_label_boxes
                .iter()
                .map(|(t, _)| t)
                .collect::<Vec<_>>()
        );
    } else {
        assert!(
            !plot.bar_label_boxes.is_empty(),
            "{context}: expected at least one bar count label on {}",
            plot.path
        );
    }
    for i in 0..plot.bar_label_boxes.len() {
        for j in (i + 1)..plot.bar_label_boxes.len() {
            let (la, a) = &plot.bar_label_boxes[i];
            let (lb, b) = &plot.bar_label_boxes[j];
            assert!(
                !rects_intersect(*a, *b),
                "{context}: bar labels {la:?} ({a:?}) and {lb:?} ({b:?}) overlapped"
            );
        }
    }
}

fn assert_eight_row_barx_labels_clear(context: &str, plot: &PlotHandle) {
    assert_barx_labels_non_overlapping(context, plot, Some(8));
}

#[test]
fn epoch_ai_models_layout_and_regions_at_1440x900() {
    let (_guard, _) = scratch_config("epoch_ai_models");
    let start = starts::find(starts::EPOCH_AI_MODELS).expect("epoch start");
    for mode in [Mode::Light, Mode::Dark] {
        let boot = shipped_protocol::boot_start(start).expect("boot epoch offline");
        let mut harness = harness_over(boot, mode, egui::vec2(1440.0, 900.0));
        settle_regions(&mut harness);

        assert!(
            !harness.state().split_is_open(),
            "epoch-ai-models {mode:?}: gallery start should open full-width by default"
        );
        for view in ["full_width", "split"] {
            let ctx = format!("epoch-ai-models {mode:?} {view}");
            {
                let doc = harness.state().chart_doc();
                let plots = &doc.composed.plots;
                assert_eq!(plots.len(), 6, "{ctx}: expected 6 plots");
                assert_plot_titles_clear_y_axis_titles(&ctx, plots);
                assert_adjacent_headings_clear(&ctx, plots);

                // Plot 0: scatter plot with long Y-axis title.
                assert!(
                    plots[0].axes.y.and_then(|y| y.title).is_some(),
                    "{ctx}: scatter plot y-axis title missing"
                );
                // Plot 5: First-listed domain (top eight) horizontal bar chart.
                assert_eight_row_barx_labels_clear(&ctx, &plots[5]);

                // Regions overlay on the scatter plot must never paint raw
                // scientific-notation or axis-sibling expressions over dots.
                let live = doc.live_dashboard().expect("live epoch dashboard");
                if let Some(scatter) = plots
                    .iter()
                    .find(|p| qualifying_layer(live.spec(), &p.path).is_some())
                {
                    if let Some(regions) = live.regions().drawn_on(scatter) {
                        for placed in place_names(scatter, regions) {
                            let t = placed.text.as_str();
                            assert!(
                                !t.contains("training_compute_flop")
                                    && !t.contains("e+")
                                    && !t.contains("e-")
                                    && !t.contains('='),
                                "{ctx}: raw expression region label {t:?} overprinted scatter points"
                            );
                        }
                    }
                }
            }

            if view == "full_width" {
                harness.state().open_queue().ask_verb("split-canvas");
                for _ in 0..4 {
                    harness.step();
                }
                assert!(
                    harness.state().split_is_open(),
                    "epoch-ai-models {mode:?}: split-canvas should open split view"
                );
                settle_regions(&mut harness);
            }
        }
    }
}

#[test]
fn online_retail_ii_layout_and_crossfilter_fractions_at_1440x900() {
    let (_guard, _) = scratch_config("online_retail_ii");
    let start = starts::find(starts::ONLINE_RETAIL).expect("retail start");
    for mode in [Mode::Light, Mode::Dark] {
        let boot = shipped_protocol::boot_start(start).expect("boot retail offline");
        let mut harness = harness_over(boot, mode, egui::vec2(1440.0, 900.0));

        // 1. Default full-width view at rest.
        assert!(
            !harness.state().split_is_open(),
            "online-retail-ii {mode:?}: gallery start should open full-width by default"
        );
        {
            let ctx = format!("online-retail-ii {mode:?} full_width rest");
            let plots = &harness.state().chart_doc().composed.plots;
            assert_eq!(plots.len(), 5, "{ctx}: expected 5 plots");
            assert_plot_titles_clear_y_axis_titles(&ctx, plots);
            assert_adjacent_headings_clear(&ctx, plots);
            // Plot 2: Orders, by country (top eight).
            assert_eight_row_barx_labels_clear(&ctx, &plots[2]);
            // Plot 4: How sure 'new' and 'returning' are... with `customer record` yLabel.
            assert!(
                plots[4].axes.y.and_then(|y| y.title).is_some(),
                "{ctx}: customer record y-axis title missing"
            );
        }

        // 2. Active crossfilter selection producing `X / Y` fractions on
        //    `Orders, by country (top eight)`.
        let applied = harness
            .state_mut()
            .chart_doc_mut()
            .apply_interaction(Interaction::Select {
                name: "sel".to_string(),
                contributor: ComponentPath("root/hconcat[0]/vconcat[0]".to_string()),
                predicate: SqlPredicate::Interval {
                    column: "month_number".to_string(),
                    lo: ScalarValue::Float(12.0),
                    hi: ScalarValue::Float(20.0),
                    meta: None,
                },
            });
        assert!(applied, "crossfilter selection did not apply");
        harness.step();
        {
            let ctx = format!("online-retail-ii {mode:?} full_width crossfiltered");
            let plots = &harness.state().chart_doc().composed.plots;
            assert_plot_titles_clear_y_axis_titles(&ctx, plots);
            assert_adjacent_headings_clear(&ctx, plots);
            assert_eight_row_barx_labels_clear(&ctx, &plots[2]);
            assert!(
                plots[2]
                    .bar_label_boxes
                    .iter()
                    .all(|(text, _)| text.contains(" / ")),
                "{ctx}: expected crossfilter X / Y fractions on Orders, by country, got {:?}",
                plots[2]
                    .bar_label_boxes
                    .iter()
                    .map(|(t, _)| t)
                    .collect::<Vec<_>>()
            );
        }

        // 3. Split view beside the live Data Grid.
        harness.state().open_queue().ask_verb("split-canvas");
        for _ in 0..4 {
            harness.step();
        }
        assert!(
            harness.state().split_is_open(),
            "online-retail-ii {mode:?}: split-canvas should open split view"
        );
        {
            let ctx = format!("online-retail-ii {mode:?} split crossfiltered");
            let plots = &harness.state().chart_doc().composed.plots;
            assert_plot_titles_clear_y_axis_titles(&ctx, plots);
            assert_adjacent_headings_clear(&ctx, plots);
            assert_eight_row_barx_labels_clear(&ctx, &plots[2]);
        }
    }
}

fn write_five_view_airports_dashboard(dir: &std::path::Path) -> PathBuf {
    let csv_path = dir.join("airports.csv");
    let mut csv = String::from("longitude,latitude,country,iata_status,timezone_status,altitude\n");
    let countries = [
        ("United States", -98.0, 39.0, 28),
        ("Canada", -106.0, 56.0, 14),
        ("Germany", 10.4, 51.1, 11),
        ("Australia", 133.7, -25.2, 10),
        ("Brazil", -51.9, -14.2, 9),
        ("France", 2.2, 46.2, 8),
        ("United Kingdom", -2.5, 54.0, 7),
        ("Japan", 138.2, 36.2, 6),
        ("India", 78.9, 20.6, 4),
    ];
    let iata_states = ["present", "missing", "regional"];
    let tz_states = ["iana_named", "offset_only", "missing_tz"];
    let mut seq = 0usize;
    for &(country, lon, lat, count) in &countries {
        for k in 0..count {
            let jx = ((seq % 7) as f64 - 3.0) * 1.1;
            let jy = ((k % 5) as f64 - 2.0) * 0.9;
            let iata = iata_states[seq % iata_states.len()];
            let tz = tz_states[(seq + k) % tz_states.len()];
            let alt = 100 + ((seq * 137) % 4500);
            csv.push_str(&format!(
                "{:.2},{:.2},{country},{iata},{tz},{alt}\n",
                lon + jx,
                lat + jy
            ));
            seq += 1;
        }
    }
    std::fs::write(&csv_path, csv).expect("write airports csv");

    let spec_path = dir.join("airports_dashboard.yaml");
    let spec = format!(
        r##"meta:
  title: "Global airports: coverage, IATA codes, and timezone completeness"
params:
  sel: {{ select: crossfilter }}
data:
  airports: {{ file: "{}" }}
vconcat:
  - hconcat:
      - plot:
          - mark: dot
            data: {{ from: airports }}
            x: longitude
            y: latitude
            fill: "#b7b3ae"
          - mark: dot
            data: {{ from: airports, filterBy: $sel }}
            x: longitude
            y: latitude
          - select: intervalXY
            as: $sel
        title: "Global airport locations: latitude against longitude across nine sampled countries and timezones"
        xLabel: longitude
        yLabel: latitude
        width: 520
        height: 300
      - plot:
          - mark: barX
            data: {{ from: airports, filterBy: $sel }}
            x: {{ count: }}
            y: iata_status
            label: count
          - select: toggleY
            as: $sel
        title: "IATA code"
        yLabel: iata_status
        width: 300
        height: 300
        marginLeft: 110
  - hconcat:
      - plot:
          - mark: barX
            data: {{ from: airports }}
            x: {{ count: }}
            y: country
            sort: {{ y: -x, limit: 8 }}
            label: count
          - select: toggleY
            as: $sel
          - select: highlight
            by: $sel
        title: "Airports, by country (top eight)"
        yLabel: country
        width: 300
        height: 170
        marginLeft: 130
      - plot:
          - mark: barX
            data: {{ from: airports, filterBy: $sel }}
            x: {{ count: }}
            y: timezone_status
            label: count
        title: "Timezone completeness among airports selected: named IANA zone versus fallback"
        yLabel: timezone_status
        width: 280
        height: 170
        marginLeft: 120
      - plot:
          - mark: rectY
            data: {{ from: airports, filterBy: $sel }}
            x: {{ bin: altitude }}
            y: {{ count: }}
          - select: intervalX
            as: $sel
        title: "Elevation distribution"
        xLabel: altitude (ft)
        yLabel: airports
        width: 240
        height: 170
"##,
        csv_path.display()
    );
    std::fs::write(&spec_path, spec).expect("write airports spec");
    spec_path
}

#[test]
fn five_view_airports_dashboard_layout_at_1440x900_and_narrow_width() {
    let (_guard, dir) = scratch_config("five_view_airports");
    let spec_path = write_five_view_airports_dashboard(&dir);
    let spec_str = spec_path.to_str().expect("utf-8 spec path");

    for mode in [Mode::Light, Mode::Dark] {
        for (tag, size, require_all_eight) in [
            ("1440x900", egui::vec2(1440.0, 900.0), Some(8)),
            ("1040x760_chart_820", egui::vec2(1040.0, 760.0), Some(8)),
            // The smallest window: the country bars may drop rows there, and still name one.
            (
                "960x640_smallest",
                egui::Vec2::from(brightfield_workbench::MIN_WINDOW_SIZE),
                None,
            ),
        ] {
            let boot = Boot::open(spec_str, Flow::Vertical, None).expect("open airports spec");
            let harness = harness_over(boot, mode, size);
            let ctx = format!("five-view airports {mode:?} {tag}");
            let plots = &harness.state().chart_doc().composed.plots;
            assert_eq!(plots.len(), 5, "{ctx}: expected 5 views");

            assert_plot_titles_clear_y_axis_titles(&ctx, plots);
            assert_adjacent_headings_clear(&ctx, plots);
            // Plot 2: 8-row Airports, by country (top eight).
            assert_barx_labels_non_overlapping(&ctx, &plots[2], require_all_eight);
            // Plot 3: timezone_status bar chart with `selected:` in its wrapped headline.
            assert!(
                plots[3].axes.y.and_then(|y| y.title).is_some(),
                "{ctx}: timezone_status y-axis title missing"
            );
        }
    }
}
