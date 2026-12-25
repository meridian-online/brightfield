//! **Every interaction, input and legend the vendored corpus declares is one
//! this build answers, or is on the list below.**
//!
//! A warning that one of them does nothing fails the walk unless an allowance
//! names it, by what it is and, where one file is the reason, by that file. An
//! allowance no file needs fails it too, so none stays after its cause has gone.

use std::collections::BTreeSet;
use std::path::PathBuf;

use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec_path, NameSurface, ParseWarning};

/// What is still not answered: the name warned of, and the file it is allowed
/// in, or `None` for any.
const ALLOWED: &[(&str, Option<&str>)] = &[
    // Pan and zoom.
    ("panZoom", None),
    // Inputs. The slider is read as the interaction its `select:` names.
    ("search", None),
    ("table", None),
    ("interval", Some("athlete-height.yaml")),
    // Legends.
    ("opacity", None),
    ("symbol", None),
    (
        "a legend on a selection that is no crossfilter",
        Some("legends.yaml"),
    ),
    (
        "a legend on a selection that is no crossfilter",
        Some("wind-map.yaml"),
    ),
    // A plot split into panels takes no brush, a limit that stays.
    ("a brush on a split plot", Some("facet-interval.yaml")),
];

/// The interaction, input or legend `warning` says has no effect. `None` for a
/// warning about something else.
fn unanswered(warning: &ParseWarning) -> Option<String> {
    use ParseWarning as W;
    match warning {
        W::Unimplemented { name, surface, .. } => matches!(
            surface,
            NameSurface::Interactor | NameSurface::Input | NameSurface::LegendChannel
        )
        .then(|| name.clone()),
        W::InteractorBindingNonSelection { name } => {
            Some(format!("an interaction on the plain value {name}"))
        }
        W::InteractorChannelMissing {
            interactor,
            channel,
        } => Some(format!("{interactor} with no {channel}")),
        W::LegendBindingMissing { name } | W::LegendBindingNonSelection { name } => {
            Some(format!("a legend on {name}, which is no selection"))
        }
        W::LegendBindingNonCrossfilter { .. } => {
            Some("a legend on a selection that is no crossfilter".to_string())
        }
        W::BrushOnSplitPlot { .. } => Some("a brush on a split plot".to_string()),
        W::IntervalSliderIncomplete { .. } => Some("a slider with no range".to_string()),
        _ => None,
    }
}

#[test]
fn each_interaction_input_and_legend_of_the_corpus_is_answered_or_allowed() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vendor/mosaic-specs/yaml");
    let mut used = BTreeSet::new();
    let mut unexpected = Vec::new();
    let mut files = 0;
    for entry in std::fs::read_dir(&dir).expect("the corpus is vendored") {
        let path = entry.expect("a directory entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        files += 1;
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        let parsed = parse_spec_path(&path).unwrap_or_else(|e| panic!("{file}: {e}"));
        let analysed = analyse_spec(&parsed.spec).unwrap_or_else(|e| panic!("{file}: {e}"));
        for what in parsed
            .warnings
            .iter()
            .chain(&analysed.warnings)
            .filter_map(unanswered)
        {
            let allowance = ALLOWED
                .iter()
                .position(|(name, only)| *name == what && only.is_none_or(|only| only == file));
            match allowance {
                Some(i) => {
                    used.insert(i);
                }
                None => unexpected.push(format!("{file}: {what}")),
            }
        }
    }
    assert!(files > 50, "the walk read {files} files");
    assert!(unexpected.is_empty(), "{unexpected:#?}");
    let unused: Vec<_> = (0..ALLOWED.len())
        .filter(|i| !used.contains(i))
        .map(|i| ALLOWED[i])
        .collect();
    assert!(unused.is_empty(), "no file needs {unused:?}");
}
