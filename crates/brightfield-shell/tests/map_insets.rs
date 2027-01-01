//! **A map's `projectionInset` settings keep room round it.** Where five places
//! land is compared with what Observable Plot drew from the same settings.

use crate::support::harness::said;
use brightfield_render::channel::Channel;
use brightfield_render::mark::Projection;
use brightfield_shell::pipeline::{compose_spec_str, Composed};
use brightfield_spec::layout::ResolvedProjection;
use serde_json::Value;

const PLACES: [(f64, f64); 5] = [
    (0.0, 0.0),
    (-120.0, 50.0),
    (150.0, -35.0),
    (20.0, 65.0),
    (-60.0, -20.0),
];

/// The places over a globe's outline, under `settings`, with no titles to widen
/// the margins.
fn map(settings: &str) -> Composed {
    let rows: String = PLACES
        .iter()
        .map(|(lon, lat)| format!("    - {{ lon: {lon}, lat: {lat} }}\n"))
        .collect();
    compose_spec_str(
        &format!(
            "data:\n  t:\n{rows}plot:\n- {{ mark: sphere }}\n\
             - {{ mark: dot, data: {{ from: t }}, x: lon, y: lat, r: 1 }}\n\
             width: 300\nheight: 200\nmarginLeft: 40\nmarginRight: 20\nmarginTop: 20\n\
             marginBottom: 30\nxLabel: null\nyLabel: null\n{settings}"
        ),
        None,
    )
    .unwrap_or_else(|e| panic!("{settings}: {e}"))
}

#[test]
fn a_map_keeps_the_room_plot_keeps_round_it() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../brightfield-render/tests/data/plot_reference/map_insets.json"
    ))
    .expect("the reference file parses");
    let mut off = Vec::new();
    for (name, case) in cases.as_object().expect("an object of cases") {
        let kind = case["type"].as_str().expect("a projection");
        let mut settings = format!("projectionType: {kind}\n");
        for (key, value) in case["written"].as_object().expect("settings") {
            settings.push_str(&format!("{key}: {value}\n"));
        }
        let drawn = map(&settings);
        assert!(said(&drawn).is_empty(), "{name}: {:?}", said(&drawn));
        let projection: Projection = ResolvedProjection::from_wire(kind).expect("drawn").into();
        let scales = &drawn.plots[0].scales;
        let along = |channel, at| scales.get(channel).expect("an axis").map_f64(at);
        for (place, theirs) in PLACES
            .iter()
            .zip(case["places"].as_array().expect("places"))
        {
            let (u, v) = projection.project(place.0, place.1).expect("a position");
            let ours = [along(Channel::X, u), along(Channel::Y, v)];
            for (ours, theirs) in ours.iter().zip(theirs.as_array().expect("a pair")) {
                let theirs = theirs.as_f64().expect("a number");
                if (ours - theirs).abs() > 0.01 {
                    off.push(format!("{name} {place:?}: {ours}, Plot {theirs}"));
                }
            }
        }
    }
    assert!(off.is_empty(), "{}\n{}", off.len(), off.join("\n"));
}

/// The dots themselves move with the setting, and not only the scales.
#[test]
fn a_map_inset_moves_the_dots() {
    let plain = map("projectionType: equal-earth\n");
    for key in [
        "projectionInset: 30\n",
        "projectionInsetLeft: 90\n",
        "projectionInsetRight: 90\n",
        "projectionInsetTop: 70\n",
        "projectionInsetBottom: 70\n",
    ] {
        let moved = map(&format!("projectionType: equal-earth\n{key}"));
        assert_ne!(
            plain.scene.encoding().path_data,
            moved.scene.encoding().path_data,
            "{key}"
        );
    }
}

#[test]
fn a_map_inset_on_a_chart_with_no_map_is_named() {
    let plain = map("");
    let written = map("projectionInset: 30\nprojectionInsetLeft: 9\n");
    assert_eq!(
        plain.scene.encoding().path_data,
        written.scene.encoding().path_data
    );
    let notes = said(&written);
    for key in ["`projectionInset`", "`projectionInsetLeft`"] {
        let named: Vec<_> = notes.iter().filter(|note| note.contains(key)).collect();
        assert_eq!(named.len(), 1, "{key}: {notes:?}");
        assert!(named[0].contains("no map projection"), "{named:?}");
    }
    for value in ["wide", ".nan"] {
        let mut refused = said(&map(&format!("projectionInset: {value}\n")));
        refused.retain(|note| note.contains("projectionInset"));
        assert_eq!(refused.len(), 1, "{value}: {refused:?}");
        assert!(refused[0].contains("The map's inset"), "{refused:?}");
    }
}
