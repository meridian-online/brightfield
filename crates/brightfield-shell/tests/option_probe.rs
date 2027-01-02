//! **A mark option only the window reads changes what the pointer reads out.**
//!
//! `brightfield-render`'s probe of the same name draws a chart with and without
//! each option said to be read. `title`, `tip` and `channels` change the readout
//! under a resting pointer and not the drawing, so they are held here, over every
//! mark said to read them.

use brightfield_render::channel::Channel;
use brightfield_render::scale::Scale;
use brightfield_shell::design::Mode;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::layout::READOUT_OPTION_KEYS;
use brightfield_spec::support::{mark_option_support, Support, SCHEMA_MARK_OPTIONS};

/// Rows every chart below is drawn from. Each mark's pointer rests on Birch's.
const ROWS: &str = "data:
  towns:
    - { name: Ash, a: 2, b: 3, lo: 1, hi: 4, c: p }
    - { name: Birch, a: 5, b: 7, lo: 4, hi: 9, c: q }
    - { name: Cedar, a: 8, b: 4, lo: 6, hi: 10, c: r }
plot:
";

/// Two groups of towns, for the marks drawn from a summary.
const GROUPS: &str = "data:
  towns:
    - { a: 2, b: 2, c: p }
    - { a: 3, b: 4, c: p }
    - { a: 4, b: 3, c: p }
    - { a: 5, b: 5, c: p }
    - { a: 6, b: 6, c: q }
    - { a: 7, b: 8, c: q }
    - { a: 8, b: 7, c: q }
    - { a: 9, b: 9, c: q }
plot:
";

const SHAPES: &str = r#"data:
  towns:
    - { name: Birch, geom: '{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}' }
plot:
"#;

/// A place on an axis, in the axis's own units.
#[derive(Clone, Copy, Debug)]
enum At {
    Value(f64),
    Name(&'static str),
    /// A share of the way along the frame.
    Share(f64),
}
use At::{Name, Share, Value};

/// A mark's channels, and where the pointer rests on what it draws.
type Chart = (&'static str, &'static str, (At, At));

/// A chart, and the lines its tip reads out there.
type TippedChart = (
    &'static str,
    &'static str,
    (At, At),
    &'static [&'static str],
);

/// Charts with a row for each thing drawn, and what the tip of Birch's says.
const CHARTS: &[TippedChart] = &[
    (
        "area",
        "x1: a, y1: lo, x2: a, y2: hi",
        (Value(5.0), Value(6.0)),
        &["a: 5", "lo: 4", "hi: 9"],
    ),
    (
        "areaX",
        "y: a, x: b",
        (Value(3.0), Value(5.0)),
        &["b: 7", "a: 5"],
    ),
    (
        "areaY",
        "x: a, y: b",
        (Value(5.0), Value(3.0)),
        &["a: 5", "b: 7"],
    ),
    (
        "arrow",
        "x1: a, y1: b, x2: lo, y2: hi",
        (Value(4.5), Value(8.0)),
        &["a: 5", "lo: 4", "b: 7", "hi: 9"],
    ),
    ("axisX", "x: a", (Value(5.0), Share(1.02)), &["a: 5"]),
    ("axisY", "y: b", (Share(-0.01), Value(7.0)), &["b: 7"]),
    (
        "barX",
        "x: b, y: c",
        (Value(3.0), Name("q")),
        &["b: 7", "c: q"],
    ),
    (
        "barY",
        "x: c, y: b",
        (Name("q"), Value(3.0)),
        &["c: q", "b: 7"],
    ),
    (
        "cell",
        "x: c, y: name, fill: b",
        (Name("q"), Name("Birch")),
        &["c: q", "name: Birch", "b: 7"],
    ),
    (
        "cellX",
        "x: c, fill: b",
        (Name("q"), Share(0.5)),
        &["c: q", "b: 7"],
    ),
    (
        "cellY",
        "y: c, fill: b",
        (Share(0.5), Name("q")),
        &["c: q", "b: 7"],
    ),
    (
        "circle",
        "x: a, y: b",
        (Value(5.0), Value(7.0)),
        &["a: 5", "b: 7"],
    ),
    (
        "dot",
        "x: a, y: b",
        (Value(5.0), Value(7.0)),
        &["a: 5", "b: 7"],
    ),
    (
        "dotX",
        "x: a, y: c",
        (Value(5.0), Name("q")),
        &["a: 5", "c: q"],
    ),
    (
        "dotY",
        "x: c, y: b",
        (Name("q"), Value(7.0)),
        &["c: q", "b: 7"],
    ),
    (
        "errorbarX",
        "x: a, y: name",
        (Value(5.0), Name("Birch")),
        &["a: 5", "name: Birch"],
    ),
    (
        "errorbarY",
        "x: name, y: b",
        (Name("Birch"), Value(7.0)),
        &["name: Birch", "b: 7"],
    ),
    (
        "geo",
        "fill: steelblue",
        (Share(0.5), Share(0.5)),
        &["Birch"],
    ),
    ("gridX", "x: a", (Value(5.0), Share(0.5)), &["a: 5"]),
    ("gridY", "y: b", (Share(0.5), Value(7.0)), &["b: 7"]),
    (
        "hexbin",
        "x: a, y: b, fill: { count: }",
        (Value(4.9), Value(6.83)),
        &["a: 4.90", "b: 6.96", "count: 1"],
    ),
    (
        "line",
        "x: a, y: b",
        (Value(5.0), Value(7.0)),
        &["a: 5", "b: 7"],
    ),
    (
        "lineX",
        "x: b, y: a",
        (Value(7.0), Value(5.0)),
        &["b: 7", "a: 5"],
    ),
    (
        "lineY",
        "x: a, y: b",
        (Value(5.0), Value(7.0)),
        &["a: 5", "b: 7"],
    ),
    (
        "link",
        "x1: a, y1: b, x2: lo, y2: hi",
        (Value(4.5), Value(8.0)),
        &["a: 5", "lo: 4", "b: 7", "hi: 9"],
    ),
    (
        "rect",
        "x1: lo, x2: hi, y1: a, y2: b",
        (Value(5.9), Value(6.0)),
        &["lo: 4", "hi: 9", "a: 5", "b: 7"],
    ),
    (
        "rectX",
        "x: b, y1: lo, y2: hi",
        (Value(3.5), Value(5.9)),
        &["b: 7", "lo: 4", "hi: 9"],
    ),
    (
        "rectY",
        "x1: lo, x2: hi, y: b",
        (Value(5.9), Value(3.5)),
        &["lo: 4", "hi: 9", "b: 7"],
    ),
    // Bars drawn from groups of rows, which hold no column they are not split by.
    (
        "rectY",
        "x: { bin: a, step: 2 }, y: { count: }",
        (Value(5.0), Value(0.5)),
        &["a: 4–6", "count: 1"],
    ),
    (
        "barY",
        "x: c, y: { count: }",
        (Name("q"), Value(0.5)),
        &["c: q", "count: 1"],
    ),
    ("ruleX", "x: a", (Value(5.0), Share(0.5)), &["a: 5"]),
    ("ruleY", "y: b", (Share(0.5), Value(7.0)), &["b: 7"]),
    (
        "text",
        "x: a, y: b, text: c",
        (Value(5.0), Value(7.0)),
        &["a: 5", "b: 7", "c: q"],
    ),
    (
        "textX",
        "x: a, y: c, text: c",
        (Value(5.0), Name("q")),
        &["a: 5", "c: q"],
    ),
    (
        "textY",
        "x: c, y: b, text: c",
        (Name("q"), Value(7.0)),
        &["c: q", "b: 7"],
    ),
    (
        "tickX",
        "x: a, y: c",
        (Value(5.0), Name("q")),
        &["a: 5", "c: q"],
    ),
    (
        "tickY",
        "x: c, y: b",
        (Name("q"), Value(7.0)),
        &["c: q", "b: 7"],
    ),
];

/// Marks drawn from a summary of their rows, each with a group to name.
const SUMMARIES: &[Chart] = &[
    ("contour", "x: a, y: b, stroke: c", (Value(7.5), Value(7.5))),
    ("density", "x: a, y: b, fill: c", (Value(7.5), Value(7.5))),
    (
        "densityX",
        "y: b, fill: c, bandwidth: 20",
        (Share(0.4), Value(8.0)),
    ),
    (
        "densityY",
        "x: a, fill: c, bandwidth: 20",
        (Value(8.0), Share(0.6)),
    ),
    ("regressionX", "x: a, y: b", (Value(5.5), Value(5.5))),
    (
        "regressionY",
        "x: a, y: b, stroke: c",
        (Value(7.5), Value(7.5)),
    ),
];

/// A chart of one mark, which is the last written. A rule, a grid or an axis
/// stands over dots that read out nothing, since it needs a scale on each axis.
fn chart(mark: &str, channels: &str, extra: &str) -> String {
    let rows = match mark {
        "geo" => SHAPES,
        _ if SUMMARIES.iter().any(|(summary, ..)| *summary == mark) => GROUPS,
        _ => ROWS,
    };
    let under = if ["rule", "grid", "axis"].iter().any(|m| mark.starts_with(m)) {
        "  - { mark: dot, data: { from: towns }, x: a, y: b, tip: false }\n"
    } else {
        ""
    };
    let comma = if extra.is_empty() { "" } else { ", " };
    format!(
        "{rows}{under}  - {{ mark: {mark}, data: {{ from: towns }}, {channels}{comma}{extra} }}\n"
    )
}

/// The lines a window over `spec` reads out under a pointer resting at `at`.
fn read_out(spec: &str, at: (At, At)) -> Vec<String> {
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
    let place = |channel, at: At| {
        let scale = plot.scales.get(channel);
        match at {
            Value(value) => scale.expect("a scale").map_f64(value),
            Name(name) => scale
                .expect("a scale")
                .map_category(name)
                .expect("a name on it"),
            Share(share) => {
                let run = if channel == Channel::X {
                    (plot.layout.plot_x_start(), plot.layout.plot_x_end())
                } else {
                    (plot.layout.plot_y_start(), plot.layout.plot_y_end())
                };
                run.0 + share * (run.1 - run.0)
            }
        }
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
fn every_mark_reads_out_its_title_its_tip_and_its_channels() {
    let mut wrong = Vec::new();
    for &(mark, channels, at, tip) in CHARTS {
        for key in READOUT_OPTION_KEYS {
            assert_eq!(
                mark_option_support(mark, key),
                Support::Read,
                "{mark} {key}"
            );
        }
        let read = |extra: &str| read_out(&chart(mark, channels, extra), at);
        let mut expect = |extra: &str, holds: bool, lines: Vec<String>| {
            if !holds {
                wrong.push(format!("{mark} {extra}: {lines:?}"));
            }
        };
        // `name` is a place on some of these charts, and so read out already.
        let plain = read("");
        if !channels.contains("name") && mark != "geo" {
            expect("", !plain.iter().any(|l| l.contains("Birch")), plain);
        }
        let titled = read("title: name");
        // A line or an area is one shape, which goes by its first row's.
        let one = mark.starts_with("line") || mark.starts_with("area");
        let name = if one { "Ash" } else { "Birch" };
        expect("title", titled == [name], titled);
        // The bars of a histogram are added up without an extra channel.
        if !channels.contains("bin:") {
            let extra = read("channels: { town: name }");
            let town = "town: Birch".to_string();
            expect("channels", extra.contains(&town), extra);
        }
        let tipped = read("tip: true");
        expect("tip", tipped == tip, tipped);
        let silent = read("tip: false");
        expect("tip off", silent.is_empty(), silent);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A summary has no rows of its own to name, so its title is one of the columns
/// it is split by, for the group the pointer is over.
#[test]
fn a_summary_reads_out_its_group_and_its_tip() {
    let mut wrong = Vec::new();
    for &(mark, channels, at) in SUMMARIES {
        let read = |extra: &str| read_out(&chart(mark, channels, extra), at);
        for (extra, holds) in [("tip: true", true), ("tip: false", false)] {
            let lines = read(extra);
            if lines.is_empty() == holds {
                wrong.push(format!("{mark} {extra}: {lines:?}"));
            }
        }
        if channels.contains("c") {
            let titled = read("tip: true, title: c");
            if titled != ["q"] {
                wrong.push(format!("{mark} title: {titled:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The charts above are every mark said to read a readout option, but for the
/// frame and the names of small charts, which are held below.
#[test]
fn no_mark_that_reads_a_readout_option_is_left_out() {
    let held: Vec<&str> = CHARTS
        .iter()
        .map(|(mark, ..)| *mark)
        .chain(SUMMARIES.iter().map(|(mark, ..)| *mark))
        .collect();
    for (mark, keys) in SCHEMA_MARK_OPTIONS {
        for key in READOUT_OPTION_KEYS {
            if keys.contains(key) && mark_option_support(mark, key) == Support::Read {
                let below = ["frame", "axisFx", "axisFy", "gridFx", "gridFy"];
                assert!(held.contains(mark) || below.contains(mark), "{mark}: {key}");
            }
        }
    }
}

/// A column no table holds costs a grouped mark its readout and not its drawing.
#[test]
fn a_misspelt_readout_column_leaves_a_grouped_mark_drawn() {
    let grouped = [
        ("barX", "x: { sum: b }, y: c"),
        ("cell", "x: c, y: name, fill: { count: }"),
        ("errorbarX", "x: a, y: c"),
        ("hexbin", "x: a, y: b, fill: { count: }"),
        ("dot", "x: c, y: { avg: b }"),
        ("lineY", "x: c, y: { avg: b }"),
    ];
    for (mark, channels) in grouped {
        let drawn = |extra: &str| {
            let text = chart(mark, channels, extra);
            let mut live = LiveDashboard::load_str(&text, None).expect("it loads");
            let composed = live.present().expect("it composes");
            let faults: Vec<_> = composed.mark_faults.iter().collect();
            assert!(faults.is_empty(), "{text}: {faults:?}");
            notes(&text)
        };
        let plain = drawn("");
        for (key, extra) in [
            ("title", "title: nmae"),
            ("channels", "channels: { Town: nmae }"),
        ] {
            let mut found = drawn(extra);
            found.retain(|note| !plain.contains(note));
            let told =
                |note: &String| note.contains(&format!("`{key}`")) && note.contains("`nmae`");
            assert_eq!(
                found.iter().filter(|n| told(n)).count(),
                1,
                "{mark}: {found:?}"
            );
            assert_eq!(found.len(), 1, "{mark}: {found:?}");
        }
    }
}

/// A column the rows were added up over is in the table, and the note says so.
#[test]
fn a_column_added_up_is_not_said_to_be_missing() {
    for (mark, channels, extra) in [
        (
            "rectY",
            "x: { bin: a }, y: { count: }",
            "channels: { t: c }",
        ),
        ("densityY", "x: a", "title: c"),
        ("contour", "x: a, y: b", "title: c"),
        ("densityY", "x: a", "title: { sql: upper(c) }"),
    ] {
        let told = |extra: &str, why: &str| {
            let found = notes(&chart(mark, channels, extra));
            let key = extra.split(':').next().expect("a key");
            let named = format!("`{key}`");
            assert!(
                found.iter().any(|n| n.contains(&named) && n.contains(why)),
                "{mark} {extra}: {found:?}"
            );
            assert!(!found.iter().any(|n| n.contains("__bf")), "{found:?}");
        };
        told(extra, "added up");
        told("title: nmae", "does not hold");
    }
}

/// A dot past the end of its axis is cut off at the frame, by a written domain as
/// by a zoom, so a pointer near that end does not read it out.
#[test]
fn a_dot_cut_off_at_the_frame_is_not_read_out() {
    let edge = (Value(5.2), Value(7.0));
    let read = |extra: &str, rest: &str| {
        let dots = chart("dot", "x: a, y: b", &format!("tip: true{extra}"));
        read_out(&format!("{dots}{rest}"), edge)
    };
    assert_eq!(read("", "xDomain: [4, 9]\n"), ["a: 5", "b: 7"]);
    assert!(read("", "xDomain: [5.15, 9]\n").is_empty());
    for unheld in ["clip: false", "clip: null"] {
        let lines = read(&format!(", {unheld}"), "xDomain: [5.15, 9]\n");
        assert_eq!(lines, ["a: 5", "b: 7"], "{unheld}");
    }
}

/// A fitted line is one shape, so the part of it that shows does not bring in its
/// first point, which is outside the frame.
#[test]
fn a_fitted_line_is_read_out_only_where_it_shows() {
    let line = chart("regressionY", "x: a, y: b", "tip: true");
    let read = |rest: &str, at| read_out(&format!("{line}{rest}"), at);
    let corner = (Share(0.01), Share(0.99));
    let whole = read("", (Value(5.0), Share(0.5)));
    assert!(!whole.is_empty(), "the line has points to read");
    let cut = "yDomain: [5.9, 6.1]\n";
    for corner in [corner, (Share(0.01), Share(0.01))] {
        assert!(read(cut, corner).is_empty(), "{:?}", read(cut, corner));
    }
}

/// A bin of days is printed in the date format its tip writes, at both its ends.
#[test]
fn a_bin_of_days_is_read_out_in_its_tips_format() {
    let bars = |tip: &str| {
        let spec = format!(
            "data:\n  days:\n    type: table\n    query: \"SELECT DATE '2024-01-15' + \
             (i * 31)::INTEGER AS day FROM range(6) AS r(i)\"\nplot:\n  - {{ mark: rectY, \
             data: {{ from: days }}, x: {{ bin: day, interval: month }}, y: {{ count: }}, \
             {tip} }}\nwidth: 400\nheight: 300\n"
        );
        // The middle of April, and not the edge between two bars.
        read_out(&spec, (Share(0.58), Share(0.5)))
    };
    let plain = bars("tip: true");
    assert!(plain[0].contains("2024-04-01"), "{plain:?}");
    let dated = bars("tip: { format: { x: '%b %Y' } }");
    assert_eq!(dated[0], "day: Apr 2024 to May 2024");
}

/// DuckDB reads a column's name in either case, and so does a readout.
#[test]
fn a_readout_column_is_found_in_either_case() {
    let at = (Value(5.0), Value(7.0));
    assert_eq!(
        read_out(&chart("dot", "x: a, y: b", "title: Name"), at),
        ["Birch"]
    );
    let lines = read_out(&chart("dot", "x: a, y: b", "channels: { town: NAME }"), at);
    assert!(lines.contains(&"town: Birch".to_string()), "{lines:?}");
    assert!(notes(&chart("dot", "x: a, y: b", "title: Name")).is_empty());
}

/// The names of small charts, and the lines along them, stand outside the charts
/// and read out the row they are named from.
#[test]
fn the_names_of_small_charts_read_out_their_rows() {
    let of = |mark: &str, extra: &str| {
        let (down, split) = (
            mark.ends_with("Fy"),
            if mark.ends_with("Fy") { "fy" } else { "fx" },
        );
        let spec = format!(
            "{ROWS}  - {{ mark: dot, data: {{ from: towns }}, x: a, y: b, {split}: c }}\n  \
             - {{ mark: {mark}, data: {{ from: towns }}, {split}: c, {extra} }}\nwidth: 600\n\
             height: 500\n"
        );
        let first = Share(0.5);
        let at = match mark {
            "axisFx" => (first, Share(-0.02)),
            "axisFy" => (Share(1.02), first),
            _ => (first, first),
        };
        // Away from the middle panel's name, on the side it does not stand.
        let off = if down {
            (Share(-0.02), first)
        } else {
            (first, Share(1.02))
        };
        (read_out(&spec, at), read_out(&spec, off), notes(&spec))
    };
    for mark in ["axisFx", "axisFy", "gridFx", "gridFy"] {
        let split = if mark.ends_with("Fy") { "fy" } else { "fx" };
        let (titled, off, said) = of(mark, "title: name");
        assert_eq!(titled, ["Birch"], "{mark}");
        if mark.starts_with("axis") {
            assert!(off.is_empty(), "{mark}: {off:?}");
        }
        assert!(said.is_empty(), "{mark}: {said:?}");
        let (tipped, ..) = of(mark, "tip: true, channels: { town: name }");
        assert!(
            tipped.contains(&"town: Birch".to_string()),
            "{mark}: {tipped:?}"
        );
        assert!(
            tipped.contains(&"c: q".to_string()),
            "{mark} {split}: {tipped:?}"
        );
        let (silent, ..) = of(mark, "tip: false");
        assert!(silent.is_empty(), "{mark}: {silent:?}");
    }
}

#[test]
fn a_frame_reads_out_its_own_words() {
    let frame = "plot:\n  - { mark: dot, data: { from: towns }, x: a, y: b }\n  - { mark: frame";
    let chart = |extra: &str| format!("{}{extra} }}\n", ROWS.replace("plot:\n", frame));
    let corner = (Share(0.1), Share(0.9));
    let middle = (Share(0.5), Share(0.52));
    assert_eq!(read_out(&chart(", title: Hello"), corner), ["Hello"]);
    assert_eq!(
        read_out(&chart(", title: Hello, tip: true"), middle),
        ["Hello"]
    );
    assert!(read_out(&chart(", title: Hello, tip: true"), corner).is_empty());
}

#[test]
fn a_tip_follows_its_settings() {
    let dots = "x: a, y: b, r: lo";
    let near = (Value(5.3), Value(7.0));
    let read = |extra: &str, at| read_out(&chart("dot", dots, extra), at);
    assert_eq!(read("tip: true", near), ["a: 5", "b: 7", "lo: 4"]);
    // What the format names comes first, and a name given null is left out.
    assert_eq!(
        read("tip: { format: { y: '.1f', x: null } }", near),
        ["b: 7.0", "lo: 4"]
    );
    assert!(read("tip: { maxRadius: 2 }", near).is_empty());
    // Nothing else is shown where a tip has nothing to say, or a title is not
    // under the pointer.
    let just_off = (Value(5.08), Value(7.0));
    assert!(!read("", just_off).is_empty());
    assert!(read("tip: { maxRadius: 2 }", just_off).is_empty());
    let hidden = "tip: { format: { x: null, y: null, r: null } }";
    assert!(read(hidden, just_off).is_empty());
    // Along x the height does not count.
    let low = (Value(5.1), Value(3.2));
    assert!(read("tip: true", low).is_empty());
    assert_eq!(read("tip: x", low), ["a: 5", "b: 7", "lo: 4"]);
}

/// A row is read out as itself wherever the mark's order puts it.
#[test]
fn a_row_put_in_another_order_is_read_out_as_itself() {
    let at = (Value(5.0), Value(7.0));
    for order in ["sort: '-b'", "reverse: true", "filter: { sql: lo > 3 }"] {
        for (mark, channels) in [("dot", "x: a, y: b"), ("text", "x: a, y: b, text: c")] {
            let spec = chart(mark, channels, &format!("title: name, {order}"));
            assert_eq!(read_out(&spec, at), ["Birch"], "{mark} {order}");
        }
    }
}

/// A hexagon its mark leaves out is not on screen to be read out.
#[test]
fn a_hexagon_left_out_is_not_read_out() {
    let at = (Value(5.0), Value(7.0));
    let hexbin = |own: &str| {
        let spec = chart(
            "hexbin",
            "x: a, y: b, fill: { count: }",
            &format!("tip: true{own}"),
        );
        read_out(&spec, at)
    };
    assert!(!hexbin("").is_empty());
    assert!(!hexbin(", filter: { sql: a = 5 }").is_empty());
    assert!(hexbin(", filter: { sql: a <> 5 }").is_empty());
    assert!(hexbin(", select: minX").is_empty());
}

/// A dot under another mark has no part in the plot's own readout, so its extra
/// channels bring up a tip.
#[test]
fn channels_on_a_mark_the_plots_readout_is_not_of_are_shown() {
    let spec = chart("dot", "x: a, y: b", "channels: { town: name }")
        + "  - { mark: text, data: { from: towns }, x: a, y: b, text: c, dy: -40 }\n";
    let lines = read_out(&spec, (Value(5.0), Value(7.0)));
    assert!(lines.contains(&"town: Birch".to_string()), "{lines:?}");
}

#[test]
fn the_radius_goes_by_the_plots_name_for_it() {
    let spec = chart("dot", "x: a, y: b, r: lo", "tip: true") + "rLabel: Size\n";
    let lines = read_out(&spec, (Value(5.0), Value(7.0)));
    assert!(lines.contains(&"Size: 4".to_string()), "{lines:?}");
}

/// A bar of a sum is split by its title, as Mosaic groups by every channel that
/// is not a summary, and each piece goes by its own.
#[test]
fn a_bar_of_a_sum_is_split_by_its_title() {
    let spec = "data:
  towns:
    - { name: Ash, b: 4, c: p }
    - { name: Birch, b: 6, c: p }
plot:
  - { mark: barX, data: { from: towns }, x: { sum: b }, y: c, title: name }
";
    assert_eq!(read_out(spec, (Value(2.0), Name("p"))), ["Ash"]);
    assert_eq!(read_out(spec, (Value(7.0), Name("p"))), ["Birch"]);
}

/// The notes of a chart drawn from `spec`, as the window words them.
fn notes(spec: &str) -> Vec<String> {
    let mut live = LiveDashboard::load_str(spec, None).unwrap_or_else(|e| panic!("{e}\n{spec}"));
    let composed = live.present().expect("the chart composes");
    let found = composed.diagnostics.diagnostics.iter();
    found.map(|note| note.message.clone()).collect()
}

/// A plot has one radius scale, which covers the dots of one layer and the
/// densities of another whichever is written first.
#[test]
fn a_density_shares_the_radius_scale_of_the_dots_beside_it() {
    let dots = "  - { mark: dot, data: { from: t }, x: a, y: b, r: big }\n";
    let density =
        "  - { mark: density, data: { from: t }, x: a, y: b, r: density, pixelSize: 40 }\n";
    let rows = "data:\n  t:\n    - { a: 1, b: 1, big: 4000 }\n    - { a: 9, b: 9, big: 9000 }\n";
    let top = |layers: &str| {
        let spec = format!("{rows}plot:\n{layers}");
        let mut live = LiveDashboard::load_str(&spec, None).expect("it loads");
        let composed = live.present().expect("the chart composes");
        match composed.plots[0].scales.get(Channel::R) {
            Some(Scale::Sqrt { domain_max, .. }) => *domain_max,
            other => panic!("a radius scale, not {other:?}"),
        }
    };
    for layers in [[dots, density], [density, dots]] {
        assert_eq!(top(&layers.concat()), 9000.0);
    }
    let alone = top(density);
    assert!(alone < 5.0, "{alone}");
}

#[test]
fn an_option_that_cannot_act_is_named() {
    let named = |spec: &str, key: &str| {
        let found = notes(spec);
        assert!(
            found.iter().any(|note| note.contains(&format!("`{key}`"))),
            "{key}: {found:?}"
        );
    };
    let split = chart(
        "dot",
        "x: a, y: b, fx: c",
        "title: name, channels: { t: name }",
    );
    named(&split, "title");
    named(&split, "channels");
    named(&chart("dot", "x: a, y: b, fx: c", "tip: true"), "tip");
    named(&chart("densityY", "x: a", "title: c"), "title");
    named(
        &(chart("dot", "x: a, y: b", "tip: true") + "rLabel: Size\n"),
        "rLabel",
    );

    let dot = |extra: &str| chart("dot", "x: a, y: b", extra);
    named(&dot("sort: absent"), "sort");
    assert!(notes(&dot("sort: '-lo', reverse: true")).is_empty());
    named(&dot("clip: sphere"), "clip");
    named(&dot("marginTop: 90"), "marginTop");
    assert!(notes(&dot("clip: false")).is_empty());

    let density = |extra: &str| chart("densityY", "x: a", extra);
    named(&density("marker: dot"), "marker");
    named(&density("type: lineY, r: 4"), "r");
    assert!(notes(&density("type: lineY, marker: dot, curve: step")).is_empty());

    let of = |mark: &str, extra: &str| chart(mark, "x: a, y: b", extra);
    named(&of("density", "type: cell, r: 4"), "r");
    named(&of("density", "type: circle, symbol: star"), "symbol");
    named(&of("density", "sort: absent"), "sort");
    named(&of("hexbin", "symbol: star"), "symbol");
    for key in ["z", "rotate", "symbol"] {
        for mark in ["density", "hexbin"] {
            let by = of(mark, &format!("type: dot, {key}: $by"));
            named(&format!("params: {{ by: c }}\n{by}"), key);
        }
    }
    let sized = of("density", "type: dot, r: $by");
    named(&format!("params: {{ by: c }}\n{sized}"), "r");
    let by_density = format!("params: {{ by: density }}\n{sized}");
    assert_eq!(notes(&by_density), Vec::<String>::new());
    let written_out = by_density.replace("r: $by", "r: { param: by }");
    assert_ne!(written_out, by_density);
    assert_eq!(notes(&written_out), Vec::<String>::new());
    named(&of("density", "type: dot, r: { count: }"), "r");
    named(&of("density", "type: dot, r: { sql: avg(a) }"), "r");
    let worked_out = of("density", "type: dot, r: { sql: a + 1 }");
    assert_eq!(notes(&worked_out), Vec::<String>::new());
    named(&of("contour", "select: minX"), "select");
    named(&of("contour", "sort: { channel: x }"), "sort");
    named(&of("contour", "sort: a"), "sort");
    named(&of("line", "stroke: red, fillOpacity: 0.5"), "fillOpacity");
    for dropped in ["fill: red, stroke: blue", "fill: red, stroke: c", "fill: c"] {
        let found = notes(&of("line", dropped));
        let of_fill = found.iter().filter(|note| note.contains("`fill`"));
        assert_eq!(of_fill.count(), 1, "{dropped}: {found:?}");
    }
    // A summary no line is grouped for has a note of its own already.
    assert_eq!(notes(&of("line", "fill: { avg: a }")).len(), 1);
    for mark in ["density", "hexbin"] {
        for written in [
            "fontSize: 20",
            "text: c",
            "lineAnchor: top",
            "frameAnchor: left",
        ] {
            let key = written.split(':').next().expect("a name");
            named(&of(mark, written), key);
        }
    }
    for acts in [
        of(
            "density",
            "type: dot, r: density, symbol: star, sort: density",
        ),
        of("hexbin", "type: dot, symbol: star, r: { count: }"),
        of("contour", "select: first, sort: value, reverse: true"),
        of("line", "fill: red, fillOpacity: 0.5"),
    ] {
        assert_eq!(notes(&acts), Vec::<String>::new(), "{acts}");
    }
    let named_only = "  - { mark: dot, data: { from: towns }, x: a, y: b, fx: c }\n  \
                      - { mark: axisFx, title: name }\n";
    named(&format!("{ROWS}{named_only}"), "title");

    let acts = chart(
        "dot",
        "x: a, y: b, r: lo",
        "tip: true, channels: { t: name }",
    );
    assert!(notes(&(acts + "rLabel: Size\n")).is_empty());
}
