//! A chart edit written into the chart file's text: `write_chart_edit`.
//!
//! Every expectation here is a whole file built by hand and compared byte for
//! byte, so a change anywhere outside the one line the edit names fails the
//! test, not only a change on that line.

use brightfield_protocol::{write_chart_edit, ChartTextRefusal};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::AggregateFunc;
use brightfield_spec::edit::{
    self, apply, plot_path_after, ChartEdit, LegendPlacement, RefuseReason,
};
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, Format, Spec, SpecValue};

/// What the dashboard generator wrote for
/// `crates/brightfield-shell/tests/data/california_housing_sample.csv`, through
/// `data_file::open`, captured byte for byte: the header comment, the comment
/// the generator writes above each tile, and the tiles as the hero beside a
/// column of the rest.
/// The one byte changed from the capture is the `data:` block's file path,
/// which named the directory the capture ran in and now reads
/// `/data/california_housing_sample.csv`.
const GENERATED: &str = include_str!("chart_text/generated_california_housing.yaml");

/// The generated `median_income` tile: the first in the column beside the hero.
const TILE: &str = "root/hconcat[2]/vconcat[0]";
/// The comment the generator writes above the tile after [`TILE`].
const NEXT_TILE_COMMENT: &str =
    "    # house_age: no trusted label, and DuckDB stored it as BIGINT → binned-histogram";
/// The indent of a generated tile's plot attributes (`width:`, `height:`).
const TILE_ATTR_PAD: &str = "      ";
/// The generated hero, the point map.
const HERO: &str = "root/hconcat[0]/vconcat[0]";

fn set(plot: &str, key: &str, value: &str) -> ChartEdit {
    ChartEdit::SetPlotAttribute {
        plot: ComponentPath(plot.to_string()),
        key: key.to_string(),
        value: SpecValue::String(value.to_string()),
    }
}

fn set_value(plot: &str, key: &str, value: SpecValue) -> ChartEdit {
    ChartEdit::SetPlotAttribute {
        plot: ComponentPath(plot.to_string()),
        key: key.to_string(),
        value,
    }
}

fn ints(values: &[i64]) -> SpecValue {
    SpecValue::Array(values.iter().map(|v| SpecValue::Integer(*v)).collect())
}

fn channel(plot: &str, mark_ordinal: usize, channel: &str, column: &str) -> ChartEdit {
    ChartEdit::SetChannel {
        plot: ComponentPath(plot.to_string()),
        mark_ordinal,
        channel: channel.to_string(),
        column: column.to_string(),
    }
}

fn legend(plot: &str) -> ChartEdit {
    ChartEdit::AddColourLegend {
        plot: ComponentPath(plot.to_string()),
    }
}

fn unlegend(plot: &str) -> ChartEdit {
    ChartEdit::RemoveColourLegend {
        plot: ComponentPath(plot.to_string()),
    }
}

fn remove(plot: &str, key: &str) -> ChartEdit {
    ChartEdit::RemovePlotAttribute {
        plot: ComponentPath(plot.to_string()),
        key: key.to_string(),
    }
}

/// Pointing a mark at another table rewrites `data.from` in place for both
/// flow and block mappings, keeping `filterBy` and surrounding comments.
#[test]
fn setting_a_marks_source_rewrites_from_in_place() {
    let flow = "\
params:
  sel: { select: crossfilter }
data:
  sales: SELECT 1 AS day, 2 AS revenue
  sales_unpivoted: SELECT 1 AS day, 'a' AS series, 2 AS value
plot:
  - mark: lineY
    data: { from: sales, filterBy: $sel } # keep this comment
    x: day
    y: revenue
width: 300
";
    let edit = ChartEdit::SetMarkSource {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 0,
        source: "sales_unpivoted".to_string(),
    };
    let rewritten = write_all(flow, std::slice::from_ref(&edit));
    assert_eq!(
        changed_lines(flow, &rewritten),
        [(
            Some("    data: { from: sales, filterBy: $sel } # keep this comment".to_string()),
            Some(
                "    data: { from: sales_unpivoted, filterBy: $sel } # keep this comment"
                    .to_string()
            ),
        )]
    );

    let block = "\
params:
  sel: { select: crossfilter }
data:
  sales: SELECT 1 AS day, 2 AS revenue
  sales_unpivoted: SELECT 1 AS day, 'a' AS series, 2 AS value
plot:
  - mark: lineY
    data:
      from: sales # original source
      filterBy: $sel
    x: day
    y: revenue
width: 300
";
    let rewritten_block = write_all(block, &[edit]);
    assert_eq!(
        changed_lines(block, &rewritten_block),
        [(
            Some("      from: sales # original source".to_string()),
            Some("      from: sales_unpivoted # original source".to_string()),
        )]
    );
}

/// Each selection on one axis goes to the other in its own line, whatever
/// quotes and comment it has, and turning them again gives the text back.
#[test]
fn turning_the_selections_rewrites_each_one_in_place() {
    let text = "\
params:
  picked: { select: crossfilter }
data:
  t: SELECT 1 AS a, 2 AS b
plot:
  - mark: barY
    data: { from: t }
    x: a
    y: b
  - select: toggleX # a click picks a bar
    as: $picked
  - { select: 'intervalY', as: $picked }
  - select: toggle
    channels: [x, fill] # and its colour
    as: $picked
  - select: highlight
    by: $picked
width: 300
";
    let turn = ChartEdit::TurnSelections {
        plot: ComponentPath("root".to_string()),
    };
    let turned = write_all(text, std::slice::from_ref(&turn));
    assert_eq!(
        changed_lines(text, &turned),
        [
            (
                Some("  - select: toggleX # a click picks a bar".to_string()),
                Some("  - select: toggleY # a click picks a bar".to_string()),
            ),
            (
                Some("  - { select: 'intervalY', as: $picked }".to_string()),
                Some("  - { select: 'intervalX', as: $picked }".to_string()),
            ),
            (
                Some("    channels: [x, fill] # and its colour".to_string()),
                Some("    channels: [y, fill] # and its colour".to_string()),
            ),
        ]
    );
    assert_eq!(write_all(&turned, &[turn]), text);
}

/// A pan or zoom's selections and fields go with the axes, whether it is written
/// in braces or a line for each key, and turning again gives the text back.
#[test]
fn turning_a_pan_takes_its_axes_options_with_it() {
    let turn = ChartEdit::TurnSelections {
        plot: ComponentPath("root".to_string()),
    };
    for (from, to) in [
        (
            "  - { select: panZoomY, y: $ys, yfield: b }",
            "  - { select: panZoomX, x: $ys, xfield: b }",
        ),
        (
            "  - select: panY\n    y: $ys # the shared range",
            "  - select: panX\n    x: $ys # the shared range",
        ),
        (
            "  - { select: panZoom, x: $xs, y: $ys }",
            "  - { select: panZoom, x: $ys, y: $xs }",
        ),
    ] {
        let chart = |pan: &str| {
            format!(
                "data:\n  t: SELECT 1 AS a, 2 AS b\nplot:\n  - mark: barY\n    \
                 data: {{ from: t }}\n    x: a\n    y: b\n{pan}\nwidth: 300\n"
            )
        };
        let turned = write_all(&chart(from), std::slice::from_ref(&turn));
        assert_eq!(turned, chart(to));
        assert_eq!(write_all(&turned, std::slice::from_ref(&turn)), chart(from));
    }
    // Where the key reads like the text around it, or is quoted, the item is
    // still written, and read back as it was turned.
    for (from, reads) in [
        (
            "  - { select: panZoomY, empty: true, y: $ys }",
            "{ select: panZoomX, empty: true, x: $ys }",
        ),
        (
            "  - select: panZoomY\n    # y: $ys is shared\n    'y': $ys\n    yfield: b",
            "{ select: panZoomX, x: $ys, xfield: b }",
        ),
    ] {
        let chart = format!(
            "data:\n  t: SELECT 1 AS a, 2 AS b\nplot:\n  - mark: barY\n    \
             data: {{ from: t }}\n    x: a\n    y: b\n{from}\nwidth: 300\n"
        );
        let turned = write_all(&chart, std::slice::from_ref(&turn));
        let read: serde_yaml::Value = serde_yaml::from_str(&turned).expect("yaml");
        let expected: serde_yaml::Value = serde_yaml::from_str(reads).expect("yaml");
        assert_eq!(read["plot"][1], expected, "{turned}");
        assert_eq!(read["width"], 300);
    }
}

/// `text` with each of `edits` written into the text the one before it left,
/// the way Save places the edits since the last Save.
fn write_all(text: &str, edits: &[ChartEdit]) -> String {
    edits.iter().fold(text.to_string(), |text, edit| {
        write_chart_edit(&text, edit).unwrap_or_else(|e| panic!("{edit:?} is written: {e}"))
    })
}

/// The lines of `before` and `after` that differ, as `(-line, +line)` pairs
/// read top to bottom, with `None` on the side a line was taken out of or
/// added to. A line that stays is not listed, so an edit that changes one line
/// gives one pair.
fn changed_lines(before: &str, after: &str) -> Vec<(Option<String>, Option<String>)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    // Longest common subsequence, so a line added or taken out does not read
    // as every line below it changing.
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            out.push((Some(a[i].to_string()), None));
            i += 1;
        } else {
            // A line taken out and the line added in its place are one change.
            match out.last_mut() {
                Some((Some(_), added @ None)) => *added = Some(b[j].to_string()),
                _ => out.push((None, Some(b[j].to_string()))),
            }
            j += 1;
        }
    }
    out
}

fn parse(text: &str) -> Spec {
    parse_spec(text, Format::Yaml).expect("parses").spec
}

/// The spec `apply` makes of `text`'s parse — what the written text has to
/// read back as.
/// The spec `apply_for_fresh_load` makes of `text`'s parse — the reducer the
/// writer checks against.
fn applied_fresh(text: &str, edit: &ChartEdit) -> Spec {
    let mut spec = parse(text);
    edit::apply_for_fresh_load(&mut spec, edit).expect("the reducer accepts the edit");
    spec
}

fn applied(text: &str, edit: &ChartEdit) -> Spec {
    let mut spec = parse(text);
    apply(&mut spec, edit).expect("apply accepts the edit");
    spec
}

/// `text` with `line` inserted before the first line that equals `before`.
fn insert_before(text: &str, before: &str, line: &str) -> String {
    let at = text
        .find(&format!("\n{before}\n"))
        .unwrap_or_else(|| panic!("no line {before:?} in:\n{text}"))
        + 1;
    format!("{}{line}\n{}", &text[..at], &text[at..])
}

// ---- a switch adds one line

/// The y scale switch on one generated tile adds one line inside that tile's
/// plot, and the rest of the file — the header comment and the comment on
/// every tile — is byte-identical.
#[test]
fn a_scale_switch_on_a_generated_tile_adds_one_line_inside_its_plot() {
    let edit = set(TILE, "yScale", "log");
    let written = write_chart_edit(GENERATED, &edit).expect("the edit is written");

    let expected = insert_before(
        GENERATED,
        NEXT_TILE_COMMENT,
        &format!("{TILE_ATTR_PAD}yScale: log"),
    );
    assert_eq!(written, expected);
    assert_eq!(written.lines().count(), GENERATED.lines().count() + 1);
    assert!(written.starts_with("# Brightfield wrote this dashboard"));
}

// ---- a switch rewrites the line that is there

const WITH_SCALE: &str = "\
# A hand-kept chart.
meta:
  title: readings
vconcat:
  # the first tile
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
    yScale: linear   # linear until the outliers are gone
    width: 300
  # the second tile
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: c
    width: 300
";

/// [`WITH_SCALE`] with the first tile's axis ends fixed, a comment after them.
const WITH_DOMAIN: &str = "\
# A hand-kept chart.
meta:
  title: readings
vconcat:
  # the first tile
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
    xDomain: [0, 10]   # the ends the analyst fixed
    width: 300
  # the second tile
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: c
    width: 300
";

/// A plot that already carries `yScale: linear` with a comment after it gets
/// its value changed, and the comment stays on the line.
#[test]
fn a_value_already_on_the_plot_is_replaced_and_its_comment_stays() {
    let edit = set("root/vconcat[0]", "yScale", "log");
    let written = write_chart_edit(WITH_SCALE, &edit).expect("the edit is written");

    let expected = WITH_SCALE.replace(
        "    yScale: linear   # linear until the outliers are gone\n",
        "    yScale: log   # linear until the outliers are gone\n",
    );
    assert_ne!(expected, WITH_SCALE);
    assert_eq!(written, expected);
}

// ---- the written text parses to the same spec

/// Parsing the written text gives the spec `apply` gives, for each key the
/// switches write, on a plot that lacks the key and on one that carries it.
#[test]
fn the_written_text_parses_to_the_spec_apply_makes() {
    let cases = [
        (GENERATED, TILE, "xScale", "log"),
        (GENERATED, TILE, "yScale", "log"),
        (GENERATED, TILE, "stackOffset", "normalize"),
        (GENERATED, HERO, "yScale", "symlog"),
        (WITH_SCALE, "root/vconcat[0]", "xScale", "log"),
        (WITH_SCALE, "root/vconcat[0]", "yScale", "log"),
        (WITH_SCALE, "root/vconcat[1]", "stackOffset", "normalize"),
    ];
    for (text, plot, key, value) in cases {
        let edit = set(plot, key, value);
        let written = write_chart_edit(text, &edit)
            .unwrap_or_else(|e| panic!("{plot} {key}: {value} is written: {e}"));
        assert_ne!(written, text, "{plot} {key}: {value} changes the text");
        assert_eq!(
            parse(&written),
            applied(text, &edit),
            "{plot} {key}: {value} reads back as apply's spec"
        );
    }
}

// ---- a nested plot is found by its path

const NESTED: &str = "\
vconcat:
  - hconcat:
      # left
      - plot:
          - mark: barY
            data: { from: t }
            x: a
            y: b
        width: 200
      # middle, the one edited
      - plot:
          - mark: barY
            data: { from: t }
            x: a
            y: c
        width: 200
        # a note under the last attribute
      # right
      - hspace: 8
  - hconcat:
      - plot:
          - mark: dot
            data: { from: t }
            x: a
            y: d
        width: 400
";

/// A plot inside an `hconcat` inside a `vconcat` is changed in place, and the
/// bytes of its siblings on either side are identical. The line lands below a
/// comment written at the plot's own attribute indent, which arcform's splice
/// reads as the end of the plot's mapping; the comment above the next sibling,
/// one indent out, stays with that sibling.
#[test]
fn a_plot_two_levels_down_is_changed_in_place() {
    let edit = set("root/vconcat[0]/hconcat[1]", "yScale", "log");
    let written = write_chart_edit(NESTED, &edit).expect("the edit is written");

    let expected = NESTED.replace(
        "        # a note under the last attribute\n",
        "        # a note under the last attribute\n        yScale: log\n",
    );
    assert_ne!(expected, NESTED);
    assert_eq!(written, expected);
}

// ---- edits refused by kind

/// Add mark is refused with a reason that names the kind, and no text comes
/// back. Set channel and change mark type each have writers of their own.
#[test]
fn a_mark_edit_is_refused_by_kind() {
    let plot = ComponentPath("root/vconcat[0]".to_string());
    let edit = ChartEdit::AddMark {
        plot,
        kind: MarkKind::Line,
    };
    let refusal = write_chart_edit(WITH_SCALE, &edit).expect_err("add-mark is refused");
    assert_eq!(
        refusal,
        ChartTextRefusal::UnwrittenKind { kind: "add-mark" }
    );
    assert!(
        refusal.to_string().contains("add-mark"),
        "the reason names add-mark: {refusal}"
    );
}

/// Changing a mark's type rewrites its `mark:` line in place and leaves every
/// surrounding comment and line untouched.
#[test]
fn change_mark_type_rewrites_the_mark_line_and_keeps_comments() {
    let edit = ChartEdit::ChangeMarkType {
        plot: ComponentPath("root/vconcat[0]".to_string()),
        mark_ordinal: 1,
        new_kind: MarkKind::Hexbin,
    };
    let written = write_chart_edit(TWO_MARKS, &edit).expect("change-mark-type writes");
    assert_eq!(
        written,
        TWO_MARKS.replacen("- mark: dot", "- mark: hexbin", 1),
        "only the second mark's kind moved"
    );

    // Writing the kind the mark already carries leaves the text untouched.
    let same = ChartEdit::ChangeMarkType {
        plot: ComponentPath("root/vconcat[0]".to_string()),
        mark_ordinal: 1,
        new_kind: MarkKind::Dot,
    };
    assert_eq!(
        write_chart_edit(TWO_MARKS, &same).expect("no-op succeeds"),
        TWO_MARKS
    );
}

/// A plot of two marks, a comment above each and one after the second.
const TWO_MARKS: &str = "\
# A hand-kept chart.
meta:
  title: readings
vconcat:
  # the map
  - plot:
      # the land behind
      - mark: geo
        data: { from: countries }
        fill: '#7f7a7530'
      # the points
      - mark: dot
        data: { from: t }
        x: a
        y: b
      # the brush
      - select: intervalXY
        as: $sel
    width: 300
";

/// [`TWO_MARKS`] with the land taken out.
const ONE_MARK: &str = "\
# A hand-kept chart.
meta:
  title: readings
vconcat:
  # the map
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a
        y: b
      # the brush
      - select: intervalXY
        as: $sel
    width: 300
";

/// **Appending a second-table mark preserves existing comments and accepts
/// subsequent channel rebinds on the appended mark.**
#[test]
fn appending_a_second_table_mark_keeps_comments_and_accepts_channel_edits() {
    let source = "\
# Sales over time
plot:
  # Primary layer
  - mark: dot
    data: { from: sales }
    x: month
    y: revenue
width: 480
";
    let plot = ComponentPath("root".to_string());
    let mark = brightfield_spec::ast::Mark {
        kind: MarkKind::LineY,
        status: MarkKind::LineY.status(),
        data: Some(brightfield_spec::ast::MarkData::From {
            source: "targets".to_string(),
            filter_by: None,
            extras: Default::default(),
        }),
        options: Default::default(),
    };
    let after_insert = write_chart_edit(
        source,
        &ChartEdit::InsertMark {
            plot: plot.clone(),
            mark_ordinal: 1,
            mark: Box::new(mark),
        },
    )
    .expect("appending mark succeeds");
    assert!(
        after_insert.contains("# Sales over time") && after_insert.contains("# Primary layer"),
        "existing comments preserved:\n{after_insert}"
    );
    assert!(
        after_insert.contains("from: targets"),
        "second table present:\n{after_insert}"
    );
    let after_x = write_chart_edit(
        &after_insert,
        &ChartEdit::SetChannel {
            plot: plot.clone(),
            mark_ordinal: 1,
            channel: "x".to_string(),
            column: "period".to_string(),
        },
    )
    .expect("set x on appended mark");
    let after_y = write_chart_edit(
        &after_x,
        &ChartEdit::SetChannel {
            plot,
            mark_ordinal: 1,
            channel: "y".to_string(),
            column: "goal".to_string(),
        },
    )
    .expect("set y on appended mark");
    let parsed = parse_spec(&after_y, Format::Yaml)
        .expect("result parses")
        .spec;
    let brightfield_spec::Component::Plot(p) = parsed.root.expect("root plot") else {
        panic!("expected root plot");
    };
    assert_eq!(p.items.len(), 2);
    let brightfield_spec::Component::Mark(first) = &p.items[0] else {
        panic!("first mark");
    };
    let brightfield_spec::Component::Mark(second) = &p.items[1] else {
        panic!("second mark");
    };
    assert_eq!(
        first.options.get("x"),
        Some(&brightfield_spec::ast::ValueOrParamRef::Value(
            SpecValue::String("month".to_string())
        ))
    );
    assert_eq!(
        second.options.get("x"),
        Some(&brightfield_spec::ast::ValueOrParamRef::Value(
            SpecValue::String("period".to_string())
        ))
    );
    assert_eq!(
        second.options.get("y"),
        Some(&brightfield_spec::ast::ValueOrParamRef::Value(
            SpecValue::String("goal".to_string())
        ))
    );
}

/// **Appending a second-table mark on a plot with a trailing brush writes the
/// new mark after the brush** and preserves comments on the existing items.
#[test]
fn appending_a_mark_after_an_interactor_keeps_the_interactor_in_place_and_preserves_comments() {
    let source = "\
# Sales over time
params:
  brush: { select: crossfilter }
plot:
  # Primary layer
  - mark: dot
    data: { from: sales }
    x: month
    y: revenue
  # Brush on sales
  - select: intervalX
    as: $brush
width: 480
";
    let plot = ComponentPath("root".to_string());
    let mark = brightfield_spec::ast::Mark {
        kind: MarkKind::Dot,
        status: MarkKind::Dot.status(),
        data: Some(brightfield_spec::ast::MarkData::From {
            source: "targets".to_string(),
            filter_by: None,
            extras: Default::default(),
        }),
        options: Default::default(),
    };
    let edit = ChartEdit::InsertMark {
        plot: plot.clone(),
        mark_ordinal: 1,
        mark: Box::new(mark),
    };
    let written = write_chart_edit(source, &edit).expect("appending mark succeeds");
    assert!(
        written.contains("# Sales over time")
            && written.contains("# Primary layer")
            && written.contains("# Brush on sales"),
        "existing comments preserved:\n{written}"
    );
    let parsed = parse_spec(&written, Format::Yaml)
        .expect("result parses")
        .spec;
    let mut expected = parse_spec(source, Format::Yaml)
        .expect("source parses")
        .spec;
    edit::apply_for_fresh_load(&mut expected, &edit).expect("applies edit");
    assert_eq!(parsed, expected, "text reads back as the edited spec");
    let brightfield_spec::Component::Plot(p) = parsed.root.expect("root plot") else {
        panic!("expected root plot");
    };
    assert!(
        matches!(
            p.items.get(1),
            Some(brightfield_spec::Component::Interactor(_))
        ) && matches!(p.items.get(2), Some(brightfield_spec::Component::Mark(_))),
        "new mark lands after the existing brush:\n{written}"
    );
}

/// **A mark taken out of a plot of two is written as that item gone**, the
/// comment above it with it, and the comments on the items around it kept
/// where they were; the text reads back as the edited spec.
#[test]
fn a_removed_mark_is_written_and_the_items_around_it_keep_their_comments() {
    let edit = ChartEdit::RemoveMark {
        plot: ComponentPath("root/vconcat[0]".to_string()),
        mark_ordinal: 0,
    };
    let written = write_chart_edit(TWO_MARKS, &edit).expect("a removal is written");
    assert_eq!(written, ONE_MARK);
    let mut edited = parse_spec(TWO_MARKS, Format::Yaml).expect("parses").spec;
    edit::apply_for_fresh_load(&mut edited, &edit).expect("the mark is there");
    assert_eq!(
        parse_spec(&written, Format::Yaml).expect("parses").spec,
        edited,
        "the text reads back as the page"
    );
}

/// **A plot's only mark is not taken out**: the plot would draw nothing.
#[test]
fn removing_a_plots_only_mark_is_refused() {
    let edit = ChartEdit::RemoveMark {
        plot: ComponentPath("root/vconcat[0]".to_string()),
        mark_ordinal: 0,
    };
    assert_eq!(
        write_chart_edit(WITH_SCALE, &edit),
        Err(ChartTextRefusal::Refused {
            reason: RefuseReason::WouldEmptyPlot
        })
    );
}

// ---- edits naming no plot

/// An edit naming a plot the text does not hold is refused with a reason —
/// a path past the end of a list, and a path to an item that is not a plot.
#[test]
fn an_edit_naming_a_plot_the_text_does_not_hold_is_refused() {
    for plot in [
        "root/vconcat[0]/hconcat[7]",
        "root/vconcat[0]/hconcat[2]",
        "root",
    ] {
        let refusal = write_chart_edit(NESTED, &set(plot, "yScale", "log"))
            .expect_err("a missing plot is refused");
        assert_eq!(
            refusal,
            ChartTextRefusal::NoSuchPlot {
                plot: plot.to_string()
            }
        );
        assert!(
            refusal.to_string().contains(plot),
            "the reason names {plot}: {refusal}"
        );
    }
}

// --------------------------------------------------------- the edges of it

/// The root plot's attributes sit at the document root beside `meta:`, and a
/// key it lacks is added there.
#[test]
fn a_root_plot_gains_its_key_at_the_document_root() {
    let text = "\
# one plot
meta:
  title: one
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
width: 300
";
    let edit = set("root", "xScale", "log");
    let written = write_chart_edit(text, &edit).expect("the edit is written");
    assert_eq!(written, format!("{text}xScale: log\n"));
    assert_eq!(parse(&written), applied(text, &edit));
}

/// A bare `yScale:` has no value bytes to replace, and the written line still
/// reads `yScale: log`.
#[test]
fn a_bare_key_gains_its_value_after_one_space() {
    let text = WITH_SCALE.replace(
        "    yScale: linear   # linear until the outliers are gone\n",
        "    yScale:\n",
    );
    let edit = set("root/vconcat[0]", "yScale", "log");
    let written = write_chart_edit(&text, &edit).expect("the edit is written");
    assert_eq!(written, text.replace("    yScale:\n", "    yScale: log\n"));
}

/// Picking the value the plot already has is not an edit, and the text comes
/// back as it was — including when the value came from `plotDefaults:` and the
/// plot's own mapping has no line for it.
#[test]
fn an_edit_that_changes_nothing_writes_nothing() {
    let same = set("root/vconcat[0]", "yScale", "linear");
    assert_eq!(
        write_chart_edit(WITH_SCALE, &same).as_deref(),
        Ok(WITH_SCALE)
    );

    let defaulted = format!("plotDefaults:\n  yScale: log\n{WITH_SCALE}");
    let from_default = set("root/vconcat[1]", "yScale", "log");
    assert_eq!(
        write_chart_edit(&defaulted, &from_default).as_deref(),
        Ok(defaulted.as_str())
    );
}

/// An edit the reducer finds no target for is refused for the reducer's
/// reason, and nothing is written.
#[test]
fn an_edit_with_no_target_is_refused_with_the_reducers_reason() {
    let edit = channel("root/vconcat[0]", 3, "x", "c");
    assert_eq!(
        write_chart_edit(WITH_SCALE, &edit),
        Err(ChartTextRefusal::Refused {
            reason: RefuseReason::NoSuchMark
        })
    );
}

/// An edit that changes an axis title is written: Save writes the edits the
/// page was drawn with, and the page is loaded afresh after each, so the title
/// refusal `apply` makes for a reload from disk is not the text's.
#[test]
fn an_edit_that_changes_an_axis_title_is_written() {
    let edit = set("root/vconcat[0]", "xLabel", "income");
    assert_eq!(
        apply(&mut parse(WITH_SCALE), &edit),
        Err(RefuseReason::WouldChangeAxisTitle),
        "the reload-from-disk gate still refuses it"
    );
    let written = write_chart_edit(WITH_SCALE, &edit).expect("the edit is written");
    assert_eq!(
        written,
        WITH_SCALE.replace(
            "    width: 300\n  # the second tile\n",
            "    width: 300\n    xLabel: income\n  # the second tile\n",
        )
    );
}

/// An array that holds a mapping or a nested array has no one-line spelling and
/// is refused with the same reason as before arrays were written.
#[test]
fn a_value_with_no_one_line_spelling_is_refused() {
    let mapping =
        || SpecValue::Object(std::iter::once(("min".to_string(), SpecValue::Integer(0))).collect());
    let cases = [
        ("an array of mappings", SpecValue::Array(vec![mapping()])),
        (
            "a scalar before a mapping",
            SpecValue::Array(vec![SpecValue::Integer(0), mapping()]),
        ),
        (
            "an array of arrays",
            SpecValue::Array(vec![SpecValue::Array(vec![
                SpecValue::Integer(0),
                SpecValue::Integer(10),
            ])]),
        ),
        (
            "an array after a scalar",
            SpecValue::Array(vec![
                SpecValue::Integer(0),
                SpecValue::Array(vec![SpecValue::Integer(10)]),
            ]),
        ),
    ];
    for (name, value) in cases {
        let edit = set_value("root/vconcat[1]", "xDomain", value);
        assert_eq!(
            write_chart_edit(WITH_SCALE, &edit),
            Err(ChartTextRefusal::ValueNotOneLine {
                key: "xDomain".to_string()
            }),
            "{name} is refused as not one line"
        );
    }
}

/// An array of numbers goes on one line in flow style, on a plot that lacks the
/// key and on one that carries it, and no other byte of the file changes: the
/// comment after the old value stays, and so does every other line.
#[test]
fn a_short_array_of_numbers_is_written_on_one_line() {
    let added = write_chart_edit(
        WITH_SCALE,
        &set_value("root/vconcat[1]", "xDomain", ints(&[0, 100])),
    )
    .expect("the edit is written");
    // The second tile is the last in the file, so its line lands at the end.
    assert_eq!(added, format!("{WITH_SCALE}    xDomain: [0, 100]\n"));
    assert_eq!(
        changed_lines(WITH_SCALE, &added),
        vec![(None, Some("    xDomain: [0, 100]".to_string()))]
    );

    let replaced = write_chart_edit(
        WITH_DOMAIN,
        &set_value("root/vconcat[0]", "xDomain", ints(&[-5, 100])),
    )
    .expect("the edit is written");
    assert_eq!(
        replaced,
        WITH_DOMAIN.replace(
            "    xDomain: [0, 10]   # the ends the analyst fixed\n",
            "    xDomain: [-5, 100]   # the ends the analyst fixed\n",
        )
    );
    assert_eq!(
        changed_lines(WITH_DOMAIN, &replaced),
        vec![(
            Some("    xDomain: [0, 10]   # the ends the analyst fixed".to_string()),
            Some("    xDomain: [-5, 100]   # the ends the analyst fixed".to_string()),
        )]
    );
}

/// A sort goes on one line in braces, with its limit where it has one, on a mark
/// that lacks a sort and on one that carries one.
#[test]
fn a_sort_is_written_on_one_line() {
    const BARS: &str = "data:\n  sales: { file: sales.parquet }\nplot:\n  - mark: barY\n    data: { from: sales }\n    x: region\n    y: { sum: price }\nwidth: 300\n";
    let sort = |descending, limit| ChartEdit::SetMarkOption {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 0,
        key: "sort".to_string(),
        value: SpecValue::Sort {
            channel: "x".to_string(),
            by: "y".to_string(),
            descending,
            limit,
        },
    };
    let ranked = write_chart_edit(BARS, &sort(true, Some(10))).expect("the edit is written");
    assert_eq!(
        changed_lines(BARS, &ranked),
        vec![(None, Some("    sort: { x: -y, limit: 10 }".to_string()))]
    );
    let smallest = write_chart_edit(&ranked, &sort(false, None)).expect("the edit is written");
    assert_eq!(
        changed_lines(&ranked, &smallest),
        vec![(
            Some("    sort: { x: -y, limit: 10 }".to_string()),
            Some("    sort: { x: y }".to_string()),
        )]
    );
}

/// An array of strings keeps each string quoted, so a hex colour keeps the `#`
/// that would start a comment if it were bare.
#[test]
fn an_array_of_strings_is_written_with_each_string_quoted() {
    let colours = SpecValue::Array(
        ["#005389", "#f4f3f2", "#8d1a1e"]
            .into_iter()
            .map(|c| SpecValue::String(c.to_string()))
            .collect(),
    );
    let written = write_chart_edit(
        WITH_DOMAIN,
        &set_value("root/vconcat[1]", "colorRange", colours),
    )
    .expect("the edit is written");
    assert_eq!(
        changed_lines(WITH_DOMAIN, &written),
        vec![(
            None,
            Some("    colorRange: [\"#005389\", \"#f4f3f2\", \"#8d1a1e\"]".to_string())
        )]
    );
    assert!(
        written.contains("  # the second tile\n"),
        "the comment between the tiles stays"
    );
}

/// The written file parses back to the value the edit carried: numbers of each
/// kind, strings YAML would read as another type, a string with a quote and a
/// backslash in it, booleans, a null and an empty array.
#[test]
fn a_written_array_parses_back_to_the_same_value() {
    let strings = |items: &[&str]| {
        SpecValue::Array(
            items
                .iter()
                .map(|s| SpecValue::String((*s).to_string()))
                .collect(),
        )
    };
    let cases = [
        ("xDomain", ints(&[0, 100])),
        (
            "yDomain",
            SpecValue::Array(vec![SpecValue::Float(0.5), SpecValue::Float(-1.25)]),
        ),
        (
            "xDomain",
            SpecValue::Array(vec![SpecValue::Integer(0), SpecValue::Float(2.0)]),
        ),
        ("colorDomain", strings(&["low", "high"])),
        (
            "colorDomain",
            strings(&["yes", "null", "12", "a, b", "x: y"]),
        ),
        (
            "colorDomain",
            strings(&["say \"hi\"", "back\\slash", "tab\there"]),
        ),
        (
            "colorDomain",
            SpecValue::Array(vec![
                SpecValue::Bool(true),
                SpecValue::Null,
                SpecValue::Integer(3),
            ]),
        ),
        ("colorRange", SpecValue::Array(vec![])),
    ];
    for (key, value) in cases {
        for text in [WITH_SCALE, WITH_DOMAIN] {
            let edit = set_value("root/vconcat[1]", key, value.clone());
            let written = write_chart_edit(text, &edit)
                .unwrap_or_else(|e| panic!("{key}: {value:?} is written: {e}"));
            let read_back = parse(&written);
            assert_eq!(read_back, applied_fresh(text, &edit), "{key}: {value:?}");
            let plot = edit::plot_at_path(&read_back, "root/vconcat[1]").expect("the plot");
            assert_eq!(
                plot.attributes.get(key),
                Some(&value),
                "{key} holds the value the edit carried"
            );
        }
    }
}

/// Text the parser would read back as some other chart is refused rather than
/// returned: `plot` is the key that makes a mapping a plot, and `apply` treats
/// it as one more attribute.
#[test]
fn text_that_reads_back_as_another_chart_is_refused() {
    let edit = set("root/vconcat[1]", "plot", "dot");
    assert_eq!(
        write_chart_edit(WITH_SCALE, &edit),
        Err(ChartTextRefusal::ReadsBackDifferently {
            key: "plot".to_string()
        })
    );
}

// ------------------------------------------------ the shelf's edits, written

/// The leading countries backdrop mark written by the generator ahead of the
/// hero map's two dot layers.
const GENERATED_BACKDROP: &str = concat!(
    "      - mark: geo\n",
    "        data: { from: countries, filter: \"iso_a3 <> 'ATA'\" }\n",
    "        fill: \"#7f7a7530\"\n",
    "        stroke: \"var(--plot-background)\"\n",
    "        strokeWidth: 0.5\n",
);

/// What the shelf's edit returns for `median_income` put on the generated
/// map's x (where mark 0 is the countries backdrop): a set channel on each of
/// its two dot layers, the projection taken out, and the leading backdrop mark
/// removed, in that order.
fn income_on_x() -> Vec<ChartEdit> {
    vec![
        channel(HERO, 1, "x", "median_income"),
        channel(HERO, 2, "x", "median_income"),
        remove(HERO, "projectionType"),
        ChartEdit::RemoveMark {
            plot: ComponentPath(HERO.to_string()),
            mark_ordinal: 0,
        },
    ]
}

/// What the shelf's edit returns for `longitude` put back on the map's x after
/// [`income_on_x`]: a set channel on each dot layer (now ordinals 0 and 1),
/// the projection set, and the countries backdrop re-inserted at mark 0.
fn longitude_on_x() -> Vec<ChartEdit> {
    let generated = parse(GENERATED);
    let hero = edit::plot_at_path(&generated, HERO).expect("hero plot");
    let backdrop = match &hero.items[0] {
        brightfield_spec::ast::Component::Mark(m) => m.clone(),
        other => panic!("expected leading backdrop mark, got {other:?}"),
    };
    vec![
        channel(HERO, 0, "x", "longitude"),
        channel(HERO, 1, "x", "longitude"),
        set(HERO, "projectionType", "equirectangular"),
        ChartEdit::InsertMark {
            plot: ComponentPath(HERO.to_string()),
            mark_ordinal: 0,
            mark: Box::new(backdrop),
        },
    ]
}

/// **`median_income` on the generated map's x** changes both dot layers' `x:`
/// lines, keeping the quotes the generator wrote them in, and takes the
/// leading countries backdrop and `projectionType:` line out. Every other
/// line, the header comment and the comment on each tile included, is byte for
/// byte.
#[test]
fn putting_median_income_on_x_changes_both_layers_and_takes_the_projection_out() {
    let written = write_all(GENERATED, &income_on_x());

    let expected = GENERATED
        .replace(GENERATED_BACKDROP, "")
        .replace("        x: 'longitude'\n", "        x: 'median_income'\n")
        .replace("      projectionType: equirectangular\n", "");
    assert_eq!(written, expected);
    assert!(written.starts_with("# Brightfield wrote this dashboard"));

    let mut spec = parse(GENERATED);
    for edit in income_on_x() {
        edit::apply_for_fresh_load(&mut spec, &edit).expect("the shelf's edits apply");
    }
    assert_eq!(
        parse(&written),
        spec,
        "the text reads back as the edited chart"
    );
}

/// **`longitude` put back on x after that** gives the backdrop-free text byte
/// for byte when no backdrop is removed/re-inserted, and on the full generated
/// capture with the countries backdrop parses back to the exact generated spec
/// while leaving surrounding sections verbatim.
#[test]
fn putting_longitude_back_on_x_gives_the_text_the_generator_wrote() {
    let no_backdrop = GENERATED.replace(GENERATED_BACKDROP, "");
    let away_no_backdrop = vec![
        channel(HERO, 0, "x", "median_income"),
        channel(HERO, 1, "x", "median_income"),
        remove(HERO, "projectionType"),
    ];
    let back_no_backdrop = vec![
        channel(HERO, 0, "x", "longitude"),
        channel(HERO, 1, "x", "longitude"),
        set(HERO, "projectionType", "equirectangular"),
    ];
    let rebound_no_backdrop = write_all(&no_backdrop, &away_no_backdrop);
    assert_ne!(rebound_no_backdrop, no_backdrop);
    assert_eq!(
        write_all(&rebound_no_backdrop, &back_no_backdrop),
        no_backdrop
    );

    let rebound = write_all(GENERATED, &income_on_x());
    assert_ne!(rebound, GENERATED);
    let restored = write_all(&rebound, &longitude_on_x());
    assert_eq!(
        parse(&restored),
        parse(GENERATED),
        "re-inserting the backdrop restores the generated spec"
    );
    let (orig_head, orig_tail) = GENERATED.split_once("    - plot:\n").expect("hero start");
    let (rest_head, rest_tail) = restored.split_once("    - plot:\n").expect("restored hero");
    assert_eq!(rest_head, orig_head);
    let (_, orig_after) = orig_tail.split_once("    - vspace: 0\n").expect("after");
    let (_, rest_after) = rest_tail.split_once("    - vspace: 0\n").expect("after");
    assert_eq!(rest_after, orig_after);
}

/// **`median_house_value` on the map's colour** adds one
/// `fill: median_house_value` line to the highlighted layer, the one that reads
/// through the selection, and changes no other line.
#[test]
fn a_column_on_the_maps_colour_adds_one_fill_line_to_the_highlighted_layer() {
    let edit = channel(HERO, 2, "fill", "median_house_value");
    let written = write_chart_edit(GENERATED, &edit).expect("the edit is written");

    assert_eq!(
        changed_lines(GENERATED, &written),
        vec![(None, Some("        fill: median_house_value".to_string()))]
    );
    // The line lands inside the second layer, after its `y:`, and not in the
    // ghost layer, which keeps its one `fill:`.
    let highlighted = "      - mark: dot\n        data: { from: opened, filterBy: $sel }\n        x: 'longitude'\n        y: 'latitude'\n";
    assert_eq!(
        written,
        GENERATED.replace(
            highlighted,
            &format!("{highlighted}        fill: median_house_value\n")
        )
    );
    assert_eq!(parse(&written), applied_fresh(GENERATED, &edit));
}

/// A set channel is written, not refused by kind, on a mark that carries the
/// channel and on one that does not.
#[test]
fn a_set_channel_is_not_refused_by_kind() {
    for edit in [
        channel("root/vconcat[0]", 0, "y", "c"),
        channel("root/vconcat[0]", 0, "stroke", "c"),
    ] {
        let written = write_chart_edit(WITH_SCALE, &edit)
            .unwrap_or_else(|e| panic!("{edit:?} is written: {e}"));
        assert_ne!(written, WITH_SCALE);
        assert_eq!(parse(&written), applied_fresh(WITH_SCALE, &edit));
    }
}

/// A column whose name the value's quotes cannot hold is written in the
/// serialiser's spelling instead, and reads back as the column.
#[test]
fn a_column_the_quotes_cannot_hold_is_written_in_the_serialisers_spelling() {
    let text = WITH_SCALE.replace("        y: b\n", "        y: 'b'\n");
    let edit = channel("root/vconcat[0]", 0, "y", "it's");
    let written = write_chart_edit(&text, &edit).expect("the edit is written");
    assert_eq!(
        written,
        text.replace("        y: 'b'\n", "        y: it's\n")
    );
    assert_eq!(parse(&written), applied_fresh(&text, &edit));
}

/// Taking out an attribute takes out its line and nothing else: the comment
/// flush above it, which arcform's rule of comment ownership would take with
/// it, stays, and so do the comment after the plot's last attribute, the
/// comment on a kept line and the comment on each tile.
#[test]
fn a_comment_flush_above_a_removed_line_stays_and_so_do_the_rest() {
    let text = "\
vconcat:
  # the tile
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
    # log until the outliers are gone
    yScale: log
    width: 300   # the column's width
    # a note under the last attribute
  # the next tile
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: c
";
    let edit = remove("root/vconcat[0]", "yScale");
    let written = write_chart_edit(text, &edit).expect("the edit is written");
    assert_eq!(written, text.replace("    yScale: log\n", ""));
    assert_eq!(parse(&written), applied_fresh(text, &edit));
}

/// A comment of several lines flush above a removed line stays whole, a
/// section comment at the mapping's parent indent among them, and a comment
/// with the same words elsewhere in the file does not stand in for it.
#[test]
fn a_comment_of_several_lines_above_a_removed_line_stays_whole() {
    let text = "\
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
# the axes
# log until the outliers are gone
yScale: log
# log until the outliers are gone
width: 300
";
    let edit = remove("root", "yScale");
    let written = write_chart_edit(text, &edit).expect("the edit is written");
    assert_eq!(written, text.replace("yScale: log\n", ""));
    assert_eq!(parse(&written), applied_fresh(text, &edit));
}

/// Taking out the colour legend keeps the comment flush above its item.
#[test]
fn taking_out_the_colour_legend_keeps_the_comment_above_it() {
    let text = "\
plot:
  - mark: dot
    data: { from: t }
    x: a
    fill: b
  # the key to the colours
  - legend: color
width: 300
";
    let edit = ChartEdit::RemoveColourLegend {
        plot: ComponentPath("root".to_string()),
    };
    let written = write_chart_edit(text, &edit).expect("the edit is written");
    assert_eq!(written, text.replace("  - legend: color\n", ""));
    assert_eq!(parse(&written), applied_fresh(text, &edit));
}

/// An attribute the plot takes from `plotDefaults:` has no line in the plot to
/// take out, and the removal is refused rather than written as nothing.
#[test]
fn a_removal_of_an_attribute_the_plot_inherits_is_refused() {
    let text = format!("plotDefaults:\n  yScale: log\n{WITH_SCALE}");
    let edit = remove("root/vconcat[1]", "yScale");
    let refusal = write_chart_edit(&text, &edit).expect_err("the removal is refused");
    assert_eq!(
        refusal,
        ChartTextRefusal::Inherited {
            key: "yScale".to_string()
        }
    );
    assert!(refusal.to_string().contains("plotDefaults"), "{refusal}");
}

/// A mark ordinal counts marks, not the `plot:` list's items: with an
/// interactor listed first, the first mark is the list's second item, and the
/// channel lands on it.
#[test]
fn a_channel_on_a_mark_listed_after_an_interactor_lands_on_that_mark() {
    let text = "\
plot:
  - select: intervalX
    as: $s
  - mark: dot
    data: { from: t }
    x: a
    y: b
width: 300
";
    let edit = channel("root", 0, "y", "c");
    let written = write_chart_edit(text, &edit).expect("the edit is written");
    assert_eq!(written, text.replace("    y: b\n", "    y: c\n"));
    assert_eq!(parse(&written), applied_fresh(text, &edit));
}

// ------------------------------------------------------- the colour legend

/// On the generated map, a colour legend is one `- legend: color` line after
/// the last item of the hero's list, in the list's own indent, and the rest of
/// the file — the header comment and the comment above each tile — is
/// byte-identical. The text parses with no warning to the spec the reducer
/// makes, whose last item on the hero is the legend.
#[test]
fn a_colour_legend_on_the_generated_map_adds_one_line_after_the_last_item() {
    let edit = legend(HERO);
    let written = write_chart_edit(GENERATED, &edit).expect("the edit is written");

    // The hero's plot attributes follow its list, so the line goes before them.
    let expected = insert_before(GENERATED, "      width: 620", "      - legend: color");
    assert_eq!(written, expected);
    assert_eq!(
        changed_lines(GENERATED, &written),
        [(None, Some("      - legend: color".to_string()))],
        "the edit changed a line other than the one it added"
    );
    assert!(written.starts_with("# Brightfield wrote this dashboard"));
    assert!(written.contains(NEXT_TILE_COMMENT), "a tile's comment went");

    let parsed = parse_spec(&written, Format::Yaml).expect("the written text parses");
    assert!(
        parsed.warnings.is_empty(),
        "the file holding the legend item parses with warnings: {:?}",
        parsed.warnings
    );
    let spec = parsed.spec;
    assert_eq!(spec, applied_fresh(GENERATED, &edit));
    let hero = edit::plot_at_path(&spec, HERO).expect("the hero");
    assert!(
        matches!(
            hero.items.last(),
            Some(brightfield_spec::ast::Component::Legend(l))
                if l.channel == brightfield_spec::vocab::LegendChannel::Color
        ),
        "the last item of the hero is {:?}, not the colour legend",
        hero.items.last()
    );
}

/// A hand-kept chart indents its lists another way than the generator does, and
/// keeps a comment under the last item. The line takes the indent the list's
/// items already have, which is not the generated map's, goes above the comment
/// that closes the list, and leaves every other byte alone.
#[test]
fn a_colour_legend_takes_the_indent_of_the_list_it_joins_and_leaves_the_comments() {
    let text = "\
# A hand-kept chart.
vconcat:
  # the first tile
  - plot:
        - mark: dot
          data: { from: t }   # the readings
          x: a
          fill: b
        # the marks end here
    width: 300
  # the second tile
  - plot:
        - mark: dot
          data: { from: t }
          x: a
    width: 300
";
    let edit = legend("root/vconcat[0]");
    let written = write_chart_edit(text, &edit).expect("the edit is written");

    assert_eq!(
        written,
        text.replace(
            "          fill: b\n",
            "          fill: b\n        - legend: color\n"
        )
    );
    assert_eq!(parse(&written), applied_fresh(text, &edit));
}

/// A plot that already holds the item is the spec as it was, so the text comes
/// back byte for byte, and a second edit on the text the first wrote changes
/// nothing.
#[test]
fn a_colour_legend_on_a_plot_that_holds_one_returns_the_text_unchanged() {
    let edit = legend(HERO);
    let once = write_chart_edit(GENERATED, &edit).expect("the edit is written");

    let twice = write_chart_edit(&once, &edit).expect("the edit is written again");

    assert_eq!(twice, once, "a second legend was written");
    assert_eq!(once.matches("legend: color").count(), 1);
}

/// A plot whose items are written as a flow list has no line to put the legend
/// on, and the edit is refused rather than written into the wrong place.
#[test]
fn a_colour_legend_on_a_flow_list_is_refused() {
    let text = "plot: [ { mark: dot, data: { from: t }, x: a } ]\nwidth: 300\n";

    let refusal = write_chart_edit(text, &legend("root")).expect_err("a flow list is refused");

    assert!(
        matches!(&refusal, ChartTextRefusal::Splice { detail } if detail.contains("block list")),
        "the refusal is {refusal:?}, not the writer's own for a list it cannot indent"
    );
}

// ----------------------------------------------- the colour legend, taken out

/// On the generated map, taking the colour legend out of a file that holds it
/// is the one `- legend: color` line gone, and the rest of the file — the header
/// comment, the comment above each tile — is byte-identical. The text parses
/// to the spec the reducer makes, and it is the text the generator wrote:
/// writing the legend in and taking it out leaves nothing behind.
#[test]
fn taking_the_colour_legend_off_the_generated_map_takes_out_one_line() {
    let with = write_chart_edit(GENERATED, &legend(HERO)).expect("the legend is written in");
    let edit = unlegend(HERO);

    let written = write_chart_edit(&with, &edit).expect("the edit is written");

    assert_eq!(
        changed_lines(&with, &written),
        [(Some("      - legend: color".to_string()), None)],
        "the edit changed a line other than the one it took out"
    );
    assert_eq!(written, GENERATED);
    assert!(written.starts_with("# Brightfield wrote this dashboard"));
    assert!(written.contains(NEXT_TILE_COMMENT), "a tile's comment went");
    assert_eq!(written.matches("legend:").count(), 0);
    assert_eq!(parse(&written), applied_fresh(&with, &edit));
    let hero = edit::plot_at_path(&parse(&written), HERO)
        .expect("the hero")
        .clone();
    assert!(
        hero.items
            .iter()
            .all(|c| !matches!(c, brightfield_spec::ast::Component::Legend(_))),
        "the hero still holds a legend: {:?}",
        hero.items
    );
}

/// A hand-kept chart keeps its legend between two marks and a blank line after
/// it. The removal takes out the legend's line and that blank line, so the
/// marks do not stand a line further apart, and not another line of the plot:
/// the comment at the head of the file, the comment on the mark's line, and the
/// comment above the second mark are in the text still. Put back with the edit
/// to right, the line comes back after the list's last item, above the comment
/// that closes the list.
#[test]
fn taking_a_colour_legend_off_a_hand_kept_chart_takes_its_line_and_the_blank_one_after() {
    let text = "\
# A hand-kept chart.
vconcat:
  # the first tile
  - plot:
        - mark: dot
          data: { from: t }   # the readings
          x: a
          fill: b
        - legend: color

        # the line over it
        - mark: line
          data: { from: t }
          x: a
          y: b
        # the marks end here
    width: 300
  # the second tile
  - plot:
        - mark: dot
          data: { from: t }
          x: a
    width: 300
";
    let edit = unlegend("root/vconcat[0]");

    let written = write_chart_edit(text, &edit).expect("the edit is written");

    assert_eq!(written, text.replace("        - legend: color\n\n", ""));
    assert_eq!(
        changed_lines(text, &written),
        [
            (Some("        - legend: color".to_string()), None),
            (Some(String::new()), None),
        ],
        "the edit changed a line other than the legend's and the blank one after it"
    );
    for kept in [
        "# A hand-kept chart.",
        "# the first tile",
        "# the readings",
        "# the line over it",
        "# the marks end here",
        "# the second tile",
    ] {
        assert!(written.contains(kept), "the comment {kept:?} went");
    }
    assert_eq!(parse(&written), applied_fresh(text, &edit));

    let put_back = write_chart_edit(&written, &legend("root/vconcat[0]")).expect("it is put back");
    assert_eq!(
        put_back,
        written.replace(
            "          y: b\n",
            "          y: b\n        - legend: color\n"
        ),
        "the item should return at the end of the plot's list, above the comment closing it"
    );
}

/// A plot that holds no colour legend is the spec as it was, so the text comes
/// back byte for byte.
#[test]
fn taking_a_colour_legend_off_a_plot_that_holds_none_returns_the_text_unchanged() {
    let written = write_chart_edit(GENERATED, &unlegend(HERO)).expect("the edit is written");

    assert_eq!(written, GENERATED);
}

/// A plot that lists two colour legends has both taken out, and the legend for
/// another channel between them stays. The second is taken out of the text the
/// first left, so the batch goes last item first.
#[test]
fn taking_the_colour_legend_off_a_plot_that_lists_it_twice_takes_both_lines() {
    let text = "\
plot:
  - legend: color
  - mark: dot
    data: { from: t }
    x: a
  - legend: opacity
  - legend: color
width: 300
";
    let edit = unlegend("root");

    let written = write_chart_edit(text, &edit).expect("the edit is written");

    assert_eq!(
        written,
        "plot:\n  - mark: dot\n    data: { from: t }\n    x: a\n  - legend: opacity\nwidth: 300\n"
    );
    assert_eq!(parse(&written), applied_fresh(text, &edit));
}

/// A flow list has lines for neither the item nor its neighbours, and arcform
/// refuses to take an element out of one, so the edit is refused and not
/// written into the wrong place.
#[test]
fn taking_a_colour_legend_off_a_flow_list_is_refused() {
    let text = "plot: [ { mark: dot, data: { from: t }, x: a }, { legend: color } ]\nwidth: 300\n";

    let refusal = write_chart_edit(text, &unlegend("root")).expect_err("a flow list is refused");

    assert!(
        matches!(&refusal, ChartTextRefusal::Splice { .. }),
        "the refusal is {refusal:?}, not arcform's own for a flow collection"
    );
}

fn place(plot: &str, at: LegendPlacement) -> ChartEdit {
    ChartEdit::PlaceColourLegend {
        plot: ComponentPath(plot.to_string()),
        at,
    }
}

/// A chart file whose root is the plot, with its legend to the right: a
/// comment at the head of the file, a comment on the plot's mark, a comment at
/// the end of a mark's line, and a legend item carrying an option.
const PLOT_AT_ROOT: &str = "\
# Income against value, coloured by age.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
plot:
  # the points
  - mark: dot
    data: { from: t }
    x: a   # income, in tens of thousands
    y: b
    fill: c
  - legend: color
    label: Age
width: 300
";

/// [`PLOT_AT_ROOT`] with its legend below.
const PLOT_AT_ROOT_BELOW: &str = "\
# Income against value, coloured by age.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
vconcat:
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income, in tens of thousands
        y: b
        fill: c
    width: 300
    name: chart
  - legend: color
    for: chart
    label: Age
";

/// [`PLOT_AT_ROOT_BELOW`] with its legend to the right again: the file it
/// started as, with the name the move to below gave the plot.
const PLOT_AT_ROOT_RIGHT_AGAIN: &str = "\
# Income against value, coloured by age.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
plot:
  # the points
  - mark: dot
    data: { from: t }
    x: a   # income, in tens of thousands
    y: b
    fill: c
  - legend: color
    label: Age
width: 300
name: chart
";

/// [`PLOT_AT_ROOT_BELOW`] with no legend.
const PLOT_AT_ROOT_NONE: &str = "\
# Income against value, coloured by age.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
plot:
  # the points
  - mark: dot
    data: { from: t }
    x: a   # income, in tens of thousands
    y: b
    fill: c
width: 300
name: chart
";

/// [`PLOT_AT_ROOT_NONE`] with its legend below: the legend carries its `for:`
/// and no other option, since there was no item to carry options from.
const PLOT_AT_ROOT_NONE_BELOW: &str = "\
# Income against value, coloured by age.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
vconcat:
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income, in tens of thousands
        y: b
        fill: c
    width: 300
    name: chart
  - legend: color
    for: chart
";

/// A chart file where the plot is an entry of an `hconcat`, with its legend to
/// the right, the same three comments, a comment above the entry, and a second
/// plot that holds the name `chart`.
const PLOT_IN_CONCAT: &str = "\
# Two views of one table.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  # the scatter
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income
        y: b
        fill: c
      - legend: color
    width: 300
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
    name: chart
";

/// [`PLOT_IN_CONCAT`] with the first plot's legend below. `chart` is the other
/// plot's, so this one is `chart-2`.
const PLOT_IN_CONCAT_BELOW: &str = "\
# Two views of one table.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  # the scatter
  - vconcat:
      - plot:
          # the points
          - mark: dot
            data: { from: t }
            x: a   # income
            y: b
            fill: c
        width: 300
        name: chart-2
      - legend: color
        for: chart-2
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
    name: chart
";

/// [`PLOT_IN_CONCAT_BELOW`] with the legend to the right again.
const PLOT_IN_CONCAT_RIGHT_AGAIN: &str = "\
# Two views of one table.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  # the scatter
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income
        y: b
        fill: c
      - legend: color
    width: 300
    name: chart-2
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
    name: chart
";

/// [`PLOT_IN_CONCAT_BELOW`] with no legend.
const PLOT_IN_CONCAT_NONE: &str = "\
# Two views of one table.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  # the scatter
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income
        y: b
        fill: c
    width: 300
    name: chart-2
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
    name: chart
";

/// `edit` written into `before` is `expected` byte for byte, and the text reads
/// back as the spec the fresh-load reducer makes of `before`'s parse.
fn assert_written(before: &str, edit: &ChartEdit, expected: &str) {
    let written = write_chart_edit(before, edit).unwrap_or_else(|e| panic!("{edit:?}: {e}"));
    assert_eq!(written, expected, "{edit:?}");
    assert_eq!(parse(&written), applied_fresh(before, edit), "{edit:?}");
}

/// **Each move, written into a chart file whose root is the plot, keeps the
/// comment at the head of the file, the comment on the plot's mark and the
/// comment at the end of the mark's line, and the text parses to the spec the
/// edit made.** Right to below, below back to right, below to none, and none to
/// below, each a whole file compared byte for byte.
#[test]
fn each_legend_move_on_a_plot_at_the_root_keeps_the_files_comments() {
    assert_written(
        PLOT_AT_ROOT,
        &place("root", LegendPlacement::Below),
        PLOT_AT_ROOT_BELOW,
    );
    assert_written(
        PLOT_AT_ROOT_BELOW,
        &place("root/vconcat[0]", LegendPlacement::Right),
        PLOT_AT_ROOT_RIGHT_AGAIN,
    );
    assert_written(
        PLOT_AT_ROOT_BELOW,
        &place("root/vconcat[0]", LegendPlacement::None),
        PLOT_AT_ROOT_NONE,
    );
    assert_written(
        PLOT_AT_ROOT_NONE,
        &place("root", LegendPlacement::Below),
        PLOT_AT_ROOT_NONE_BELOW,
    );
}

/// Taking a legend out keeps the comment flush above it. From the right, the
/// comment stays where the plot's legend item was. From below, to none or to
/// the right, the legend leaves the `vconcat` first and the comment stays
/// there, so when the plot's lines are lifted back into the `vconcat`'s place
/// the comment follows them, and in an `hconcat` heads the next entry.
#[test]
fn taking_a_legend_out_from_either_place_keeps_the_comment_above_it() {
    let right = PLOT_AT_ROOT.replace("  - legend: color\n", "  # the key\n  - legend: color\n");
    assert_written(
        &right,
        &place("root", LegendPlacement::None),
        &right.replace("  - legend: color\n    label: Age\n", ""),
    );
    let below =
        PLOT_AT_ROOT_BELOW.replace("  - legend: color\n", "  # the key\n  - legend: color\n");
    assert_written(
        &below,
        &place("root/vconcat[0]", LegendPlacement::None),
        &format!("{PLOT_AT_ROOT_NONE}# the key\n"),
    );
    assert_written(
        &below,
        &place("root/vconcat[0]", LegendPlacement::Right),
        &format!("{PLOT_AT_ROOT_RIGHT_AGAIN}# the key\n"),
    );
    let concat = PLOT_IN_CONCAT_BELOW.replace(
        "      - legend: color\n",
        "      # the key\n      - legend: color\n",
    );
    assert_written(
        &concat,
        &place("root/hconcat[0]/vconcat[0]", LegendPlacement::None),
        &PLOT_IN_CONCAT_NONE.replace(
            "  - plot:\n      - mark: line",
            "  # the key\n  - plot:\n      - mark: line",
        ),
    );
}

/// **The same four moves on a plot that is an entry of an `hconcat`**, where
/// the `vconcat` takes the entry's place under the comment above it, and the
/// plot is named past the name the other plot holds.
#[test]
fn each_legend_move_on_a_plot_in_a_concat_keeps_the_files_comments() {
    assert_written(
        PLOT_IN_CONCAT,
        &place("root/hconcat[0]", LegendPlacement::Below),
        PLOT_IN_CONCAT_BELOW,
    );
    assert_written(
        PLOT_IN_CONCAT_BELOW,
        &place("root/hconcat[0]/vconcat[0]", LegendPlacement::Right),
        PLOT_IN_CONCAT_RIGHT_AGAIN,
    );
    assert_written(
        PLOT_IN_CONCAT_BELOW,
        &place("root/hconcat[0]/vconcat[0]", LegendPlacement::None),
        PLOT_IN_CONCAT_NONE,
    );
    assert_written(
        PLOT_IN_CONCAT_NONE,
        &place("root/hconcat[0]", LegendPlacement::Below),
        PLOT_IN_CONCAT_BELOW,
    );
}

/// **From below on a `vconcat` that holds another entry, the move to right
/// takes the standalone legend out and puts the item in the plot, and the
/// other entry and the `vconcat` stay where they were.**
#[test]
fn a_legend_moved_right_beside_another_entry_leaves_the_vconcat_in_the_text() {
    let text = "\
vconcat:
  - plot:
      - mark: dot   # the points
        data: { from: t }
        x: a
        fill: c
    name: scatter
  - legend: color
    for: scatter
    label: Age
  # the trend
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
";
    let expected = "\
vconcat:
  - plot:
      - mark: dot   # the points
        data: { from: t }
        x: a
        fill: c
      - legend: color
        label: Age
    name: scatter
  # the trend
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
";
    assert_written(
        text,
        &place("root/vconcat[0]", LegendPlacement::Right),
        expected,
    );
}

/// **After a move to below, a set channel of `x` addressed to the plot at its
/// new path applies through the fresh-load reducer the shelf uses and is
/// written, and the text parses to both changes.** The reload gate would
/// refuse the rebind, which changes the derived axis title; the fresh-load
/// reducer does not.
#[test]
fn a_channel_set_on_the_plot_at_its_path_after_a_move_below_is_written() {
    let below = place("root", LegendPlacement::Below);
    let moved = plot_path_after(&parse(PLOT_AT_ROOT), &below);
    assert_eq!(moved, "root/vconcat[0]");
    let rebind = channel(&moved, 0, "x", "c");

    let mut spec = parse(PLOT_AT_ROOT);
    edit::apply_for_fresh_load(&mut spec, &below).expect("the move applies");
    assert_eq!(
        apply(&mut spec.clone(), &rebind),
        Err(RefuseReason::WouldChangeAxisTitle),
        "the reload gate accepts the rebind, so the test cannot tell the fresh-load reducer from it"
    );
    edit::apply_for_fresh_load(&mut spec, &rebind).expect("the rebind applies");

    let written = write_all(PLOT_AT_ROOT, &[below, rebind]);

    assert_eq!(
        written,
        PLOT_AT_ROOT_BELOW.replace(
            "x: a   # income, in tens of thousands",
            "x: c   # income, in tens of thousands"
        )
    );
    assert_eq!(parse(&written), spec);
}

/// **A plot drawn below that also holds a colour legend item is left with one
/// legend to the right, or none.** The file is not one a move writes, but an
/// analyst can write it: to right takes the standalone legend out and does not
/// write a second item, and to none takes both out.
#[test]
fn a_plot_below_that_also_holds_an_item_is_left_with_one_legend_or_none() {
    let text = "\
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        fill: c
      - legend: color
    name: scatter
  - legend: color
    for: scatter
";
    let plot = "root/vconcat[0]";
    assert_written(
        text,
        &place(plot, LegendPlacement::Right),
        "\
plot:
  - mark: dot
    data: { from: t }
    x: a
    fill: c
  - legend: color
name: scatter
",
    );
    assert_written(
        text,
        &place(plot, LegendPlacement::None),
        "\
plot:
  - mark: dot
    data: { from: t }
    x: a
    fill: c
name: scatter
",
    );
}

/// Two plots in one `vconcat`, each with its own colour legend drawn under it:
/// plot, legend, plot, legend. The legends carry different labels, so a legend
/// read as the other plot's shows in what a move writes.
const TWO_BELOW: &str = "\
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        fill: c
    name: first
  - legend: color
    for: first
    label: First
  - plot:
      - mark: dot
        data: { from: t }
        x: b
        fill: c
    name: second
  - legend: color
    for: second
    label: Second
";

/// [`TWO_BELOW`] with the second plot's legend to its right.
const TWO_BELOW_SECOND_RIGHT: &str = "\
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        fill: c
    name: first
  - legend: color
    for: first
    label: First
  - plot:
      - mark: dot
        data: { from: t }
        x: b
        fill: c
      - legend: color
        label: Second
    name: second
";

/// [`TWO_BELOW`] with the second plot's legend taken out.
const TWO_BELOW_SECOND_NONE: &str = "\
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        fill: c
    name: first
  - legend: color
    for: first
    label: First
  - plot:
      - mark: dot
        data: { from: t }
        x: b
        fill: c
    name: second
";

/// **Moving one plot's legend out from below deletes that plot's legend from
/// the text and no other.** The first plot's legend stays under the first plot,
/// and the second plot's item carries the second legend's own label.
#[test]
fn a_legend_moved_out_from_below_leaves_the_other_plots_legend_in_the_text() {
    assert_written(
        TWO_BELOW,
        &place("root/vconcat[2]", LegendPlacement::Right),
        TWO_BELOW_SECOND_RIGHT,
    );
    assert_written(
        TWO_BELOW,
        &place("root/vconcat[2]", LegendPlacement::None),
        TWO_BELOW_SECOND_NONE,
    );
}

/// **A move to where the legend already is writes the text it was given, byte
/// for byte**, comments and all, and a plot among others is left alone.
#[test]
fn a_move_below_from_below_writes_the_text_unchanged() {
    assert_written(
        PLOT_AT_ROOT_BELOW,
        &place("root/vconcat[0]", LegendPlacement::Below),
        PLOT_AT_ROOT_BELOW,
    );
    assert_written(
        TWO_BELOW,
        &place("root/vconcat[2]", LegendPlacement::Below),
        TWO_BELOW,
    );
}

/// A chart file whose root is the plot, with a key of each kind the spec holds
/// at the root beside the plot's own: `meta`, `data`, `params`, `config` and
/// `plotDefaults`, each with a comment on a line of its own.
const SPEC_KEYS_AT_ROOT: &str = "\
meta:
  title: Income against value   # the heading
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
params:
  brush: { select: crossfilter }
config:
  background: \"#ffffff\"
plotDefaults:
  height: 200
plot:
  - mark: dot
    data: { from: t }
    x: a
    y: b
    fill: c
  - legend: color
    label: Age
width: 300
";

/// [`SPEC_KEYS_AT_ROOT`] with the legend below: the five keys stay at the root
/// where they were, and the plot's own lines are what the `vconcat` holds.
const SPEC_KEYS_AT_ROOT_BELOW: &str = "\
meta:
  title: Income against value   # the heading
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
params:
  brush: { select: crossfilter }
config:
  background: \"#ffffff\"
plotDefaults:
  height: 200
vconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
        fill: c
    width: 300
    name: chart
  - legend: color
    for: chart
    label: Age
";

/// **A move to below, on a plot at the root, nests the plot's lines and leaves
/// each of the spec's own root keys where it was.** A key read as the plot's
/// would be nested under the `vconcat` and the file would no longer parse to
/// the chart it was.
#[test]
fn a_move_below_on_a_plot_at_the_root_leaves_the_specs_root_keys_in_place() {
    assert_written(
        SPEC_KEYS_AT_ROOT,
        &place("root", LegendPlacement::Below),
        SPEC_KEYS_AT_ROOT_BELOW,
    );
}

/// Two plots that share their marks by a YAML alias: the second reads the
/// first's list, legend item and all.
const SHARED_MARKS: &str = "\
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  - plot: &marks
      - mark: dot
        data: { from: t }
        x: a
        fill: c
      - legend: color
    name: left
  - plot: *marks
    name: right
";

/// **A placement whose splice writes a file that reads back as a different
/// chart is refused, and nothing is written.** Taking the legend item out of
/// the list the second plot shares takes it out of both plots, and the reducer
/// took it out of the first alone.
#[test]
fn a_placement_whose_splice_reads_back_differently_is_refused() {
    let edit = place("root/hconcat[0]", LegendPlacement::None);
    let reducer_made = applied_fresh(SHARED_MARKS, &edit);
    assert_ne!(
        reducer_made,
        parse(SHARED_MARKS),
        "the move changes the first plot"
    );

    let refusal =
        write_chart_edit(SHARED_MARKS, &edit).expect_err("the shared list is not written");

    assert!(
        matches!(&refusal, ChartTextRefusal::ReadsBackDifferently { key } if key == "legend"),
        "the refusal is {refusal:?}"
    );
}

/// A chart file with a standalone `legend: color` (no `for:`) beside the sole
/// coloured plot in an `hconcat`, with comments and a `label:` option on the
/// legend.
const STANDALONE_NO_FOR_TEXT: &str = "\
# Income against value, coloured by age.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income, in tens of thousands
        y: b
        fill: c
    width: 300
  - legend: color
    label: Age
";

/// **Moving a standalone no-`for:` colour legend writes the file without
/// duplicating the legend and keeps comments and legend options.**
#[test]
fn moving_a_standalone_no_for_colour_legend_rewrites_without_duplicating() {
    let plot = "root/hconcat[0]";

    // Already at right: byte-for-byte unchanged.
    assert_written(
        STANDALONE_NO_FOR_TEXT,
        &place(plot, LegendPlacement::Right),
        STANDALONE_NO_FOR_TEXT,
    );

    // To below: standalone legend is deleted, the two-entry hconcat lifts to
    // the plot, and the plot is wrapped in a vconcat with the carried label.
    assert_written(
        STANDALONE_NO_FOR_TEXT,
        &place(plot, LegendPlacement::Below),
        PLOT_AT_ROOT_BELOW,
    );

    // To none: standalone legend is deleted and the two-entry hconcat lifts to
    // the plot with no legend left.
    assert_written(
        STANDALONE_NO_FOR_TEXT,
        &place(plot, LegendPlacement::None),
        "\
# Income against value, coloured by age.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
plot:
  # the points
  - mark: dot
    data: { from: t }
    x: a   # income, in tens of thousands
    y: b
    fill: c
width: 300
",
    );

    // With another plot in the hconcat, the hconcat stays and only the
    // standalone legend is removed or moved under the coloured plot.
    let with_sibling = "\
# Two views of one table.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  # the scatter
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income
        y: b
        fill: c
    width: 300
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
        fill: \"#aaaaaa\"
    name: chart
  - legend: color
    label: Age
";
    assert_written(
        with_sibling,
        &place(plot, LegendPlacement::None),
        "\
# Two views of one table.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  # the scatter
  - plot:
      # the points
      - mark: dot
        data: { from: t }
        x: a   # income
        y: b
        fill: c
    width: 300
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
        fill: \"#aaaaaa\"
    name: chart
",
    );
    assert_written(
        with_sibling,
        &place(plot, LegendPlacement::Below),
        "\
# Two views of one table.
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  # the scatter
  - vconcat:
      - plot:
          # the points
          - mark: dot
            data: { from: t }
            x: a   # income
            y: b
            fill: c
        width: 300
        name: chart-2
      - legend: color
        for: chart-2
        label: Age
  - plot:
      - mark: line
        data: { from: t }
        x: a
        y: b
        fill: \"#aaaaaa\"
    name: chart
",
    );
}

/// A dashboard holding an inline plot beside a `chart:` entry with a trailing
/// comment, plus a second nested flow-style `chart:` entry.
const DASHBOARD_WITH_NAMED_CHARTS: &str = "\
# Mixed dashboard
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  - plot:
      # inline points
      - mark: dot
        data: { from: t }
        x: 'a'
        y: b
        fill: c
    width: 300
    height: 240
  - chart: view   # kept byte for byte
  - vconcat:
      - { chart: summary }
";

#[test]
fn inline_plot_edits_beside_chart_entries_keep_named_charts_byte_for_byte() {
    let scale = set("root/hconcat[0]", "xScale", "log");
    let written = write_chart_edit(DASHBOARD_WITH_NAMED_CHARTS, &scale)
        .expect("scale edit on inline plot succeeds");
    assert_eq!(
        written,
        "\
# Mixed dashboard
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  - plot:
      # inline points
      - mark: dot
        data: { from: t }
        x: 'a'
        y: b
        fill: c
    width: 300
    height: 240
    xScale: log
  - chart: view   # kept byte for byte
  - vconcat:
      - { chart: summary }
"
    );

    // Channel edit on the same inline plot keeps quotes and both chart entries.
    let chan = ChartEdit::SetChannel {
        plot: ComponentPath("root/hconcat[0]".to_string()),
        mark_ordinal: 0,
        channel: "x".to_string(),
        column: "c".to_string(),
    };
    let after_chan = write_chart_edit(&written, &chan).expect("channel edit succeeds");
    assert!(after_chan.contains("x: 'c'"), "{after_chan}");
    assert!(
        after_chan.contains("  - chart: view   # kept byte for byte\n"),
        "{after_chan}"
    );
    assert!(
        after_chan.contains("      - { chart: summary }\n"),
        "{after_chan}"
    );

    // Mark type edit and legend placement below/right also keep chart entries.
    let mark = ChartEdit::ChangeMarkType {
        plot: ComponentPath("root/hconcat[0]".to_string()),
        mark_ordinal: 0,
        new_kind: brightfield_spec::vocab::MarkKind::Line,
    };
    let after_mark = write_chart_edit(&after_chan, &mark).expect("mark edit succeeds");
    assert!(after_mark.contains("- mark: line"), "{after_mark}");
    assert!(
        after_mark.contains("  - chart: view   # kept byte for byte\n"),
        "{after_mark}"
    );

    let below = place("root/hconcat[0]", LegendPlacement::Below);
    let after_below = write_chart_edit(&after_mark, &below).expect("legend below succeeds");
    assert!(
        after_below.contains("  - chart: view   # kept byte for byte\n"),
        "{after_below}"
    );
    assert!(
        after_below.contains("      - { chart: summary }\n"),
        "{after_below}"
    );

    let back_right = place("root/hconcat[0]/vconcat[0]", LegendPlacement::Right);
    let after_right = write_chart_edit(&after_below, &back_right).expect("legend right succeeds");
    assert!(
        after_right.contains("  - chart: view   # kept byte for byte\n"),
        "{after_right}"
    );
    assert!(
        after_right.contains("      - { chart: summary }\n"),
        "{after_right}"
    );

    // Version diffing reads structured changes on inline plots beside `chart:`
    // entries and flags a changed `chart:` entry as outside-channels.
    let diff =
        brightfield_protocol::chart_history::changes_between(DASHBOARD_WITH_NAMED_CHARTS, &written);
    assert_eq!(
        diff,
        vec![brightfield_protocol::ChartChange::PlotAttribute {
            plot: "root/hconcat[0]".to_string(),
            key: "xScale".to_string(),
            before: None,
            after: Some("log".to_string()),
        }]
    );
    let renamed_chart = DASHBOARD_WITH_NAMED_CHARTS.replace("chart: view", "chart: other");
    let chart_diff = brightfield_protocol::chart_history::changes_between(
        DASHBOARD_WITH_NAMED_CHARTS,
        &renamed_chart,
    );
    assert!(
        matches!(
            chart_diff.as_slice(),
            [brightfield_protocol::ChartChange::EditedOutsideChannels { .. }]
        ),
        "changing a named chart entry reports an outside-channels edit: {chart_diff:?}"
    );
}

#[test]
fn edits_targeting_a_chart_entry_or_descendant_are_refused() {
    let direct = write_chart_edit(
        DASHBOARD_WITH_NAMED_CHARTS,
        &set("root/hconcat[1]", "xScale", "log"),
    )
    .expect_err("direct edit on chart entry is refused");
    assert_eq!(
        direct,
        ChartTextRefusal::NamedChart {
            plot: "root/hconcat[1]".to_string(),
            chart: "view".to_string(),
        }
    );

    // A named chart whose own file wraps its plot in a vconcat (e.g. legend
    // below) resolves to a descendant path under the entry path.
    let nested = write_chart_edit(
        DASHBOARD_WITH_NAMED_CHARTS,
        &set("root/hconcat[1]/vconcat[0]", "xScale", "log"),
    )
    .expect_err("descendant edit inside chart entry is refused");
    assert_eq!(
        nested,
        ChartTextRefusal::NamedChart {
            plot: "root/hconcat[1]/vconcat[0]".to_string(),
            chart: "view".to_string(),
        }
    );

    let nested_entry = write_chart_edit(
        DASHBOARD_WITH_NAMED_CHARTS,
        &set("root/hconcat[2]/vconcat[0]", "xScale", "log"),
    )
    .expect_err("nested chart entry is refused");
    assert_eq!(
        nested_entry,
        ChartTextRefusal::NamedChart {
            plot: "root/hconcat[2]/vconcat[0]".to_string(),
            chart: "summary".to_string(),
        }
    );
}

#[test]
fn placing_colour_legend_with_unnamed_standalone_legend_and_chart_entry_is_refused() {
    const AMBIGUOUS: &str = "\
data:
  t: SELECT 1 AS a, 2 AS b, 3 AS c
hconcat:
  - plot:
      - mark: dot
        data: { from: t }
        x: a
        y: b
        fill: c
    width: 300
  - legend: color
  - chart: view
";
    for at in [
        LegendPlacement::Below,
        LegendPlacement::Right,
        LegendPlacement::None,
    ] {
        let refusal = write_chart_edit(AMBIGUOUS, &place("root/hconcat[0]", at))
            .expect_err("ambiguous legend move on dashboard with chart entry is refused");
        assert_eq!(
            refusal,
            ChartTextRefusal::AmbiguousColourLegend {
                plot: "root/hconcat[0]".to_string(),
            }
        );
    }

    // Non-legend edits on the inline plot still succeed and preserve both the
    // standalone legend and the `chart:` entry.
    let scaled = write_chart_edit(AMBIGUOUS, &set("root/hconcat[0]", "xScale", "log"))
        .expect("scale edit still succeeds beside unnamed standalone legend");
    assert!(scaled.contains("xScale: log"), "{scaled}");
    assert!(scaled.contains("  - legend: color\n"), "{scaled}");
    assert!(scaled.contains("  - chart: view\n"), "{scaled}");
}

/// A mark's option is written as a line of the mark's own, replaced in place and
/// taken out, and each comment of the file stays, on the second mark as on the
/// first.
#[test]
fn a_mark_option_is_set_replaced_and_taken_out_and_the_comments_stay() {
    let text = "\
plot:
  - mark: dot # the ghost
    data: { from: t }
    x: a
    y: b
  # the highlighted dots
  - mark: dot
    data: { from: t }
    x: a
    # what the dots stand for
    y: b # in metres
width: 300
";
    let set = |value: f64| ChartEdit::SetMarkOption {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 1,
        key: "opacity".to_string(),
        value: SpecValue::Float(value),
    };
    let with = |line: &str| text.replace("in metres\n", &format!("in metres\n{line}"));

    let written = write_chart_edit(text, &set(0.5)).expect("set");
    assert_eq!(written, with("    opacity: 0.5\n"));

    let noted = with("    # faint\n    opacity: 0.5 # for now\n");
    let replaced = write_chart_edit(&noted, &set(0.25)).expect("replaced");
    assert_eq!(replaced, noted.replace("0.5", "0.25"));

    let out = ChartEdit::RemoveMarkOption {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 1,
        key: "opacity".to_string(),
    };
    assert_eq!(write_chart_edit(&written, &out).expect("taken out"), text);
    let kept = write_chart_edit(&noted, &out).expect("taken out");
    assert!(kept.contains("# faint"), "{kept}");

    let past = ChartEdit::RemoveMarkOption {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 2,
        key: "opacity".to_string(),
    };
    assert!(write_chart_edit(text, &past).is_err(), "no such mark");
}

/// **A summary is written in Mosaic's terms on the axis's own line**, its
/// comment kept, changed in place, and taken out by the bare column.
#[test]
fn a_summary_on_an_axis_is_written_in_braces_and_taken_out_by_its_column() {
    let text = "\
data:
  t: { file: weather.csv }
plot:
  - mark: barY
    data: { from: t }
    x: weather
    y: wind # in metres a second
";
    let summary = |func, column: &str| ChartEdit::SetMarkOption {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 0,
        key: "y".to_string(),
        value: SpecValue::Aggregate {
            func,
            column: Some(column.to_string()),
        },
    };
    let y = |line: &str| text.replace("y: wind", line);

    let avg = write_chart_edit(text, &summary(AggregateFunc::Avg, "wind")).expect("average");
    assert_eq!(avg, y("y: { avg: wind }"));
    let count = write_chart_edit(&avg, &summary(AggregateFunc::Count, "wind")).expect("count");
    assert_eq!(count, y("y: { count: wind }"));
    let none = write_chart_edit(&count, &channel("root", 0, "y", "wind")).expect("none");
    assert_eq!(none, text);

    // A name braces would read as more than a name is quoted.
    for column in [
        "wind, max",
        "wind {kt}",
        "wind: max",
        "#wind",
        "a \"b\"",
        "12",
        "wind\nmax",
        "the highest wind of the day: metres a second, read at the station on the hill, not the airport",
    ] {
        let written = write_chart_edit(text, &summary(AggregateFunc::Max, column))
            .unwrap_or_else(|e| panic!("{column}: {e}"));
        assert_eq!(written.lines().count(), text.lines().count(), "{written}");
        assert!(written.contains("y: { max: "), "{written}");
    }
}

#[test]
fn struct_field_transform_and_aggregate_write_in_one_line_and_round_trip() {
    use brightfield_spec::transform::ComputedChannel;

    let text = "\
data:
  products: { file: products.parquet }
plot:
  - mark: barY
    data: { from: products }
    x: sku
    y: unit_price
";
    let set_x = ChartEdit::SetMarkOption {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 0,
        key: "x".to_string(),
        value: SpecValue::Transform(Box::new(ComputedChannel::struct_field(
            &["category".to_string(), "name".to_string()],
            "category.name",
        ))),
    };
    let after_x = write_chart_edit(text, &set_x).expect("struct field x writes");
    assert_eq!(after_x.lines().count(), text.lines().count(), "{after_x}");
    assert!(after_x.contains("x: { sql:"), "{after_x}");

    let set_y = ChartEdit::SetMarkOption {
        plot: ComponentPath("root".to_string()),
        mark_ordinal: 0,
        key: "y".to_string(),
        value: SpecValue::Transform(Box::new(ComputedChannel::aggregate_struct_field(
            AggregateFunc::Avg,
            &["category".to_string(), "margin".to_string()],
            "category.margin",
        ))),
    };
    let after_y = write_chart_edit(&after_x, &set_y).expect("struct field aggregate y writes");
    assert_eq!(after_y.lines().count(), text.lines().count(), "{after_y}");
    assert!(after_y.contains("y: { avg: { sql:"), "{after_y}");
}
