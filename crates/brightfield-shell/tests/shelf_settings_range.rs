//! **The range row takes two ends, and a scale change or a new column puts a set
//! range back to auto.**
//!
//! The row stands third at the head of an axis's list. It reads *auto* with the
//! ends the axis was drawn over in muted ink while the file sets none, and the
//! file's two ends in full ink with a filled dot when it does. `Enter` opens a low
//! and a high field, `Enter` on the low moves to the high, and `Enter` on the high
//! keeps the pair.
//!
//! This file holds the list alone, the write path and the pixels of the row at
//! rest and mid-edit in both themes. The window's keys, the status band and the
//! chart's draw are in `shelf_settings_range_window.rs`, and a loaded file's log
//! axis in `shelf_settings_range_log.rs`.

use crate::support::gpu_jitter;

use crate::support::harness::key_down as key_event;
use brightfield_render::channel::Channel;
use brightfield_render::mark::Projection;
use brightfield_render::past_ends::{EndCounts, PastEnds};
use brightfield_render::scale::{Scale, ScaleSet};
use brightfield_shell::design::{self, Mode};
use brightfield_shell::shelf::{
    foot_sentence, Binding, ChannelSettings, ColumnList, ColumnListRequest, End, ListColumn,
    ListDrawn, ListReport, ListTab, SettingRowDrawn, SettingValue, ShelfChannels, LOG_CANNOT,
    RANGE_ROW,
};
use brightfield_shell::shelf_edit::put_range_to_auto;
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::SpecValue;
use brightfield_spec::edit::{plot_at_path, ChartEdit};
use brightfield_spec::layout::PlotAxis;
use brightfield_spec::parse::{parse_spec, Format};
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::chrome;
use egui_kittest::{Harness, SnapshotOptions};

fn typed(text: &str) -> egui::Event {
    egui::Event::Text(text.to_string())
}

fn channels() -> ShelfChannels {
    ShelfChannels {
        mark: "dot".to_string(),
        x: Binding::Column("population".to_string()),
        y: Binding::Column("latitude".to_string()),
        colour: Binding::Unset,
        own: None,
    }
}

const SOURCE: &str = "data:\n  t:\n    - { a: 1 }\nplot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: a\nwidth: 600\nheight: 300\n";

fn spec_of(attrs: &str) -> brightfield_spec::ast::Spec {
    parse_spec(&format!("{SOURCE}{attrs}\n"), Format::Yaml)
        .expect("the spec parses")
        .spec
}

fn linear(lo: f64, hi: f64) -> ScaleSet {
    let mut drawn = ScaleSet::new();
    drawn.insert(
        Channel::X,
        Scale::Linear {
            domain_min: lo,
            domain_max: hi,
            range_start: 0.0,
            range_end: 100.0,
            tuning: Default::default(),
        },
    );
    drawn
}

fn log(lo: f64, hi: f64) -> ScaleSet {
    let mut drawn = ScaleSet::new();
    drawn.insert(
        Channel::X,
        Scale::Log {
            domain_min: lo,
            domain_max: hi,
            range_start: 0.0,
            range_end: 100.0,
            tuning: Default::default(),
        },
    );
    drawn
}

fn settings_over(attrs: &str, drawn: &ScaleSet) -> ChannelSettings {
    let spec = spec_of(attrs);
    let plot = plot_at_path(&spec, "root").expect("the spec's root is its plot");
    ChannelSettings::of_plot_drawn(&spec, plot, "root", &channels(), drawn)
}

/// A list on x's settings with the cursor on the range row, reached by its name.
fn list_on_range(attrs: &str, drawn: &ScaleSet) -> ColumnList {
    let mut list = ColumnList::new(ColumnListRequest {
        tile: "hero".to_string(),
        channel: ShelfChannel::X,
        channels: channels(),
        columns: vec![ListColumn {
            name: "population".to_string(),
            kind: "BIGINT".to_string(),
            moments: None,
        }],
    });
    list.set_settings(settings_over(attrs, drawn));
    list.feed_events(&[key_event(egui::Key::Tab)]);
    assert_eq!(list.tab(), ListTab::Settings);
    while list.setting_cursor().map(|r| r.name) != Some(RANGE_ROW) {
        let was = list.setting_cursor().map(|r| r.name);
        list.feed_events(&[key_event(egui::Key::J)]);
        assert_ne!(
            list.setting_cursor().map(|r| r.name),
            was,
            "`j` stopped before the range row"
        );
    }
    list
}

/// On a percent axis the row reads the ends as the file writes them, in percent,
/// whether they are the drawn ones or its own.
#[test]
fn the_range_row_of_a_percent_axis_reads_in_percent() {
    let spec = |attrs: &str| {
        brightfield_shell::pipeline::compose_spec_str(&format!("{SOURCE}{attrs}\n"), None)
            .expect("the spec composes")
    };
    let row = |attrs: &str| {
        let composed = spec(attrs);
        let rows = settings_over(attrs, &composed.plots[0].scales);
        let row = rows
            .rows(ShelfChannel::X)
            .iter()
            .find(|row| row.name == RANGE_ROW)
            .expect("the range row")
            .clone();
        (row.value, row.set)
    };
    let auto = row("xPercent: true\nxDomain: [0, 50]\n");
    assert_eq!(auto, row("xDomain: [0, 50]\n"));
    let (plain, _) = row("xZero: true");
    let (percent, set) = row("xZero: true\nxPercent: true");
    assert!(!set);
    assert_ne!(plain, percent);
    assert!(percent.contains("100"), "{plain} is {percent} in percent");
}

/// The row is third, ahead of the format, and reads the drawn ends as
/// auto, or the file's two ends as a set value.
#[test]
fn the_range_row_stands_third_and_reads_auto_or_the_files_two_ends() {
    let drawn = linear(5.0, 95.0);
    let rows = settings_over("", &drawn);
    let names: Vec<&str> = rows
        .rows(ShelfChannel::X)
        .iter()
        .filter(|r| !r.by_name)
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["title", "scale", "range", "format"]);

    let auto = &rows.rows(ShelfChannel::X)[2];
    assert_eq!((auto.value.as_str(), auto.set), ("5 \u{2013} 95", false));

    let rows = settings_over("xDomain: [10, 90]", &drawn);
    let set = &rows.rows(ShelfChannel::X)[2];
    assert_eq!((set.value.as_str(), set.set), ("10 \u{2013} 90", true));
}

/// `Enter` opens both fields on the drawn ends with the low selected,
/// `Enter` on the low moves to the high, and `Enter` on the high keeps the pair.
#[test]
fn enter_opens_low_and_high_and_keeps_the_pair() {
    let mut list = list_on_range("", &linear(5.0, 95.0));
    list.feed_events(&[key_event(egui::Key::Enter)]);
    let field = list.field().expect("Enter opened the fields");
    let fields = field.ends.as_ref().expect("the range row has two fields");
    assert_eq!(
        (field.text.as_str(), field.selected, fields.other.as_str()),
        ("5", true, "95")
    );
    assert_eq!(fields.on, End::Low);

    list.feed_events(&[typed("10"), key_event(egui::Key::Enter)]);
    let field = list.field().expect("the field stays open on the high");
    assert_eq!(field.ends.as_ref().map(|f| f.on), Some(End::High));
    assert_eq!((field.text.as_str(), field.selected), ("95", true));

    let reports = list.feed_events(&[typed("90"), key_event(egui::Key::Enter)]);
    let kept: Vec<_> = reports
        .iter()
        .filter_map(|r| match r {
            ListReport::Set(edit) => Some(edit),
            _ => None,
        })
        .collect();
    assert_eq!(kept.len(), 1, "Enter on the high kept one edit");
    let SettingValue::Ends(ends) = &kept[0].value else {
        panic!("the edit is the two ends");
    };
    assert_eq!((ends.lo, ends.hi), (10.0, 90.0));
    assert!(list.field().is_none(), "keeping closed the fields");
}

/// A high at or below the low is refused under the row and the edit
/// stays open.
#[test]
fn a_high_at_or_below_the_low_is_refused_and_the_edit_stays_open() {
    let mut list = list_on_range("", &linear(5.0, 95.0));
    list.feed_events(&[key_event(egui::Key::Enter), typed("50")]);
    list.feed_events(&[key_event(egui::Key::Enter)]);
    let reports = list.feed_events(&[typed("50"), key_event(egui::Key::Enter)]);
    assert!(
        !reports.iter().any(|r| matches!(r, ListReport::Set(_))),
        "a high equal to the low is kept as nothing"
    );
    let field = list.field().expect("the field stays open");
    assert!(
        field
            .refusal
            .as_deref()
            .is_some_and(|s| s.contains("high end")),
        "{:?}",
        field.refusal
    );
}

/// A log axis refuses a low end at zero as it is typed: the row says why
/// under itself, `Enter` reports it for the status band, and no edit is kept.
#[test]
fn a_log_axis_refuses_a_range_through_zero() {
    let mut list = list_on_range("xScale: log", &log(1.0, 1000.0));
    list.feed_events(&[key_event(egui::Key::Enter)]);
    let reports = list.feed_events(&[typed("0")]);
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, ListReport::Preview(Some(_)))),
        "a range through zero is not previewed"
    );
    let reports = list.feed_events(&[key_event(egui::Key::Enter)]);
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, ListReport::Refused(s) if s.starts_with(LOG_CANNOT))),
        "{reports:?}"
    );
    let field = list.field().expect("the field stays open");
    assert!(field
        .refusal
        .as_deref()
        .is_some_and(|s| s.starts_with(LOG_CANNOT)));
    assert_eq!(field.ends.as_ref().map(|f| f.on), Some(End::Low));
}

/// A range the file set comes out of the plot, and a pair held under
/// `xyDomain` is handed to the other axis under its own key.
#[test]
fn putting_a_range_back_to_auto_takes_the_axis_keys_out() {
    let path = ComponentPath("root".to_string());
    let mut spec = spec_of("xDomain: [0, 100]");
    let edits = put_range_to_auto(&mut spec, &path, PlotAxis::X).expect("the plot exists");
    assert_eq!(edits.len(), 1);
    let plot = plot_at_path(&spec, "root").expect("plot");
    assert!(!plot.attributes.contains_key("xDomain"));

    let mut spec = spec_of("xyDomain: [0, 100]");
    let edits = put_range_to_auto(&mut spec, &path, PlotAxis::X).expect("the plot exists");
    assert!(edits
        .iter()
        .any(|e| matches!(e, ChartEdit::SetPlotAttribute { key, .. } if key == "yDomain")));
    let plot = plot_at_path(&spec, "root").expect("plot");
    assert!(!plot.attributes.contains_key("xyDomain"));
    assert!(matches!(
        plot.attributes.get("yDomain"),
        Some(SpecValue::Array(ends)) if ends.len() == 2
    ));

    let mut spec = spec_of("");
    let edits = put_range_to_auto(&mut spec, &path, PlotAxis::X).expect("the plot exists");
    assert!(edits.is_empty(), "no range set, nothing to take out");
}

/// A band scale: an axis of names.
fn names() -> ScaleSet {
    let mut drawn = ScaleSet::new();
    drawn.insert(
        Channel::X,
        Scale::Band {
            categories: vec!["north".to_string(), "south".to_string()],
            range_start: 0.0,
            range_end: 100.0,
            padding: 0.1,
            spacing: None,
        },
    );
    drawn
}

/// A time scale: an axis of dates.
fn dates() -> ScaleSet {
    let mut drawn = ScaleSet::new();
    drawn.insert(
        Channel::X,
        Scale::Time {
            domain_min_us: 0,
            domain_max_us: 86_400_000_000,
            range_start: 0.0,
            range_end: 100.0,
            tuning: Default::default(),
        },
    );
    drawn
}

/// A map: the plot draws through a projection, which no axis instruction reaches.
fn map() -> ScaleSet {
    let mut drawn = linear(5.0, 95.0);
    drawn.set_projection(Projection::Mercator, None);
    drawn
}

/// On an axis of dates, an axis of names and a map the row carries its
/// reason, and `Enter` on it opens no field and keeps no edit, even where the
/// file holds a pair.
#[test]
fn on_dates_names_and_a_map_the_row_carries_its_reason_and_enter_changes_nothing() {
    let cases = [
        (
            "dates",
            dates(),
            "Custom ranges on date axes are not supported yet",
        ),
        ("names", names(), "An axis of names has no range to set"),
        ("a map", map(), "A map has no x or y axis to set"),
    ];
    for (what, drawn, reason) in cases {
        for attrs in ["", "xDomain: [10, 90]"] {
            let rows = settings_over(attrs, &drawn);
            let row = rows
                .rows(ShelfChannel::X)
                .iter()
                .find(|r| r.name == RANGE_ROW)
                .expect("x has a range row");
            assert_eq!(
                row.reason.as_deref(),
                Some(reason),
                "{what} with `{attrs}` carries its reason"
            );

            let mut list = list_on_range(attrs, &drawn);
            let reports = list.feed_events(&[key_event(egui::Key::Enter)]);
            assert!(
                list.field().is_none(),
                "Enter opened a field on {what} with `{attrs}`"
            );
            assert!(
                !reports.iter().any(|r| matches!(r, ListReport::Set(_))),
                "Enter kept something on {what} with `{attrs}`: {reports:?}"
            );
        }
    }
    // The same plot over a linear axis gives no reason, so the three above are the
    // axis's doing and not the row's.
    let rows = settings_over("", &linear(5.0, 95.0));
    let row = rows
        .rows(ShelfChannel::X)
        .iter()
        .find(|r| r.name == RANGE_ROW)
        .expect("x has a range row");
    assert!(row.reason.is_none(), "a linear axis takes a range");
}

/// `\u{232b}` on the range row reports it put back to auto, which the
/// window turns into the key coming out of the file.
#[test]
fn backspace_on_the_range_row_reports_it_back_to_auto() {
    let mut list = list_on_range("xDomain: [10, 90]", &linear(5.0, 95.0));
    let reports = list.feed_events(&[key_event(egui::Key::Backspace)]);
    assert!(
        reports.iter().any(|r| matches!(
            r,
            ListReport::Set(edit) if edit.row == RANGE_ROW && edit.value == SettingValue::Auto
        )),
        "{reports:?}"
    );
}

/// Typing a low end previews the pair on the axis, and a low typed above
/// the high is no preview and no refusal, since the high is asked next.
#[test]
fn a_typed_pair_previews_on_the_axis_and_a_low_above_the_high_does_not() {
    let mut list = list_on_range("", &linear(5.0, 95.0));
    list.feed_events(&[key_event(egui::Key::Enter)]);
    let reports = list.feed_events(&[typed("20")]);
    let previewed = reports.iter().find_map(|r| match r {
        ListReport::Preview(Some(edit)) => Some(edit),
        _ => None,
    });
    let SettingValue::Ends(ends) = &previewed.expect("a pair below the high is previewed").value
    else {
        panic!("the preview is the two ends");
    };
    assert_eq!((ends.lo, ends.hi), (20.0, 95.0));

    list.feed_events(&[
        key_event(egui::Key::Backspace),
        key_event(egui::Key::Backspace),
    ]);
    let reports = list.feed_events(&[typed("99")]);
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, ListReport::Preview(Some(_)))),
        "a low above the high is not previewed: {reports:?}"
    );
    assert_eq!(
        list.field().and_then(|f| f.refusal.as_deref()),
        None,
        "and it is not refused either"
    );
}

// ---------------------------------------------------------------------------
// Pixels.
// ---------------------------------------------------------------------------

/// The Outline rail's default width.
const WIDTH: f32 = 240.0;

/// Draw `list` through the wgpu renderer and compare it with the committed
/// baseline `name`.
fn baseline_of(name: &str, mode: Mode, mut list: ColumnList) {
    let size = egui::vec2(WIDTH, 420.0);
    let mut harness = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui(move |ui| {
            design::apply(ui.ctx(), mode);
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                |ui| {
                    list.show(ui, mode);
                },
            );
        });
    harness.run();
    gpu_jitter::harness_snapshot_options(&mut harness, name, &SnapshotOptions::default());
}

/// The row over a population axis drawn from 0 to 35,682 that the file sets
/// nothing on: *auto*, with the two drawn ends in muted ink and a ring.
fn auto() -> ColumnList {
    list_on_range("", &linear(0.0, 35_682.0))
}

/// The row over the same axis with the file's `[0, 20000]`: the two ends in full
/// ink and a filled dot.
fn set() -> ColumnList {
    list_on_range("xDomain: [0, 20000]", &linear(0.0, 35_682.0))
}

/// The row with `Enter` having opened the two fields on the drawn ends, the low
/// selected.
fn editing() -> ColumnList {
    let mut list = auto();
    list.feed_events(&[key_event(egui::Key::Enter)]);
    list
}

#[test]
fn the_range_row_on_auto_light_matches_its_baseline() {
    baseline_of("shelf_settings_range_auto_light", Mode::Light, auto());
}

#[test]
fn the_range_row_on_auto_dark_matches_its_baseline() {
    baseline_of("shelf_settings_range_auto_dark", Mode::Dark, auto());
}

#[test]
fn the_range_fields_open_on_the_low_light_matches_its_baseline() {
    baseline_of("shelf_settings_range_open_light", Mode::Light, editing());
}

#[test]
fn the_range_fields_open_on_the_low_dark_matches_its_baseline() {
    baseline_of("shelf_settings_range_open_dark", Mode::Dark, editing());
}

/// Draw `list` at `width` in `mode` and return what the list drew along with
/// the frame's painted shapes.
fn draw_list(mut list: ColumnList, width: f32, mode: Mode) -> (ListDrawn, Vec<egui::Shape>) {
    fn flatten(shape: egui::Shape, out: &mut Vec<egui::Shape>) {
        match shape {
            egui::Shape::Vec(v) => {
                for s in v {
                    flatten(s, out);
                }
            }
            other => out.push(other),
        }
    }
    let ctx = egui::Context::default();
    let size = egui::vec2(width, 420.0);
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..Default::default()
    };
    let mut drawn = None;
    let out = ctx.run_ui(raw, |ui| {
        design::apply(ui.ctx(), mode);
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            |ui| {
                drawn = Some(list.show(ui, mode));
            },
        );
    });
    let mut shapes = Vec::new();
    for clipped in out.shapes {
        flatten(clipped.shape, &mut shapes);
    }
    (drawn.expect("the list drew"), shapes)
}

fn text_ink_in_row(shapes: &[egui::Shape], row: &SettingRowDrawn, needle: &str) -> egui::Color32 {
    shapes
        .iter()
        .find_map(|s| match s {
            egui::Shape::Text(t)
                if row.rect.contains(t.pos + t.galley.size() / 2.0)
                    && t.galley.job.text == needle =>
            {
                t.galley.job.sections.first().map(|sec| sec.format.color)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no text {needle:?} drawn in range row"))
}

/// The row over a file's two ends, read off the drawn frame in both themes: the
/// ends in full ink, a filled dot at the marker and no word *auto*.
#[test]
fn the_range_row_on_a_files_two_ends_draws_them_in_full_ink_with_a_dot_and_no_auto() {
    const ENDS: &str = "0 \u{2013} 20000";
    for mode in [Mode::Light, Mode::Dark] {
        let primary = chrome::colour(meridian_design::semantic(mode.is_dark()).text.primary);
        let list = set();
        let row = list.setting_cursor().expect("cursor on range");
        assert_eq!((row.value.as_str(), row.set), (ENDS, true));
        let (frame, shapes) = draw_list(list, WIDTH, mode);
        let row = frame
            .settings
            .iter()
            .find(|r| r.name == RANGE_ROW)
            .expect("range row drawn");
        assert_eq!(row.auto_rect, None, "{mode:?}: a set row says auto");
        assert_eq!(
            text_ink_in_row(&shapes, row, ENDS),
            primary,
            "{mode:?}: the ends' ink"
        );
        let dot = shapes
            .iter()
            .find_map(|s| match s {
                egui::Shape::Circle(c) if (c.center - row.marker.center()).length() < 0.5 => {
                    Some(c.fill)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{mode:?}: nothing round was painted at the marker"));
        assert_eq!(dot, primary, "{mode:?}: the marker is a filled dot");
    }
}

fn list_with_past(attrs: &str, drawn: &ScaleSet, past: EndCounts) -> ColumnList {
    let mut list = list_on_range(attrs, drawn);
    list.set_rows_past(PastEnds {
        x: past,
        y: EndCounts::default(),
    });
    list
}

/// While a set range leaves rows out, the range row draws each non-zero end's
/// count beside that end in the warning ink, keeps both inside the row without
/// touching the trailing marker, and opens the foot with how many rows the
/// picture does not show. With no rows past either end (or on an auto row), no
/// count is drawn and the foot keeps its plain sentence.
#[test]
fn the_range_row_shows_out_of_range_counts_in_warning_ink_and_foot_names_them() {
    let drawn = linear(0.0, 35_682.0);
    let expected_warning = |mode: Mode| {
        chrome::colour(if mode.is_dark() {
            meridian_design::scales::AMBER_DARK[10]
        } else {
            meridian_design::scales::AMBER_LIGHT[10]
        })
    };

    // Zero counts: no count rects and plain foot.
    let zero_list = list_with_past("xDomain: [0, 20000]", &drawn, EndCounts::default());
    let zero_foot = foot_sentence(zero_list.setting_cursor().expect("cursor on range"));
    assert!(
        !zero_foot.contains("not shown"),
        "zero counts should not claim rows are not shown: {zero_foot}"
    );
    let (zero_drawn, _) = draw_list(zero_list, WIDTH, Mode::Light);
    let zero_row = zero_drawn
        .settings
        .iter()
        .find(|r| r.name == RANGE_ROW)
        .expect("range row drawn");
    assert_eq!(zero_row.past_low_rect, None);
    assert_eq!(zero_row.past_high_rect, None);

    // High count only, in both light and dark modes.
    for mode in [Mode::Light, Mode::Dark] {
        let high_list = list_with_past(
            "xDomain: [0, 20000]",
            &drawn,
            EndCounts { low: 0, high: 142 },
        );
        let foot = foot_sentence(high_list.setting_cursor().expect("cursor on range"));
        assert!(
            foot.starts_with("142 rows above 20000, not shown."),
            "foot was {foot:?}"
        );
        let (frame, shapes) = draw_list(high_list, WIDTH, mode);
        let row = frame
            .settings
            .iter()
            .find(|r| r.name == RANGE_ROW)
            .expect("range row drawn");
        assert_eq!(row.past_low_rect, None);
        let hi = row.past_high_rect.expect("high count drawn");
        assert!(hi.left() > row.value_rect.right());
        assert!(hi.right() < row.marker.left());
        assert_eq!(text_ink_in_row(&shapes, row, "142"), expected_warning(mode));
    }

    // Both ends non-zero: low sits left of the value, high sits right of it and
    // left of the marker, and the foot states the total and both ends.
    let both_list = list_with_past(
        "xDomain: [10, 90]",
        &linear(0.0, 200.0),
        EndCounts { low: 3, high: 12 },
    );
    let foot = foot_sentence(both_list.setting_cursor().expect("cursor on range"));
    assert!(
        foot.starts_with("15 rows not shown (3 below 10, 12 above 90)."),
        "foot was {foot:?}"
    );
    let (frame, shapes) = draw_list(both_list, WIDTH, Mode::Light);
    let row = frame
        .settings
        .iter()
        .find(|r| r.name == RANGE_ROW)
        .expect("range row drawn");
    let lo = row.past_low_rect.expect("low count drawn");
    let hi = row.past_high_rect.expect("high count drawn");
    assert!(lo.right() < row.value_rect.left());
    assert!(hi.left() > row.value_rect.right());
    assert!(hi.right() < row.marker.left());
    for needle in ["3", "12"] {
        assert_eq!(
            text_ink_in_row(&shapes, row, needle),
            expected_warning(Mode::Light)
        );
    }

    // Narrowest rail width (160 pt): nothing runs into the marker dot.
    let narrow_list = list_with_past(
        "xDomain: [10, 90]",
        &linear(0.0, 200.0),
        EndCounts { low: 3, high: 12 },
    );
    let (narrow_frame, _) = draw_list(narrow_list, 160.0, Mode::Light);
    let narrow_row = narrow_frame
        .settings
        .iter()
        .find(|r| r.name == RANGE_ROW)
        .expect("range row drawn");
    if let Some(hi) = narrow_row.past_high_rect {
        assert!(hi.right() < narrow_row.marker.left());
    }
    assert!(narrow_row.value_rect.right() < narrow_row.marker.left());

    // Auto (unset) row draws no count even if handed non-zero counts.
    let auto_list = list_with_past("", &drawn, EndCounts { low: 1, high: 2 });
    let auto_foot = foot_sentence(auto_list.setting_cursor().expect("cursor on range"));
    assert!(!auto_foot.contains("not shown"));
    let (auto_frame, _) = draw_list(auto_list, WIDTH, Mode::Light);
    let auto_row = auto_frame
        .settings
        .iter()
        .find(|r| r.name == RANGE_ROW)
        .expect("range row drawn");
    assert_eq!(auto_row.past_low_rect, None);
    assert_eq!(auto_row.past_high_rect, None);
}

/// The range row over `[0, 20000]` with 142 rows past the high end: the count
/// beside the high end in the warning ink and the foot stating the count.
fn past_high() -> ColumnList {
    list_with_past(
        "xDomain: [0, 20000]",
        &linear(0.0, 35_682.0),
        EndCounts { low: 0, high: 142 },
    )
}

#[test]
fn the_range_row_with_a_count_past_one_end_light_matches_its_baseline() {
    baseline_of("shelf_settings_range_past_light", Mode::Light, past_high());
}

#[test]
fn the_range_row_with_a_count_past_one_end_dark_matches_its_baseline() {
    baseline_of("shelf_settings_range_past_dark", Mode::Dark, past_high());
}
