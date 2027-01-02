//! **A map is fitted to the area its plot writes, and a conic one is cut at the
//! parallels it writes.** Where four places land is compared with what
//! Observable Plot drew from the same settings.

use crate::support::harness::said;
use brightfield_render::channel::Channel;
use brightfield_shell::pipeline::{compose_spec_str, Composed};
use serde_json::Value;

const PLACES: [(f64, f64); 4] = [(0.0, 0.0), (20.0, 30.0), (-35.0, 10.0), (40.0, -25.0)];

/// The places over `marks`, under `settings`, with no titles to widen the
/// margins and, as in the reference, no room kept round the map.
fn map(marks: &str, settings: &str) -> Composed {
    let rows: String = PLACES
        .iter()
        .map(|(lon, lat)| format!("    - {{ lon: {lon}, lat: {lat} }}\n"))
        .collect();
    compose_spec_str(
        &format!(
            "params:\n  low: 20\n  land: {{ type: MultiPoint, coordinates: [[-30, -20], [45, 35]] }}\n\
             data:\n  t:\n{rows}plot:\n{marks}\
             - {{ mark: dot, data: {{ from: t }}, x: lon, y: lat, r: 1 }}\n\
             width: 300\nheight: 200\nmarginLeft: 40\nmarginRight: 20\nmarginTop: 20\n\
             marginBottom: 30\nxLabel: null\nyLabel: null\nprojectionInset: 0\n{settings}"
        ),
        None,
    )
    .unwrap_or_else(|e| panic!("{settings}: {e}"))
}

const SPHERE: &str = "- { mark: sphere }\n";

/// What the chart said, past the params a case leaves unread.
fn notes(drawn: &Composed) -> Vec<String> {
    let mut lines = said(drawn);
    lines.retain(|line| !line.contains("not used by any chart or control"));
    lines
}

fn places(drawn: &Composed) -> Vec<(f64, f64)> {
    let scales = &drawn.plots[0].scales;
    let projection = scales.projection().expect("a map");
    let along = |channel, at| scales.get(channel).expect("an axis").map_f64(at);
    PLACES
        .iter()
        .map(|(lon, lat)| {
            let (u, v) = projection.project(*lon, *lat).expect("a position");
            (along(Channel::X, u), along(Channel::Y, v))
        })
        .collect()
}

#[test]
fn a_map_is_fitted_and_cut_as_plot_fits_and_cuts_it() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../brightfield-render/tests/data/plot_reference/map_shapes.json"
    ))
    .expect("the reference file parses");
    let mut off = Vec::new();
    for (name, case) in cases.as_object().expect("an object of cases") {
        let kind = case["type"].as_str().expect("a projection");
        let mut settings = format!("projectionType: {kind}\n");
        for (key, value) in case["written"].as_object().expect("settings") {
            settings.push_str(&format!("{key}: {value}\n"));
        }
        let drawn = map(SPHERE, &settings);
        assert!(notes(&drawn).is_empty(), "{name}: {:?}", notes(&drawn));
        let theirs = case["places"].as_array().expect("places");
        assert_eq!(theirs.len(), PLACES.len(), "{name}");
        for ((place, ours), theirs) in PLACES.iter().zip(places(&drawn)).zip(theirs) {
            for (ours, theirs) in [ours.0, ours.1]
                .iter()
                .zip(theirs.as_array().expect("a pair"))
            {
                let theirs = theirs.as_f64().expect("a number");
                if (ours - theirs).abs() > 0.01 {
                    off.push(format!("{name} {place:?}: {ours}, Plot {theirs}"));
                }
            }
        }
    }
    assert!(off.is_empty(), "{}\n{}", off.len(), off.join("\n"));
}

/// Plot shrinks a conformal globe cut at written parallels to a point, since the
/// pole opposite the cone stands so far away. Here the places stay as far apart as
/// on the map with no parallels written.
#[test]
fn a_conformal_globe_at_written_parallels_is_not_shrunk_to_a_point() {
    let spread = |settings: &str| {
        let drawn = map(
            SPHERE,
            &format!("projectionType: conic-conformal\n{settings}"),
        );
        assert!(notes(&drawn).is_empty(), "{settings}: {:?}", notes(&drawn));
        let places = places(&drawn);
        (places[1].0 - places[2].0).hypot(places[1].1 - places[2].1)
    };
    let plain = spread("");
    for pair in ["[20, 50]", "[-35, -10]", "[-30, 30]"] {
        let cut = spread(&format!("projectionParallels: {pair}\n"));
        assert!(cut > plain / 2.0, "{pair}: {cut} beside {plain}");
    }
}

/// The dots move with each setting, on a map that draws no globe as well, and a
/// param stands for the area or a parallel.
#[test]
fn a_maps_area_and_parallels_move_its_dots() {
    let path = |marks, settings: &str| {
        let drawn = map(marks, settings);
        assert!(notes(&drawn).is_empty(), "{settings}: {:?}", notes(&drawn));
        drawn.scene.encoding().path_data.clone()
    };
    let conic = "projectionType: conic-equal-area\n";
    let area = "projectionDomain: { type: MultiPoint, coordinates: [[-30, -20], [45, 35]] }\n";
    for marks in ["", SPHERE] {
        let plain = path(marks, conic);
        let cut = path(marks, &format!("{conic}projectionParallels: [20, 50]\n"));
        assert_ne!(plain, cut, "{marks}");
        assert_eq!(
            cut,
            path(marks, &format!("{conic}projectionParallels: [$low, 50]\n"))
        );
        let fitted = path(marks, &format!("{conic}{area}"));
        assert_ne!(plain, fitted, "{marks}");
        assert_eq!(
            fitted,
            path(marks, &format!("{conic}projectionDomain: $land\n"))
        );
    }
}

#[test]
fn a_maps_area_and_parallels_are_named_where_they_cannot_act() {
    let conic = "projectionType: conic-equal-area\n";
    for (without, written, key, because) in [
        (
            "",
            "projectionParallels: [20, 50]\n",
            "projectionParallels",
            "no map projection",
        ),
        (
            "",
            "projectionDomain: { type: Sphere }\n",
            "projectionDomain",
            "no map projection",
        ),
        (
            "projectionType: mercator\n",
            "projectionParallels: [20, 50]\n",
            "projectionParallels",
            "not conic",
        ),
        (
            "projectionType: albers-usa\n",
            "projectionParallels: [20, 50]\n",
            "projectionParallels",
            "not conic",
        ),
        (
            conic,
            "projectionParallels: [-90, 90]\n",
            "projectionParallels",
            "no size",
        ),
        (
            conic,
            "projectionDomain: { type: Point, coordinates: [10, 20] }\n",
            "projectionDomain",
            "no extent",
        ),
        (
            "projectionType: orthographic\n",
            "projectionDomain: { type: MultiPoint, coordinates: [[170, 0], [180, 10]] }\n",
            "projectionDomain",
            "no extent",
        ),
        (
            conic,
            "projectionDomain: wide\n",
            "projectionDomain",
            "area the map is fitted to",
        ),
        (
            conic,
            "projectionParallels: 20\n",
            "projectionParallels",
            "pair of parallels",
        ),
    ] {
        let (plain, set) = (map("", without), map("", &format!("{without}{written}")));
        assert_eq!(
            plain.scene.encoding().path_data,
            set.scene.encoding().path_data,
            "{without}{written}"
        );
        let mut notes = notes(&set);
        notes.retain(|note| note.contains(key));
        assert_eq!(notes.len(), 1, "{without}{written}: {notes:?}");
        assert!(notes[0].contains(because), "{without}{written}: {notes:?}");
    }
}
