//! A click or a drag on a legend that names a selection with `as:`: what it
//! publishes, what the legend's own plot and a second view then draw, which
//! rows of the legend dim, and what takes it all away again.

use crate::support::picks::{On, Stage, PLAIN, SHIFT};
use brightfield_shell::legend::{LegendPart, LegendSpec};
use brightfield_spec::vocab::LegendChannel;

const DATA: &str = "data:\n  t:\n  \
    - { kind: a, year: 2024, n: 4, v: 10 }\n  \
    - { kind: a, year: 2025, n: 6, v: 30 }\n  \
    - { kind: b, year: 2024, n: 8, v: 50 }\n  \
    - { kind: b, year: 2025, n: 2, v: 70 }\n  \
    - { kind: c, year: 2024, n: 5, v: 90 }\n";

/// A plot holding `left`'s items and `keys`, beside dots over the same rows
/// that `$pick` filters. The dots' mark comes last.
fn beside(params: &str, left: &str, keys: &str) -> String {
    format!(
        "{params}{DATA}hconcat:\n- width: 420\n  height: 300\n{keys}  plot:\n{left}\
         - width: 300\n  height: 300\n  plot:\n  \
         - {{ mark: dot, data: {{ from: t, filterBy: $pick }}, x: year, y: n }}\n"
    )
}

/// The colour each row of legend `legend` wears, in order.
fn swatches(stage: &Stage, legend: usize) -> Vec<[f32; 4]> {
    match &stage.legends()[legend].legend.spec {
        LegendSpec::Categorical { entries } => entries.iter().map(|e| e.colour).collect(),
        other => panic!("a list of names, not {other:?}"),
    }
}

/// The two ends of the one range `held` holds on `column`.
fn ends(held: &[String], column: &str) -> (f64, f64) {
    let [clause] = held else {
        panic!("one clause, not {held:?}");
    };
    let after = |sign: &str| {
        let from = clause
            .find(&format!("\"{column}\" {sign} "))
            .unwrap_or_else(|| panic!("a range on {column}: {clause}"));
        let rest = &clause[from + column.len() + sign.len() + 4..];
        let end = rest.find([' ', ')']).unwrap_or(rest.len());
        rest[..end].parse::<f64>().expect("a number")
    };
    (after(">="), after("<="))
}

/// The plot's own mark is filtered by its own legend, on the fill and on the
/// stroke. Under `colorDomain: Fixed` the legend goes on listing each name of
/// the first composition, in the same order and colours, with those not chosen
/// dimmed, and Shift adds a second.
#[test]
fn a_plot_filtered_by_its_own_legend_keeps_the_names_it_has_not_chosen() {
    let filled = "  - { mark: dot, data: { from: t, filterBy: $pick }, x: year, y: n, fill: kind, r: 6 }\n  \
                    - { legend: color, as: $pick }\n";
    let stroked =
        "  - { mark: line, data: { from: t, filterBy: $pick }, x: year, y: n, stroke: kind }\n  \
                     - { legend: color, as: $pick }\n";
    for (case, left) in [("fill", filled), ("stroke", stroked)] {
        let mut stage = Stage::open(&beside(
            "params:\n  pick: { select: crossfilter }\n",
            left,
            "  colorDomain: Fixed\n",
        ));
        let (own, dots) = (0, 1);
        assert_eq!(stage.legends().len(), 1, "{case}");
        assert_eq!(stage.legend_labels(0), ["a", "b", "c"], "{case}");
        assert_eq!(stage.legend_dimmed(0), [false, false, false], "{case}");
        let colours = swatches(&stage, 0);
        assert_eq!((stage.rows(own), stage.rows(dots)), (5, 5), "{case}");

        let a = stage.legend_entry(0, "a");
        stage.click(a, PLAIN);
        assert_eq!(stage.held("pick"), ["\"kind\" = 'a'"], "{case}");
        // A legend spares nothing, so its own plot follows it.
        assert_eq!((stage.rows(own), stage.rows(dots)), (2, 2), "{case}");
        assert_eq!(stage.legend_labels(0), ["a", "b", "c"], "{case}");
        assert_eq!(swatches(&stage, 0), colours, "{case}");
        assert_eq!(stage.legend_dimmed(0), [false, true, true], "{case}");

        let c = stage.legend_entry(0, "c");
        stage.click(c, SHIFT);
        assert_eq!(
            stage.held("pick"),
            ["(\"kind\" = 'a' OR \"kind\" = 'c')"],
            "{case}"
        );
        assert_eq!((stage.rows(own), stage.rows(dots)), (3, 3), "{case}");
        assert_eq!(stage.legend_labels(0), ["a", "b", "c"], "{case}");
        assert_eq!(stage.legend_dimmed(0), [false, true, false], "{case}");

        // Shift on a chosen name takes it away, and a click on the one name
        // left clears.
        let a = stage.legend_entry(0, "a");
        stage.click(a, SHIFT);
        assert_eq!(stage.held("pick"), ["\"kind\" = 'c'"], "{case}");
        let c = stage.legend_entry(0, "c");
        stage.click(c, PLAIN);
        assert!(stage.held("pick").is_empty(), "{case}");
        assert_eq!((stage.rows(own), stage.rows(dots)), (5, 5), "{case}");
        assert_eq!(stage.legend_labels(0), ["a", "b", "c"], "{case}");
        assert_eq!(swatches(&stage, 0), colours, "{case}");
        assert_eq!(stage.legend_dimmed(0), [false, false, false], "{case}");
    }
}

/// With neither `Fixed` nor a list, the legend lists the names now drawn, so
/// a plot filtered by its own legend is left with the one it chose.
#[test]
fn with_no_colour_domain_the_legend_lists_the_names_now_drawn() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: dot, data: { from: t, filterBy: $pick }, x: year, y: n, fill: kind, r: 6 }\n  \
           - { legend: color, as: $pick }\n",
        "",
    ));
    assert_eq!(stage.legend_labels(0), ["a", "b", "c"]);
    let b = stage.legend_entry(0, "b");
    stage.click(b, PLAIN);
    assert_eq!(stage.held("pick"), ["\"kind\" = 'b'"]);
    assert_eq!(stage.rows(1), 2);
    assert_eq!(stage.legend_labels(0), ["b"]);
    let b = stage.legend_entry(0, "b");
    stage.click(b, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(1), 5);
    assert_eq!(stage.legend_labels(0), ["a", "b", "c"]);
}

/// A legend in a plot's own list over a list of names the file writes, as the
/// published weather example has it, on a selection that keeps one clause and
/// on one the file never declares. The list stands while the plot is filtered,
/// and whatever clears the clause undims the rows.
#[test]
fn a_legend_in_a_plot_publishes_to_a_single_and_to_an_undeclared_selection() {
    for params in [
        "params:\n  pick: { select: single }\n  domain: [c, b, a]\n",
        "params:\n  domain: [c, b, a]\n",
    ] {
        let mut stage = Stage::open(&beside(
            params,
            "  - { mark: dot, data: { from: t, filterBy: $pick }, x: year, y: n, fill: kind, r: 6 }\n  \
               - { legend: color, as: $pick, columns: 1 }\n",
            "  colorDomain: $domain\n",
        ));
        assert_eq!(stage.legend_labels(0), ["c", "b", "a"], "{params}");
        let b = stage.legend_entry(0, "b");
        stage.click(b, PLAIN);
        assert_eq!(stage.held("pick"), ["\"kind\" = 'b'"], "{params}");
        assert_eq!((stage.rows(0), stage.rows(1)), (2, 2), "{params}");
        assert_eq!(stage.legend_labels(0), ["c", "b", "a"], "{params}");
        assert_eq!(stage.legend_dimmed(0), [true, false, true], "{params}");

        // Cleared from elsewhere, as Escape clears it.
        stage.app.chart_doc_mut().clear_selection();
        stage.frame(Vec::new());
        assert!(stage.held("pick").is_empty(), "{params}");
        assert_eq!((stage.rows(0), stage.rows(1)), (5, 5), "{params}");
        assert_eq!(stage.legend_dimmed(0), [false, false, false], "{params}");
    }
}

/// The shipped example: a legend that stands alone and names its plot by
/// `for:`. The plot it reads does not filter by the selection and stays
/// whole; the plot beside it follows the legend.
#[test]
fn a_legend_that_stands_alone_filters_the_view_that_reads_its_selection() {
    let mut stage = Stage::open(include_str!("../../../examples/legend-select.yaml"));
    let (scatter, detail) = (0, 1);
    assert_eq!((stage.rows(scatter), stage.rows(detail)), (10, 10));
    assert_eq!(stage.legend_labels(0), ["adelie", "chinstrap", "gentoo"]);

    let gentoo = stage.legend_entry(0, "gentoo");
    stage.click(gentoo, PLAIN);
    assert_eq!(stage.held("sel"), ["\"species\" = 'gentoo'"]);
    assert_eq!((stage.rows(scatter), stage.rows(detail)), (10, 4));
    assert_eq!(stage.legend_dimmed(0), [true, true, false]);

    let adelie = stage.legend_entry(0, "adelie");
    stage.click(adelie, PLAIN);
    assert_eq!(stage.held("sel"), ["\"species\" = 'adelie'"]);
    assert_eq!(stage.rows(detail), 3);

    stage.click(adelie, PLAIN);
    assert!(stage.held("sel").is_empty());
    assert_eq!((stage.rows(scatter), stage.rows(detail)), (10, 10));
    assert_eq!(stage.legend_dimmed(0), [false, false, false]);
}

/// A click on a legend's name, or between its rows, is a click on no row: it
/// publishes nothing and clears nothing.
#[test]
fn a_click_on_a_legends_empty_area_publishes_and_clears_nothing() {
    let mut stage = Stage::open(include_str!("../../../examples/legend-select.yaml"));
    let empty = |stage: &Stage| {
        let drawn = &stage.legends()[0];
        let at = drawn.rect.min + egui::vec2(2.0, 2.0);
        let on_a_part = drawn.parts.iter().any(|part| match part {
            LegendPart::Entry { rect, .. }
            | LegendPart::Ramp { rect, .. }
            | LegendPart::Step { rect, .. } => rect.contains(at),
        });
        assert!(drawn.rect.contains(at) && !on_a_part, "the name's row");
        at
    };
    let at = empty(&stage);
    stage.click(at, PLAIN);
    assert!(stage.held("sel").is_empty());
    assert_eq!(stage.rows(1), 10);

    let gentoo = stage.legend_entry(0, "gentoo");
    stage.click(gentoo, PLAIN);
    assert_eq!(stage.rows(1), 4);
    let at = empty(&stage);
    stage.click(at, PLAIN);
    assert_eq!(stage.held("sel"), ["\"species\" = 'gentoo'"]);
    assert_eq!(stage.rows(1), 4);
    // A press on a row that lets go off it is no click either.
    let adelie = stage.legend_entry(0, "adelie");
    stage.drag(adelie, at);
    assert_eq!(stage.held("sel"), ["\"species\" = 'gentoo'"]);
}

/// A drag along an opacity legend's ramp publishes the range between the
/// values under its two ends, and a click on the ramp off that range clears
/// it.
#[test]
fn a_drag_along_an_opacity_ramp_publishes_a_range_and_a_click_off_it_clears() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: dot, data: { from: t }, x: year, y: n, opacity: v, r: 6 }\n  \
           - { legend: opacity, as: $pick }\n",
        "",
    ));
    let dots = 1;
    assert_eq!(stage.legends().len(), 1);
    assert_eq!(stage.legends()[0].legend.channel, LegendChannel::Opacity);
    assert_eq!(stage.rows(dots), 5);

    // The ramp runs from 0, where a mark is clear, to 90, so a fifth and four
    // fifths of the way along are 18 and 72.
    let (from, to) = (stage.legend_ramp(0, 0.2), stage.legend_ramp(0, 0.8));
    stage.drag(from, to);
    let (lo, hi) = ends(&stage.held("pick"), "v");
    assert!(
        (lo - 18.0).abs() < 2.0 && (hi - 72.0).abs() < 2.0,
        "{lo} {hi}"
    );
    assert_eq!(stage.rows(dots), 3, "30, 50 and 70");
    assert_eq!(stage.rows(0), 5, "the plot's own mark reads no selection");

    // A click on the range leaves it.
    let inside = stage.legend_ramp(0, 0.5);
    stage.click(inside, PLAIN);
    assert_eq!(stage.held("pick").len(), 1);
    assert_eq!(stage.rows(dots), 3);

    // A second drag replaces it, whichever way the hand goes.
    let (from, to) = (stage.legend_ramp(0, 1.0), stage.legend_ramp(0, 0.6));
    stage.drag(from, to);
    let (lo, hi) = ends(&stage.held("pick"), "v");
    assert!(
        (lo - 54.0).abs() < 2.0 && (hi - 90.0).abs() < 0.01,
        "{lo} {hi}"
    );
    assert_eq!(stage.rows(dots), 2, "70 and 90");

    let outside = stage.legend_ramp(0, 0.1);
    stage.click(outside, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(dots), 5);
}

/// A click on a row of a symbol legend chooses its name. A column of numbers
/// is matched by the label its row wears.
#[test]
fn a_click_on_a_symbol_legends_row_chooses_its_name() {
    for (column, row, clause, kept) in [
        ("kind", "b", "\"kind\" = 'b'", 2),
        ("year", "2024", "\"year\" = '2024'", 3),
    ] {
        let mut stage = Stage::open(&beside(
            "",
            &format!(
                "  - {{ mark: dot, data: {{ from: t }}, x: v, y: n, symbol: {column}, r: 6 }}\n  \
                   - {{ legend: symbol, as: $pick }}\n"
            ),
            "",
        ));
        assert_eq!(stage.legends()[0].legend.channel, LegendChannel::Symbol);
        assert_eq!(stage.rows(1), 5, "{column}");
        let at = stage.legend_entry(0, row);
        stage.click(at, PLAIN);
        assert_eq!(stage.held("pick"), [clause], "{column}");
        assert_eq!(stage.rows(1), kept, "{column}");
        let dim: Vec<bool> = stage
            .legend_labels(0)
            .iter()
            .map(|label| label != row)
            .collect();
        assert_eq!(stage.legend_dimmed(0), dim, "{column}");
        // The page may have moved under a banner since, so the row is found
        // again.
        let at = stage.legend_entry(0, row);
        stage.click(at, PLAIN);
        assert!(stage.held("pick").is_empty(), "{column}");
        assert_eq!(stage.rows(1), 5, "{column}");
    }
}

/// A stepped legend takes neither a click nor a brush.
#[test]
fn a_stepped_legend_publishes_nothing() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: dot, data: { from: t }, x: year, y: n, fill: v, r: 6 }\n  \
           - { legend: color, as: $pick }\n",
        "  colorScale: quantize\n",
    ));
    assert!(matches!(
        stage.legends()[0].legend.spec,
        LegendSpec::Steps { .. }
    ));
    let (low, high) = (stage.legend_step(0, 0), stage.legend_step(0, 3));
    stage.click(low, PLAIN);
    assert!(stage.held("pick").is_empty());
    stage.drag(low, high);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(1), 5);
}

/// A plot with no marks that sets a domain shows it in a legend, and the
/// legend publishes on the name `value`, in the plot and standing alone: a
/// click on a list of names, and a drag along a ramp.
#[test]
fn a_legend_of_a_plot_with_no_marks_publishes_on_value() {
    let mut stage = Stage::open(
        "params:\n  pick: { select: single }\n  span: { select: intersect }\n  \
         domain: [foo, bar, baz]\n\
         data:\n  t:\n  \
         - { value: foo, size: 10 }\n  \
         - { value: bar, size: 40 }\n  \
         - { value: foo, size: 60 }\n  \
         - { value: baz, size: 90 }\n  \
         u:\n  \
         - { value: 10 }\n  \
         - { value: 40 }\n  \
         - { value: 60 }\n  \
         - { value: 90 }\n\
         plotDefaults:\n  margin: 0\n  width: 0\n  height: 20\n\
         vconcat:\n\
         - hconcat:\n  \
           - plot:\n    - { legend: color, as: $pick }\n    name: names\n    colorDomain: $domain\n  \
           - legend: color\n    for: names\n    as: $pick\n\
         - hconcat:\n  \
           - plot:\n    - { legend: opacity, as: $span }\n    opacityDomain: [0, 100]\n\
         - plot:\n  \
           - { mark: dot, data: { from: t, filterBy: $pick }, x: size, y: size }\n  \
           width: 200\n  height: 100\n\
         - plot:\n  \
           - { mark: dot, data: { from: u, filterBy: $span }, x: value, y: value }\n  \
           width: 200\n  height: 100\n",
    );
    let (by_name, by_span) = (0, 1);
    assert_eq!((stage.rows(by_name), stage.rows(by_span)), (4, 4));
    let channels: Vec<LegendChannel> = stage.legends().iter().map(|l| l.legend.channel).collect();
    assert_eq!(
        channels,
        [
            LegendChannel::Color,
            LegendChannel::Color,
            LegendChannel::Opacity
        ]
    );
    for legend in [0, 1] {
        let foo = stage.legend_entry(legend, "foo");
        stage.click(foo, PLAIN);
        assert_eq!(stage.held("pick"), ["\"value\" = 'foo'"], "legend {legend}");
        assert_eq!(stage.rows(by_name), 2, "legend {legend}");
        assert_eq!(stage.legend_dimmed(legend), [false, true, true]);
        stage.click(foo, PLAIN);
        assert!(stage.held("pick").is_empty(), "legend {legend}");
        assert_eq!(stage.rows(by_name), 4, "legend {legend}");
    }

    let (from, to) = (stage.legend_ramp(2, 0.25), stage.legend_ramp(2, 0.75));
    stage.drag(from, to);
    let (lo, hi) = ends(&stage.held("span"), "value");
    assert!(
        (lo - 25.0).abs() < 1.0 && (hi - 75.0).abs() < 1.0,
        "{lo} {hi}"
    );
    assert_eq!(stage.rows(by_span), 2, "40 and 60");
    let outside = stage.legend_ramp(2, 0.9);
    stage.click(outside, PLAIN);
    assert!(stage.held("span").is_empty());
    assert_eq!(stage.rows(by_span), 4);
}

/// A legend is drawn off its plot's own box, so a click on one of its rows is
/// no click on the plot: what the plot's own click interactor holds, which a
/// click on no mark would clear, is left as it was.
#[test]
fn a_click_on_a_legend_is_not_a_click_on_its_plot() {
    let mut stage = Stage::open(&beside(
        "params:\n  mine: { select: single }\n",
        "  - { mark: dot, data: { from: t }, x: year, y: n, fill: kind, r: 8 }\n  \
           - { select: toggleColor, as: $mine }\n  \
           - { legend: color, as: $pick }\n",
        "",
    ));
    let dot = stage.at(0, On::Number(2024.0), On::Number(8.0));
    stage.click(dot, PLAIN);
    assert_eq!(stage.held("mine"), ["\"kind\" = 'b'"]);

    let a = stage.legend_entry(0, "a");
    stage.click(a, PLAIN);
    assert_eq!(stage.held("pick"), ["\"kind\" = 'a'"]);
    assert_eq!(stage.held("mine"), ["\"kind\" = 'b'"]);
    assert_eq!(stage.rows(1), 2);
}

/// A legend over a column of dates or times publishes dates and times, which
/// the views that filter by its selection can compare with the column: a
/// range brushed along an opacity ramp, and a row of a symbol legend.
#[test]
fn a_legend_over_a_column_of_times_filters_by_times() {
    let spec = |channel: &str, column: &str| {
        format!(
            "data:\n  t:\n    query: >-\n      SELECT i AS n, DATE '2024-01-01' + CAST(i AS INTEGER) AS day,\n      \
             TIMESTAMP '2024-01-01 00:00:00' + to_days(CAST(i % 2 AS INTEGER)) AS seen\n      \
             FROM range(11) r(i)\n\
             hconcat:\n- width: 420\n  height: 300\n  plot:\n  \
             - {{ mark: dot, data: {{ from: t }}, x: n, y: n, {channel}: {column}, r: 6 }}\n  \
             - {{ legend: {channel}, as: $pick }}\n\
             - width: 300\n  height: 300\n  plot:\n  \
             - {{ mark: dot, data: {{ from: t, filterBy: $pick }}, x: n, y: n }}\n"
        )
    };
    let fault = |stage: &Stage| {
        let doc = stage.app.chart_doc();
        doc.interaction_fault().map(|fault| format!("{fault:?}"))
    };

    let mut stage = Stage::open(&spec("opacity", "day"));
    assert_eq!(stage.rows(1), 11);
    // An opacity ramp starts at zero, the first microsecond of 1970, so the
    // eleven days of 2024 all stand in its last point: its lower half holds
    // none of them and its upper half holds them all.
    for (from, to, kept) in [(0.0, 0.5, 0), (0.5, 1.0, 11)] {
        let (from, to) = (stage.legend_ramp(0, from), stage.legend_ramp(0, to));
        stage.drag(from, to);
        let held = stage.held("pick");
        assert!(
            matches!(&held[..], [clause] if clause.matches("make_timestamp(").count() == 2),
            "{held:?}"
        );
        assert_eq!(fault(&stage), None);
        assert_eq!(stage.rows(1), kept, "under {held:?}");
    }
    let outside = stage.legend_ramp(0, 0.2);
    stage.click(outside, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(1), 11);

    let mut stage = Stage::open(&spec("symbol", "seen"));
    let labels = stage.legend_labels(0);
    assert_eq!(labels.len(), 2, "{labels:?}");
    let first = stage.legend_entry(0, &labels[0]);
    stage.click(first, PLAIN);
    assert_eq!(stage.held("pick").len(), 1);
    assert_eq!(fault(&stage), None);
    assert_eq!(
        stage.rows(1),
        6,
        "the even rows, under {:?}",
        stage.held("pick")
    );
    assert_eq!(stage.legend_dimmed(0), [false, true]);
    let first = stage.legend_entry(0, &labels[0]);
    stage.click(first, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(1), 11);
}

/// Where the window draws the shelf band, a click on a chart's legend opens
/// what the legend could become. A click on a row of a legend that names a
/// selection is the selection's alone: it filters and asks the window for
/// nothing. A click on the same legend's name, which is no row, asks for the
/// legend's section and publishes nothing.
///
/// The chart pane is drawn by itself, with the band said to be drawn, since a
/// window draws the band only over a table's own chart, whose file names no
/// selection on a legend.
#[test]
fn a_click_on_a_row_filters_and_a_click_on_the_legends_name_opens_its_section() {
    use brightfield_shell::app::{ChartDoc, CHART};
    use brightfield_shell::chart_item::ChartItem;
    use brightfield_shell::design::Mode;
    use brightfield_shell::outcomes::Part;
    use brightfield_workbench::{Item, ItemCtx, PaneKey};

    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("spec.yaml");
    let spec = format!(
        "{DATA}plot:\n\
         - {{ mark: dot, data: {{ from: t, filterBy: $pick }}, x: year, y: n, fill: kind, r: 6 }}\n\
         - {{ legend: color, as: $pick }}\n\
         width: 520\nheight: 320\ncolorDomain: Fixed\n"
    );
    std::fs::write(&path, spec).expect("written");
    let (live, composed) =
        brightfield_shell::pipeline::live_spec(path.to_str().expect("utf-8")).expect("loads");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    let mut item = ChartItem::new();
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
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
            let mut cx = ItemCtx::new(
                Mode::Light,
                PaneKey::new(CHART),
                egui_tiles::TileId::from_u64(1),
                false,
                &mut requests,
            );
            Item::ui(&mut item, doc, ui, &mut cx);
        });
    };
    let button = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    let mut click = |doc: &mut ChartDoc, pos: egui::Pos2| {
        frame(doc, vec![egui::Event::PointerMoved(pos), button(pos, true)]);
        frame(doc, vec![button(pos, false)]);
        frame(doc, Vec::new());
    };
    let held = |doc: &mut ChartDoc| -> Vec<String> {
        let live = doc.live_coordinator().expect("a live document");
        live.session()
            .current_selections()
            .get("pick")
            .map(|held| held.iter().map(|(_, clause)| clause.to_string()).collect())
            .unwrap_or_default()
    };
    // Two frames lay the page out and record its legend.
    click(&mut doc, egui::pos2(-10.0, -10.0));
    assert_eq!(doc.take_part_request().map(|r| r.part), None);
    let row = {
        let drawn = &doc.legends_drawn[0];
        let b = drawn
            .legend
            .spec
            .labels()
            .iter()
            .position(|l| *l == "b")
            .expect("a row b");
        drawn
            .parts
            .iter()
            .find_map(|part| match part {
                LegendPart::Entry { index, rect } if *index == b => Some(rect.center()),
                _ => None,
            })
            .expect("the row is drawn")
    };
    click(&mut doc, row);
    assert_eq!(held(&mut doc), ["\"kind\" = 'b'"]);
    assert_eq!(
        doc.take_part_request().map(|r| r.part),
        None,
        "a click that filters asks for no section"
    );

    // The legend's name stands above its first row. Read where it is now: a
    // held selection brings the pane's own bar in over the chart.
    let name = {
        let drawn = &doc.legends_drawn[0];
        let top = drawn
            .parts
            .iter()
            .map(|part| match part {
                LegendPart::Entry { rect, .. }
                | LegendPart::Ramp { rect, .. }
                | LegendPart::Step { rect, .. } => rect.top(),
            })
            .fold(f32::INFINITY, f32::min);
        let name = egui::pos2(drawn.rect.left() + 4.0, (drawn.rect.top() + top) / 2.0);
        assert!(drawn.rect.contains(name) && name.y < top, "the name's row");
        name
    };
    click(&mut doc, name);
    assert_eq!(doc.take_part_request().map(|r| r.part), Some(Part::Legend));
    assert_eq!(held(&mut doc), ["\"kind\" = 'b'"], "nothing published");
}

/// A plot filtered by its own opacity legend, brushed over a span no row lies
/// in, goes on listing its opacity and symbol legends by their columns' names,
/// with the ramp still there to click off the span and clear it.
#[test]
fn a_brush_on_an_opacity_ramp_that_holds_no_rows_leaves_the_plots_legends() {
    let mut stage = Stage::open(&beside(
        "",
        "  - { mark: dot, data: { from: t, filterBy: $pick }, x: year, y: n, opacity: v, \
               symbol: kind, r: 6 }\n  \
           - { legend: opacity, as: $pick }\n  \
           - { legend: symbol }\n",
        "",
    ));
    let listed = |stage: &Stage| -> Vec<(LegendChannel, Option<String>)> {
        stage
            .legends()
            .iter()
            .map(|drawn| (drawn.legend.channel, drawn.legend.name.clone()))
            .collect()
    };
    let before = listed(&stage);
    assert_eq!(
        before,
        [
            (LegendChannel::Opacity, Some("v".to_string())),
            (LegendChannel::Symbol, Some("kind".to_string())),
        ]
    );
    let symbols = stage.legend_labels(1);
    assert_eq!(stage.rows(0), 5);

    // The ramp runs from 0 to 90, so 0.4 to 0.5 of the way along is 36 to 45,
    // between the rows at 30 and 50.
    let (from, to) = (stage.legend_ramp(0, 0.4), stage.legend_ramp(0, 0.5));
    stage.drag(from, to);
    let (lo, hi) = ends(&stage.held("pick"), "v");
    assert!(30.0 < lo && hi < 50.0, "{lo} {hi}");
    assert_eq!(stage.rows(0), 0, "the span holds no row");
    assert_eq!(listed(&stage), before, "the legends of the emptied plot");
    assert_eq!(stage.legend_labels(1), symbols);

    let outside = stage.legend_ramp(0, 0.9);
    stage.click(outside, PLAIN);
    assert!(stage.held("pick").is_empty());
    assert_eq!(stage.rows(0), 5);
    assert_eq!(listed(&stage), before);
}
