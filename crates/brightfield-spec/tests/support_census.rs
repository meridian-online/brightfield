//! **Each name in Mosaic's schema has one status, and the names not drawn yet
//! are listed.**
//!
//! `tests/data/not_drawn_yet.txt` holds the list, one name to a line: a plot
//! attribute as `plot: name`, a mark's option as `mark: name`. A name that
//! gains a reader is taken off it in the same change, and a refreshed schema
//! that adds a name fails here until the name is drawn or listed. To write the
//! list again after either, run this file's tests with `UPDATE_CENSUS=1` and
//! read the difference.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use brightfield_spec::support::{
    mark_option_support, plot_attribute_support, Support, READ_PLOT_ATTRIBUTES,
    SCHEMA_MARK_OPTIONS, SCHEMA_PLOT_ATTRIBUTES,
};
use brightfield_spec::vocab::MarkKind;
use brightfield_spec::{parse_spec, Format, ImplStatus, ParseWarning};

fn list_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/not_drawn_yet.txt")
}

fn not_drawn_yet() -> Vec<String> {
    let mut lines: Vec<String> = SCHEMA_PLOT_ATTRIBUTES
        .iter()
        .filter(|name| plot_attribute_support(name) == Support::NotDrawnYet)
        .map(|name| format!("plot: {name}"))
        .collect();
    for (mark, options) in SCHEMA_MARK_OPTIONS {
        lines.extend(
            options
                .iter()
                .filter(|key| mark_option_support(mark, key) == Support::NotDrawnYet)
                .map(|key| format!("{mark}: {key}")),
        );
    }
    lines.sort();
    lines
}

#[test]
fn the_names_not_drawn_yet_are_the_ones_listed() {
    let actual = not_drawn_yet();
    if std::env::var_os("UPDATE_CENSUS").is_some() {
        std::fs::write(list_path(), actual.join("\n") + "\n").expect("write the list");
        return;
    }
    let text = std::fs::read_to_string(list_path()).expect("read the list");
    let listed: BTreeSet<&str> = text.lines().collect();
    let actual: BTreeSet<&str> = actual.iter().map(String::as_str).collect();
    let unlisted: Vec<_> = actual.difference(&listed).collect();
    let drawn: Vec<_> = listed.difference(&actual).collect();
    assert!(
        unlisted.is_empty() && drawn.is_empty(),
        "not drawn and not listed: {unlisted:?}\nlisted, and read now: {drawn:?}"
    );
}

/// The marks `docs/specialist-marks.md` covers. They are drawn, and the options
/// of theirs that are not read are work of their own.
const SPECIALIST_MARKS: &[&str] = &[
    "delaunayLink",
    "delaunayMesh",
    "denseLine",
    "graticule",
    "hexagon",
    "hexgrid",
    "hull",
    "image",
    "rasterTile",
    "sphere",
    "spike",
    "vector",
    "vectorX",
    "vectorY",
    "voronoi",
    "voronoiMesh",
    "waffleX",
    "waffleY",
];

/// The names left over on the other marks and on a plot, by the reason each is.
/// The `length` settings are not among them: `LENGTH_SETTINGS`, below, names each.
const LEFT_OVER: &[(&str, &[&str], &[&str])] = &[
    (
        "a globe turned, cut or resampled needs its shapes cut along the \
         antimeridian or a clip circle, which no map here does yet",
        &["plot"],
        &["projectionClip", "projectionPrecision", "projectionRotate"],
    ),
    (
        "a small chart of one needs a grid of cells for each panel",
        &["contour", "density", "densityX", "densityY"],
        &["facet", "fx", "fy"],
    ),
    (
        "a small chart of one needs hexagons or a projection for each panel",
        &["geo", "hexbin"],
        &["facet", "facetAnchor", "fx", "fy"],
    ),
    (
        "an option of a label acts where `type` is `text`, which is not drawn",
        &["density", "densityX", "densityY", "hexbin"],
        &[
            "fontSize",
            "fontStyle",
            "fontWeight",
            "lineHeight",
            "lineWidth",
            "monospace",
            "textAnchor",
            "textOverflow",
        ],
    ),
    (
        "the same, on the marks the schema gives more of a label's options",
        &["densityX", "densityY"],
        &["lineAnchor", "text"],
    ),
];

/// The settings of a length scale that are not drawn. `lengthScale` is, so it is
/// not one of them.
const LENGTH_SETTINGS: &[&str] = &[
    "lengthBase",
    "lengthClamp",
    "lengthConstant",
    "lengthDomain",
    "lengthExponent",
    "lengthNice",
    "lengthPercent",
    "lengthRange",
    "lengthZero",
];

/// A name on the list is there for a reason given above, so an option of a
/// common mark or a plot setting that stops being read fails here until someone
/// writes down why. A reason that no listed name has fails too.
#[test]
fn a_name_not_drawn_yet_is_on_the_list_for_a_stated_reason() {
    let text = std::fs::read_to_string(list_path()).expect("read the list");
    let listed: BTreeSet<&str> = text.lines().collect();
    let left_over: BTreeSet<String> = LEFT_OVER
        .iter()
        .flat_map(|(_, marks, names)| {
            marks
                .iter()
                .flat_map(move |mark| names.iter().map(move |name| format!("{mark}: {name}")))
        })
        .collect();
    let stated = |line: &str| {
        let (mark, name) = line.split_once(": ").expect("a mark and a name");
        SPECIALIST_MARKS.contains(&mark)
            // A length scale sizes vectors, which are specialist marks.
            || (mark == "plot" && LENGTH_SETTINGS.contains(&name))
            || left_over.contains(line)
    };
    let without_reason: Vec<_> = listed.iter().filter(|line| !stated(line)).collect();
    assert!(
        without_reason.is_empty(),
        "not drawn, with no reason given: {without_reason:?}"
    );
    let gone: Vec<_> = left_over
        .iter()
        .filter(|line| !listed.contains(line.as_str()))
        .collect();
    assert!(gone.is_empty(), "given a reason and not listed: {gone:?}");
}

/// Each mark the schema has is a known name, so a file that uses one is never
/// refused for it, and each known name is one the schema has. `rule` and
/// `regressionX` are known and not in the schema.
#[test]
fn the_known_marks_are_the_schemas() {
    let schema: BTreeSet<&str> = SCHEMA_MARK_OPTIONS.iter().map(|(mark, _)| *mark).collect();
    let known: BTreeSet<&str> = MarkKind::all().iter().map(|k| k.wire_name()).collect();
    let refused: Vec<_> = schema.difference(&known).collect();
    let extra: Vec<_> = known.difference(&schema).collect();
    assert!(
        refused.is_empty(),
        "a file naming one is refused: {refused:?}"
    );
    assert_eq!(extra, [&"regressionX", &"rule"]);
}

#[test]
fn each_plot_attribute_said_to_be_read_is_one_the_schema_has() {
    for name in READ_PLOT_ATTRIBUTES {
        assert!(SCHEMA_PLOT_ATTRIBUTES.contains(name), "{name}");
    }
}

/// What a file is told agrees with the table: a plot that sets each attribute
/// is told about each one not drawn, and has a note for each one left out.
#[test]
fn a_file_is_told_what_the_table_says() {
    let mut said: BTreeMap<&str, usize> = BTreeMap::new();
    for name in SCHEMA_PLOT_ATTRIBUTES {
        let text = format!("plot:\n  - mark: dot\n    x: a\n    y: b\n{name}: $p\n");
        let out = parse_spec(&text, Format::Yaml).expect("the spec parses");
        let told = out.warnings.iter().any(|w| match w {
            ParseWarning::UnreadAxisAttribute { attribute, .. }
            | ParseWarning::UnreadPlotSetting { attribute, .. } => attribute == name,
            _ => false,
        });
        let noted = out
            .warnings
            .iter()
            .any(|w| matches!(w, ParseWarning::SettingLeftOut { setting, .. } if setting == name));
        let expected = match plot_attribute_support(name) {
            Support::Read => (false, false),
            Support::Exception(_) => (false, true),
            Support::NotDrawnYet => (true, false),
        };
        assert_eq!((told, noted), expected, "{name}: {:?}", out.warnings);
        *said
            .entry(if told {
                "told"
            } else if noted {
                "noted"
            } else {
                "quiet"
            })
            .or_default() += 1;
    }
    assert_eq!(said.len(), 3, "each of the three cases came up: {said:?}");
}

/// The same for a mark's options, on each mark that is drawn.
#[test]
fn a_drawn_marks_options_are_told_as_the_table_says() {
    let mut checked = 0;
    for (mark, options) in SCHEMA_MARK_OPTIONS {
        let kind = MarkKind::from_wire(mark).expect("a known mark");
        if kind.status() != ImplStatus::Implemented {
            continue;
        }
        for key in *options {
            let text = format!("plot:\n  - mark: {mark}\n    data: {{ from: t }}\n    {key}: $p\n");
            let out = parse_spec(&text, Format::Yaml).expect("the spec parses");
            let noted = out.warnings.iter().any(
                |w| matches!(w, ParseWarning::SettingLeftOut { setting, .. } if setting == key),
            );
            let told = out.warnings.iter().any(|w| {
                matches!(w, ParseWarning::UnconsumedMarkOption { key: k, .. } if k == key)
                    || (*key == "sort" && matches!(w, ParseWarning::UnconsumedSort { .. }))
            });
            match mark_option_support(mark, key) {
                Support::Exception(_) => assert!(noted && !told, "{mark} {key}"),
                Support::NotDrawnYet => assert!(told && !noted, "{mark} {key}"),
                Support::Read => assert!(!noted, "{mark} {key}"),
            }
            checked += 1;
        }
    }
    assert!(checked > 500, "{checked} options were checked");
}

/// A name left out on purpose is said once, however many marks set it.
#[test]
fn a_setting_left_out_is_said_once() {
    let out = parse_spec(
        "ariaLabel: chart\nplot:\n  - { mark: dot, x: a, y: b, ariaLabel: p }\n  \
         - { mark: line, x: a, y: b, ariaLabel: q }\n",
        Format::Yaml,
    )
    .expect("the spec parses");
    let said = out
        .warnings
        .iter()
        .filter(|w| matches!(w, ParseWarning::SettingLeftOut { .. }))
        .count();
    assert_eq!(said, 1, "{:?}", out.warnings);
}
