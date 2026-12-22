//! **A tile too short for all its furniture keeps its column's name whole.**
//!
//! A dashboard is read whole in its window, so a short window makes short tiles
//! rather than a page that scrolls. A histogram's column name stands under its
//! x axis at a fixed distance from it, so a bottom margin squeezed below that
//! distance used to draw half a name against the tile below.
//!
//! Each test composes a page into a box of a named height and reads back the
//! rect the axis title was drawn at.

use crate::support::harness::housing;
use brightfield_shell::data_file;
use brightfield_shell::pipeline::{compose_spec_str_at, Composed};
use brightfield_spec::layout::Rect;

/// The California Housing dashboard laid out in a page `height` points tall.
fn dashboard_at(height: f64) -> Composed {
    let opened = data_file::open(&housing().to_string_lossy()).expect("the sample opens");
    let spec = opened.dashboard.to_spec();
    compose_spec_str_at(&spec, None, Rect::new(0.0, 0.0, 1000.0, height))
        .unwrap_or_else(|e| panic!("the dashboard must compose: {e}"))
}

/// Every plot's x title at page height `height`, as `(tile height, title foot)`,
/// for the tiles of the column beside the map.
fn column_names(composed: &Composed) -> Vec<(f64, Option<f64>)> {
    composed
        .plots
        .iter()
        .filter(|p| p.rect.x > 0.0)
        .map(|p| {
            let title = p.axes.x.and_then(|x| x.title);
            (p.rect.height, title.map(|t| t.y1))
        })
        .collect()
}

/// The page heights run from what a 1100x632 window leaves the dashboard, about
/// 52 points a tile, to more than a 1320x814 one does.
#[test]
fn every_column_name_is_whole_in_a_short_window() {
    for height in [468.0, 500.0, 540.0, 580.0, 620.0, 680.0, 740.0, 900.0] {
        let names = column_names(&dashboard_at(height));
        assert_eq!(names.len(), 9, "a histogram for each column");
        for (tile, foot) in names {
            let foot = foot.unwrap_or_else(|| panic!("a {tile}-point tile dropped its name"));
            assert!(
                foot <= tile,
                "page {height}: a name's foot is at {foot} in a {tile}-point tile"
            );
        }
    }
}

/// Below the height a name fits at, the tile draws none: never a cut one.
#[test]
fn a_tile_with_no_room_for_its_name_draws_no_part_of_it() {
    let mut dropped = 0;
    for height in [270.0, 360.0, 400.0, 430.0] {
        for (tile, foot) in column_names(&dashboard_at(height)) {
            match foot {
                Some(foot) => assert!(
                    foot <= tile,
                    "page {height}: a name's foot is at {foot} in a {tile}-point tile"
                ),
                None => dropped += 1,
            }
        }
    }
    assert!(dropped > 0, "no page here was short enough to drop a name");
}
