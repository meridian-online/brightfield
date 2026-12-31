//! **The frame a plot's axis, margin and shape settings give it has room for
//! what is drawn round it, and a pointer over an axis finds it where it stands.**
//!
//! Each arm composes a one-plot chart file, whole, and reads the frame, the axis
//! parts and the painted scene the window would show.

use crate::support::harness::said;
use brightfield_render::channel::Channel;
use brightfield_render::layout::ChartLayout;
use brightfield_shell::pipeline::{Composed, LiveDashboard, PlotHandle};

/// Eleven rows: `n` runs from 1 to 11, `lat` from 30 to 40, `five` is always 5,
/// `side` splits the rows in two and `place` names five of them.
const DOTS: &str = r#"
data:
  d:
    query: "SELECT i + 1 AS n, 30.0 + i AS lat, 5 AS five, i % 2 AS side, 'p' || CAST(i % 5 AS VARCHAR) AS place FROM range(11) t(i)"
DEFAULTS
plot:
  - mark: dot
    data: { from: d }
    x: X
    y: lat
MORE
width: 600
ATTRS
"#;

fn compose_str(spec: &str) -> Composed {
    LiveDashboard::load_str(spec, None)
        .expect("the spec loads")
        .present()
        .expect("the spec composes")
}

fn plot_of(x: &str, defaults: &str, attrs: &str) -> Composed {
    compose_str(
        &DOTS
            .replace("DEFAULTS", defaults)
            .replace("x: X", &format!("x: {x}"))
            .replace("MORE", "")
            .replace("ATTRS", attrs),
    )
}

fn dots(attrs: &str) -> Composed {
    plot_of("n", "", attrs)
}

fn split(attrs: &str) -> Composed {
    compose_str(
        &DOTS
            .replace("DEFAULTS", "")
            .replace("x: X", "x: n")
            .replace("MORE", "    fx: side")
            .replace("ATTRS", attrs),
    )
}

fn hero(composed: &Composed) -> &PlotHandle {
    &composed.plots[0]
}

fn frame(composed: &Composed) -> &ChartLayout {
    &hero(composed).layout
}

/// The margins drawn, left, right, top and bottom.
fn margins(composed: &Composed) -> [f64; 4] {
    let m = frame(composed).margins;
    [m.left, m.right, m.top, m.bottom]
}

fn points(composed: &Composed) -> Vec<(f64, f64)> {
    composed
        .scene
        .encoding()
        .path_data
        .chunks_exact(2)
        .map(|pair| {
            (
                f64::from(f32::from_bits(pair[0])),
                f64::from(f32::from_bits(pair[1])),
            )
        })
        .collect()
}

/// How long a unit of x is drawn over how long a unit of y is.
fn units(composed: &Composed) -> f64 {
    let unit = |channel, at: f64| {
        let scale = hero(composed).scales.get(channel).expect("a scale");
        (scale.map_f64(at + 1.0) - scale.map_f64(at)).abs()
    };
    unit(Channel::X, 4.0) / unit(Channel::Y, 34.0)
}

// ---------------------------------------------------------------------------
// Margins
// ---------------------------------------------------------------------------

/// **`margins` moves each side of the frame as the four keys it stands for do,
/// and of the two spellings the later in the file stands.**
#[test]
fn margins_set_together_move_each_side_of_the_frame() {
    let bare = "height: 300\nxLabel: null\nyLabel: null\n";
    let plain = margins(&dots(bare));
    let together = dots(&format!(
        "{bare}margins: {{ left: 91, right: 52, top: 43, bottom: 64 }}\n"
    ));
    assert_eq!(margins(&together), [91.0, 52.0, 43.0, 64.0]);
    assert_ne!(margins(&together), plain);
    let apart = dots(&format!(
        "{bare}marginLeft: 91\nmarginRight: 52\nmarginTop: 43\nmarginBottom: 64\n"
    ));
    assert_eq!(points(&together), points(&apart));
    let one = margins(&dots(&format!("{bare}margins: {{ right: 52 }}\n")));
    assert_eq!(one, [plain[0], 52.0, plain[2], plain[3]]);
    let left = |attrs: &str| margins(&dots(&format!("{bare}{attrs}")))[0];
    assert_eq!(left("margins: { left: 70 }\nmarginLeft: 90\n"), 90.0);
    assert_eq!(left("marginLeft: 90\nmargins: { left: 70 }\n"), 70.0);
}

/// **A plot's own margin stands over one `plotDefaults` gives it, whichever way
/// each is spelt.**
#[test]
fn a_plots_own_margin_stands_over_an_inherited_one_in_the_other_spelling() {
    let bare = "height: 300\nxLabel: null\nyLabel: null\n";
    let left = |defaults: &str, own: &str| {
        let composed = plot_of(
            "n",
            &format!("plotDefaults:\n  {defaults}\n"),
            &format!("{bare}{own}\n"),
        );
        margins(&composed)[0]
    };
    assert_eq!(left("margins: { left: 60 }", "marginLeft: 90"), 90.0);
    assert_eq!(left("marginLeft: 60", "margins: { left: 90 }"), 90.0);
    assert_eq!(
        left("margins: { left: 60 }", "margins: { right: 30 }"),
        40.0
    );
    assert_eq!(left("margins: { left: 60 }", "marginRight: 30"), 60.0);
    assert_eq!(left("marginLeft: 60", "margins: { right: 30 }"), 60.0);
}

// ---------------------------------------------------------------------------
// The shape of the frame
// ---------------------------------------------------------------------------

/// **An aspect ratio is held on the axes as drawn, their ends carried to zero
/// or to round values, a constant column's among them.**
#[test]
fn an_aspect_ratio_is_held_over_the_ends_the_axes_are_carried_to() {
    for ends in [
        "xZero: true\n",
        "yZero: true\n",
        "xNice: true\nyNice: true\nxTicks: 3\n",
        "yZero: true\nyNice: true\n",
        "xZero: true\nxDomain: [2, 9]\n",
    ] {
        let shaped = dots(&format!("aspectRatio: 1\n{ends}"));
        assert!(
            (units(&shaped) - 1.0).abs() < 1e-6,
            "{ends}{}",
            units(&shaped)
        );
    }
    let constant = plot_of("five", "", "aspectRatio: 1\nxZero: true\n");
    assert!(
        (units(&constant) - 1.0).abs() < 1e-6,
        "{}",
        units(&constant)
    );
    assert!(said(&constant).is_empty(), "{:?}", said(&constant));
}

/// The lines of the heading painted: its runs are the largest text of the chart.
fn heading_runs(composed: &Composed) -> usize {
    let encoding = composed.scene.encoding();
    encoding
        .resources
        .glyph_runs
        .iter()
        .filter(|run| run.font_size == brightfield_render::text::HEADING_SIZE)
        .count()
}

/// **A chart an aspect ratio makes narrower sets its heading over the width of
/// the tile, in the room kept for it.**
#[test]
fn a_heading_over_a_chart_made_narrower_stays_in_the_room_kept_for_it() {
    let title = "title: The latitude of eleven places in the order read\n";
    let plain = dots(title);
    assert_eq!(heading_runs(&plain), 1);
    let shaped = dots(&format!("{title}aspectRatio: 0.3\n"));
    let narrow = frame(&shaped).plot_width();
    assert!(narrow < 0.5 * frame(&plain).plot_width(), "{narrow}");
    assert_eq!(heading_runs(&shaped), 1, "the heading is set in the tile");
    let held = hero(&shaped).title_box.expect("the heading has a box");
    assert!(held.y1 <= frame(&shaped).plot_y_start(), "{held:?}");
}

/// **A short chart with its x axis above, or on both sides of a row of small
/// charts, keeps its x title.**
#[test]
fn a_short_chart_with_its_x_axis_above_keeps_its_x_title() {
    let titled = |composed: &Composed| hero(composed).axes.x.expect("an x axis").title.is_some();
    let above = dots("height: 70\nxAxis: top\nmargins: { top: 30, bottom: 0 }\n");
    assert!(titled(&above));
    assert!(titled(&split("height: 105\nxAxis: both\n")));
}

/// **An x title dropped for the names of a short chart's rows leaves no room
/// behind it above the plot.**
#[test]
fn a_dropped_x_title_leaves_no_room_above_the_plot() {
    let rows = |attrs: &str| {
        let spec = DOTS
            .replace("DEFAULTS", "")
            .replace("x: X", "x: n")
            .replace("y: lat", "y: place")
            .replace("MORE", "")
            .replace("ATTRS", &format!("height: 80\nxAxis: top\n{attrs}"));
        compose_str(&spec)
    };
    let dropped = rows("");
    assert!(hero(&dropped).axes.x.expect("an x axis").title.is_none());
    assert_eq!(hero(&dropped).y_tick_label_boxes.len(), 5);
    assert_eq!(margins(&dropped), margins(&rows("xLabel: null\n")));
}

// ---------------------------------------------------------------------------
// Rows past an end
// ---------------------------------------------------------------------------

/// The lowest and highest points of the triangle beside the count at the left
/// end of x.
fn left_count(composed: &Composed) -> (f64, f64) {
    let layout = frame(composed);
    let base = layout.plot_x_start() + 6.0;
    points(composed)
        .into_iter()
        .filter(|(x, y)| (x - base).abs() < 1e-3 && *y > layout.plot_y_end())
        .fold((f64::MAX, f64::MIN), |(lo, hi), (_, y)| {
            (lo.min(y), hi.max(y))
        })
}

/// **The count of the rows past an end of x stands below its tick labels, a
/// longer tick having moved them down, and inside the chart.**
#[test]
fn a_count_of_rows_past_an_end_stands_clear_of_moved_labels() {
    for attrs in [
        "",
        "xTickSize: 20\n",
        "xTickPadding: 24\n",
        "xTickSize: 20\nxLabel: null\n",
        "xTickRotate: -90\nxLabel: null\nmarginBottom: 80\n",
    ] {
        let drawn = dots(&format!("height: 300\nxDomain: [3, 9]\n{attrs}"));
        let labels = hero(&drawn).axes.x.expect("an x axis").labels;
        let (top, foot) = left_count(&drawn);
        assert!(top >= labels.expect("labels").y1 - 1.0, "{attrs}{top}");
        assert!(foot <= frame(&drawn).height, "{attrs}{foot}");
    }
}

/// **The count of the rows past an end of x stays in the title's row where
/// turned labels or a corner anchor put that row lower.**
#[test]
fn a_count_of_rows_past_an_end_shares_the_row_of_a_title_put_lower() {
    for attrs in [
        "xTickRotate: -45\nmarginBottom: 80\n",
        "xTickRotate: -90\nmarginBottom: 90\n",
        "xLabelAnchor: left\nmarginBottom: 60\n",
        "xLabelAnchor: right\nmarginBottom: 60\n",
    ] {
        let drawn = dots(&format!("height: 300\nxDomain: [3, 9]\n{attrs}"));
        let axis = hero(&drawn).axes.x.expect("an x axis");
        let (title, labels) = (axis.title.expect("a title"), axis.labels.expect("labels"));
        let (top, foot) = left_count(&drawn);
        assert!(top >= labels.y1 - 1.0, "{attrs}{top} {labels:?}");
        assert!(
            top >= title.y0 && foot <= title.y1,
            "{attrs}{top} {foot} {title:?}"
        );
    }
}

/// **The count of the rows past an end of x stands above the notice of a sampled
/// chart, whichever settings the axis has, on whichever side it stands, and on a
/// short chart.**
#[test]
fn a_count_of_rows_past_an_end_stands_above_the_sampling_notice() {
    use brightfield_render::sample_notice::NOTICE_BAND;
    use brightfield_sql::ir::SampleRate;

    let dir = tempfile::tempdir().expect("a folder");
    for (height, attrs) in [
        (300, ""),
        (300, "xTickSize: 20\nmargins: { bottom: 20 }\n"),
        (
            300,
            "xTickSize: 20\nxLabel: null\nmargins: { bottom: 20 }\n",
        ),
        (300, "xTickPadding: 24\nmargins: { bottom: 0 }\n"),
        (300, "xTickRotate: -45\nmarginBottom: 80\n"),
        (300, "margins: { bottom: 0 }\n"),
        (300, "xLabel: null\nmargins: { bottom: 0 }\n"),
        (300, "xAxis: top\nmargins: { bottom: 0 }\n"),
        (300, "xAxis: null\nmargins: { bottom: 0 }\n"),
        (100, ""),
    ] {
        let spec = DOTS
            .replace("DEFAULTS", "")
            .replace("x: X", "x: n")
            .replace("range(11)", "range(400)")
            .replace("MORE", "")
            .replace(
                "ATTRS",
                &format!("height: {height}\nxDomain: [30, 90]\n{attrs}"),
            );
        let path = dir.path().join("sampled.yaml");
        std::fs::write(&path, spec).expect("the file is written");
        let rate = SampleRate::from_exponent(1).expect("a rate");
        let path = path.to_str().expect("a readable path");
        let drawn = brightfield_shell::pipeline::compose_spec_sampled(path, Some(rate))
            .expect("the spec composes");
        assert!(hero(&drawn).sample.is_some());
        let (_, foot) = left_count(&drawn);
        let notice = frame(&drawn).height - NOTICE_BAND;
        assert!(
            foot > 0.0 && foot <= notice,
            "{height} {attrs}{foot} {notice}"
        );
    }
}

/// **A title at one end of the row its counts share stands between them.**
#[test]
fn a_title_at_an_end_of_x_stands_between_the_counts_of_rows_past_its_ends() {
    let label = "xLabel: the place of each row in the order the eleven were read from the file\n";
    for (width, anchor) in [(600, "left"), (600, "right"), (300, "left"), (300, "right")] {
        let spec = DOTS
            .replace("DEFAULTS", "")
            .replace("x: X", "x: n")
            .replace("MORE", "")
            .replace("width: 600", &format!("width: {width}"))
            .replace(
                "ATTRS",
                &format!("height: 300\nxDomain: [3, 9]\n{label}xLabelAnchor: {anchor}\n"),
            );
        let drawn = compose_str(&spec);
        let title = hero(&drawn).axes.x.expect("an x axis").title;
        let title = title.expect("the title is drawn");
        let layout = frame(&drawn);
        // Each count is a triangle, a gap and a figure.
        let count = 6.0 + 3.0 + 5.0;
        assert!(
            title.x0 >= layout.plot_x_start() + count && title.x1 <= layout.plot_x_end() - count,
            "{anchor} at {width}: {title:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The parts reported
// ---------------------------------------------------------------------------

/// **The boxes of the y tick labels are those drawn, wherever the axis stands
/// and however many ticks it asks for.**
#[test]
fn the_y_tick_label_boxes_are_the_labels_drawn() {
    let plain = hero(&dots("height: 300\n")).y_tick_label_boxes.len();
    let more = dots("height: 300\nyTicks: 12\n");
    assert!(hero(&more).y_tick_label_boxes.len() > plain);
    for attrs in [
        "",
        "yTicks: 12\n",
        "yTicks: [31, 36]\n",
        "yAxis: right\n",
        "yAxis: right\nyTicks: 12\n",
        "yTickSize: 9\n",
        "yTickRotate: 40\n",
    ] {
        let drawn = dots(&format!("height: 300\n{attrs}"));
        let boxes = &hero(&drawn).y_tick_label_boxes;
        let labels = hero(&drawn).axes.y.expect("a y axis").labels;
        let held = boxes
            .iter()
            .map(|(_, held)| *held)
            .reduce(|a, b| a.union(b))
            .unwrap_or_else(|| panic!("`{attrs}` reports no boxes"));
        let labels = labels.expect("labels");
        for (ours, theirs) in [
            (held.x0, labels.x0),
            (held.x1, labels.x1),
            (held.y0, labels.y0),
            (held.y1, labels.y1),
        ] {
            assert!(
                (ours - theirs).abs() < 0.01,
                "`{attrs}`: {held:?} {labels:?}"
            );
        }
    }
    let listed = dots("height: 300\nyAxis: right\nyTicks: [31, 36]\n");
    let texts: Vec<&str> = hero(&listed)
        .y_tick_label_boxes
        .iter()
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(texts, ["31", "36"]);
}

/// **A pointer over a part of an axis tints that part and marks the side the
/// axis stands on, and its tooltip keeps off the marks.**
#[test]
fn the_hover_over_an_axis_is_drawn_on_the_side_it_stands() {
    use brightfield_shell::app::{ChartDoc, CHART};
    use brightfield_shell::chart_item::ChartItem;
    use brightfield_shell::design::Mode;
    use brightfield_workbench::{Item, ItemCtx, PaneKey};

    for (attrs, channel) in [
        ("xAxis: top\n", Channel::X),
        ("xAxis: bottom\n", Channel::X),
        ("yAxis: right\n", Channel::Y),
        ("yAxis: left\n", Channel::Y),
    ] {
        let mut doc = ChartDoc::headless(dots(&format!("height: 300\n{attrs}")));
        let mut item = ChartItem::new();
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let mut frame = |doc: &mut ChartDoc, events: Vec<egui::Event>| {
            doc.axis_targets_live = true;
            doc.hero_pane = Some(screen);
            let mut requests = Vec::new();
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(raw, |ui| {
                let key = PaneKey::new(CHART);
                let tile = egui_tiles::TileId::from_u64(1);
                let mut cx = ItemCtx::new(Mode::Light, key, tile, false, &mut requests);
                Item::ui(&mut item, doc, ui, &mut cx);
            });
        };
        for _ in 0..3 {
            frame(&mut doc, Vec::new());
        }
        let raster = doc.raster_rect.expect("the chart is placed").min;
        let plot = &doc.composed.plots[0];
        let area = plot.data_area();
        let data = egui::Rect::from_min_size(
            raster + egui::vec2(area.x as f32, area.y as f32),
            egui::vec2(area.width as f32, area.height as f32),
        );
        let axis = match channel {
            Channel::X => plot.axes.x,
            _ => plot.axes.y,
        }
        .expect("the axis is drawn");
        let (left, top) = (plot.rect.x, plot.rect.y);
        let on_screen = |r: kurbo::Rect| {
            let at = |x: f64, y: f64| raster + egui::vec2((left + x) as f32, (top + y) as f32);
            egui::Rect::from_min_max(at(r.x0, r.y0), at(r.x1, r.y1))
        };
        let parts = [axis.title.expect("a title"), axis.labels.expect("labels")];
        for part in parts.map(on_screen) {
            for _ in 0..3 {
                frame(&mut doc, vec![egui::Event::PointerMoved(part.center())]);
            }
            let hovered = doc.axis_chrome.hovered.clone();
            let hovered = hovered.unwrap_or_else(|| panic!("`{attrs}` draws no hover"));
            assert_eq!(hovered.channel, channel);
            assert!(
                (hovered.tint.center() - part.center()).length() < 1.0,
                "`{attrs}`: {:?} over {part:?}",
                hovered.tint
            );
            let (bar, edge) = match attrs.trim() {
                "xAxis: top" => (hovered.bar.bottom(), data.top()),
                "xAxis: bottom" => (hovered.bar.top(), data.bottom()),
                "yAxis: right" => (hovered.bar.left(), data.right()),
                _ => (hovered.bar.right(), data.left()),
            };
            assert!((bar - edge).abs() < 0.5, "`{attrs}`: {:?}", hovered.bar);
            let over = hovered.tooltip.intersect(data);
            assert!(
                over.width() <= 0.01 || over.height() <= 0.01,
                "`{attrs}`: {:?} over {data:?}",
                hovered.tooltip
            );
        }
    }
}
