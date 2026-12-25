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
