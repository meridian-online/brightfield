//! **The grid pane's column header band**, read off laid-out frames at both
//! densities and checked against the fixture's own CSV.
//!
//! Three claims live here. That the band draws at the full density where the
//! grid is the canvas's view of the node, with the rows the compact density
//! does not have room for. That the extents differ by exactly the rows the
//! contract adds. And that the numbers the band states are the file's numbers
//! — mean, median, deviation, distinct count and bounds computed here, over
//! the CSV, by arithmetic that never goes near DuckDB.
//!
//! The compact half is `tests/canvas_pane_group.rs`'s, where the pane group is
//! already settled and the sideways-scroll driver already exists.
//!
//! # Why the oracle is the CSV and not a second query
//!
//! Every figure the band draws comes through the engine's profile pass. A test
//! that checked those against a second query would be checking DuckDB against
//! DuckDB and would stay green through a profile pass that read the wrong
//! column. [`fixture_stats`] parses every cell of the committed sample and does
//! the arithmetic in Rust, so the two answers have no common cause.
//!
//! **DuckDB's `median` interpolates**, so the oracle takes the mean of the
//! middle pair on an even row count rather than either of them — 240 rows, so
//! this is the case every column here exercises. The deviation is the SAMPLE
//! deviation, `stddev_samp`, over `n - 1`.

use crate::support::harness::housing;
use brightfield_engine::semantic::TypeSourceSpec;
use brightfield_shell::column_header::{format_value, GridDensity};
use brightfield_shell::data_file::OpenOptions;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::NodeView;
use brightfield_shell::window::{Boot, MeridianApp};

/// The window the grid view's contract was measured in.
const SCREEN: (f32, f32) = (1440.0, 900.0);

/// A window that keeps its own `egui::Context` for its whole life, because a
/// click resolves against the widget id a previous frame registered.
struct Live {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Live {
    fn open() -> Self {
        let path = housing();
        let chosen = path.to_str().expect("utf-8 fixture path");
        let boot =
            Boot::data_file(chosen).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
        Self::around(boot)
    }

    /// A settled window over `boot`, at [`SCREEN`].
    ///
    /// The tail of [`Live::open`], shared with [`Live::open_typed`] so the two
    /// routes into a window cannot settle differently.
    fn around(boot: Boot) -> Self {
        let mut live = Self {
            app: MeridianApp::headless(boot, Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(SCREEN.0, SCREEN.1)),
        };
        live.settle();
        if live.app.canvas_holds().view() == Some(NodeView::Grid) {
            live.app.open_queue().ask_verb("show-chart");
            if !live
                .app
                .rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL)
            {
                live.app.open_queue().ask_verb("toggle-inspector-rail");
            }
            if live.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
                live.app.open_queue().ask_verb("cycle-spine-width");
            }
            live.settle();
        }
        live
    }

    /// A window over `path`, opened with `type_source` deciding where a
    /// column's meaning is answered from, **over an extension cache of this
    /// call's own**.
    ///
    /// Two things are stated rather than inherited, and both were inherited
    /// once.
    ///
    /// `None` is a build with no FineType bundle. `OpenOptions::default` looks
    /// for one beside the running executable, and what sits beside a test
    /// binary is whatever `target/debug/deps` happens to hold.
    ///
    /// The extension directory is [`cold_cache`] rather than DuckDB's default
    /// `~/.duckdb`, and that is the whole reason this branch reached CI red.
    /// Bringing a native type source up runs the extension's own registration,
    /// which mentions `json`; the engine did not link `json` then, so DuckDB
    /// answered by autoloading it. A developer's
    /// `~/.duckdb` had `json` in it from some unrelated afternoon, so the
    /// autoload succeeded and the tests passed; a fresh runner had nothing, so
    /// it failed inside a `#[no_mangle]` frame and took the process down with
    /// `SIGABRT`. Warm machine green, cold machine dead, and the difference
    /// was a directory outside the repository. Pointing this somewhere empty
    /// per call makes every machine the cold one.
    fn open_typed(path: &std::path::Path, type_source: Option<TypeSourceSpec>) -> Self {
        let chosen = path.to_str().expect("utf-8 fixture path");
        let options = OpenOptions {
            type_source,
            extension_directory: Some(cold_cache()),
            ..OpenOptions::default()
        };
        let boot = Boot::data_file_with(chosen, &options)
            .unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
        Self::around(boot)
    }

    fn run(&mut self, frames: Vec<Vec<egui::Event>>) {
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }

    fn settle(&mut self) {
        self.run(vec![Vec::new(), Vec::new(), Vec::new()]);
    }

    /// One more frame, handing back every shape it painted.
    fn shapes(&mut self) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            ..Default::default()
        };
        self.ctx.run_ui(raw, |ui| self.app.draw(ui)).shapes
    }

    /// Click the navigator rail's asset row for the table the Protocol holds,
    /// the gesture that puts that table's grid on the canvas.
    fn click_table(&mut self) {
        let table = self
            .app
            .protocol_model()
            .table()
            .and_then(|id| self.app.protocol_model().label_of(id))
            .expect("the Protocol holds a table")
            .to_string();
        self.click_row(&table);
    }

    /// Click where the last frame drew the navigator rail's row labelled
    /// `label` — the gesture that puts a node's view on the canvas.
    fn click_row(&mut self, label: &str) {
        let rows = self.app.spine_rows().to_vec();
        let row = rows
            .iter()
            .find(|row| row.label == label)
            .unwrap_or_else(|| {
                let drawn: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
                panic!("the rail drew no row labelled {label:?}; it drew {drawn:?}")
            });
        let at = row.rect.center();
        let mut events = vec![egui::Event::PointerMoved(at)];
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        self.run(vec![events, Vec::new(), Vec::new()]);
    }

    /// What the grid's table laid out on the last frame.
    fn drawn(&self) -> brightfield_shell::data_grid::TableDrawn {
        self.app
            .chart_doc()
            .grid_drawn()
            .cloned()
            .expect("the grid pane laid a table out")
    }
}

/// Every text galley the frame painted, with the point it was painted at.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Pos2, String)> {
    fn walk(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Pos2, String)>) {
        match shape {
            egui::epaint::Shape::Text(t) => into.push((t.pos, t.galley.text().to_string())),
            egui::epaint::Shape::Vec(shapes) => {
                for s in shapes {
                    walk(s, into);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, &mut out);
    }
    out
}

/// What the CSV says about one column — the independent oracle.
struct Stats {
    min: f64,
    max: f64,
    mean: f64,
    median: f64,
    sd: f64,
    distinct: usize,
    rows: usize,
    nulls: usize,
}

/// The fixture's columns, in file order, each with the arithmetic done here.
fn fixture_stats() -> std::collections::BTreeMap<String, Stats> {
    let text = std::fs::read_to_string(housing()).expect("the fixture reads");
    let mut lines = text.lines();
    let header: Vec<String> = lines
        .next()
        .expect("a header")
        .split(',')
        .map(str::to_string)
        .collect();
    let mut columns: Vec<Vec<f64>> = vec![Vec::new(); header.len()];
    let mut nulls = vec![0usize; header.len()];
    for line in lines.filter(|l| !l.trim().is_empty()) {
        for (i, cell) in line.split(',').enumerate() {
            if cell.trim().is_empty() {
                nulls[i] += 1;
                continue;
            }
            columns[i].push(
                cell.parse::<f64>()
                    .unwrap_or_else(|e| panic!("the fixture's {} cell {cell:?}: {e}", header[i])),
            );
        }
    }
    header
        .into_iter()
        .zip(columns)
        .zip(nulls)
        .map(|((name, mut values), nulls)| {
            let rows = values.len() + nulls;
            values.sort_by(f64::total_cmp);
            let n = values.len();
            let mean = values.iter().sum::<f64>() / n as f64;
            // DuckDB's median interpolates: on an even count it is the mean of
            // the middle pair, not either of them.
            let median = if n % 2 == 0 {
                (values[n / 2 - 1] + values[n / 2]) / 2.0
            } else {
                values[n / 2]
            };
            // The SAMPLE deviation — `stddev_samp`, over `n - 1`.
            let sd =
                (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n as f64 - 1.0)).sqrt();
            let mut distinct: Vec<u64> = values.iter().map(|v| v.to_bits()).collect();
            distinct.dedup();
            let stats = Stats {
                min: values[0],
                max: values[n - 1],
                mean,
                median,
                sd,
                distinct: distinct.len(),
                rows,
                nulls,
            };
            (name, stats)
        })
        .collect()
}

/// The tolerance a `f64` the engine computed is compared to the same `f64`
/// computed here at: two sums over 240 doubles in different orders differ in
/// the last bits and in nothing else.
const EPSILON: f64 = 1e-9;

// ---------------------------------------------------------------------------
// AC2 — the band at the full density, where the grid is the canvas's view.
// ---------------------------------------------------------------------------

/// **AC2 — with the grid as the canvas's view of the table, the band draws at
/// the full density.**
///
/// Every row the contract adds over the compact density, read off the drawn
/// record: the finetype leaf and the storage type, the bar distribution, the
/// range, and the three caption rows. Then the extents, compared with the
/// compact band the same fixture draws beneath the hero — the difference is
/// stated as the rows that make it up rather than as one number, so a row that
/// changed height fails here naming itself.
#[test]
fn the_grid_as_the_canvas_view_draws_the_full_band() {
    let mut win = Live::open();
    let compact = win.drawn();
    assert!(
        !compact.band.is_empty(),
        "the grid pane beneath the hero drew no band at all, so nothing below \
         is a comparison between two densities"
    );

    win.click_table();
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(NodeView::Grid),
        "clicking the grid row puts the grid on the canvas"
    );
    let full = win.drawn();

    assert_eq!(
        full.band.len(),
        full.header_cells.len(),
        "the band drew a cell for each header cell the table laid out — \
         {} bands against {} header cells means the record is carrying \
         duplicates or dropping columns",
        full.band.len(),
        full.header_cells.len()
    );
    let mut seen: Vec<usize> = full.band.iter().map(|cell| cell.column).collect();
    let before = seen.len();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(
        seen.len(),
        before,
        "the band's record has more than one entry for some column: \
         `egui_table` offers a header cell once per scrolling region and once \
         more on its sizing pass, and the reduction that keeps one of them has \
         stopped"
    );

    for cell in &full.band {
        assert_eq!(cell.density, GridDensity::Full);
        assert!(
            cell.leaf.is_some() && cell.storage.is_some(),
            "the full band states the finetype leaf and the storage type: {cell:?}"
        );
        assert!(
            !cell.bars.is_empty(),
            "the full band draws a bar distribution: {cell:?}"
        );
        assert!(
            cell.rug.is_none(),
            "the bar distribution replaces the rug at this density: {cell:?}"
        );
        assert!(
            cell.range.is_some(),
            "the full band states the range: {cell:?}"
        );
        let stats = cell
            .stats
            .as_ref()
            .unwrap_or_else(|| panic!("the full band states the statistics: {cell:?}"));
        assert!(stats.mean_text.starts_with("mean "));
        assert!(stats.median_text.starts_with("median "));
        assert!(stats.sd_text.starts_with("sd "));
        assert!(stats.distinct_text.ends_with(" distinct"));
    }

    // The extents, and the rows that separate them. The band's own record
    // carries the height it was drawn at, and `TableDrawn::header_height` is
    // what the widget was told — two answers that have to be the one number.
    let compact_extent = compact.band[0].extent;
    let full_extent = full.band[0].extent;
    assert!(
        (compact.header_height - compact_extent).abs() < f32::EPSILON
            && (full.header_height - full_extent).abs() < f32::EPSILON,
        "the height the table handed `egui_table` ({} compact, {} full) is not \
         the extent the band drew at ({compact_extent} and {full_extent})",
        compact.header_height,
        full.header_height
    );
    // The bar chart over the rug (28 less 12), two more points of range row
    // (11 less 9), and three caption rows (13 each) — less the one row the
    // compact density carries and the full one does not, its own solo
    // distinct-count row (13). Both densities stack a type row (13): the leaf
    // and storage type at the full one, the catalogue title at the compact one.
    let added = (28.0 - 12.0) + (11.0 - 9.0) + 3.0 * 13.0 - 13.0;
    assert!(
        (full_extent - compact_extent - added).abs() < f32::EPSILON,
        "the full band is {full_extent} points and the compact one \
         {compact_extent}, a difference of {}, where the rows the contract \
         adds come to {added}",
        full_extent - compact_extent
    );

    // …and the rows are on screen, not merely in the record. Three of the
    // strings the full density adds, painted inside the band's own cells.
    let cells: Vec<egui::Rect> = full.band.iter().map(|cell| cell.cell).collect();
    let painted: Vec<String> = texts(&win.shapes())
        .into_iter()
        .filter(|(pos, _)| cells.iter().any(|r| r.contains(*pos)))
        .map(|(_, text)| text)
        .collect();
    for wanted in [
        full.band[0]
            .stats
            .as_ref()
            .expect("stats")
            .mean_text
            .clone(),
        full.band[0]
            .stats
            .as_ref()
            .expect("stats")
            .median_text
            .clone(),
        full.band[0]
            .stats
            .as_ref()
            .expect("stats")
            .distinct_text
            .clone(),
    ] {
        assert!(
            painted.contains(&wanted),
            "the record says the band drew {wanted:?} and no galley inside the \
             band's cells carries it. Painted there: {painted:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// AC3 — the values agree with the file.
// ---------------------------------------------------------------------------

/// **AC3 — the band's numbers are the file's numbers.**
///
/// `median_income` is the column the contract names, and it has 240 distinct
/// values in 240 rows — so it exercises the binned branch of the distribution
/// rather than the per-value one. `house_age` has 52, which is under the
/// per-value limit, so the two together cover both branches. Every figure is
/// compared against [`fixture_stats`], which reads the CSV.
#[test]
fn the_bands_values_are_the_values_the_file_holds() {
    let mut win = Live::open();
    win.click_table();
    let drawn = win.drawn();
    let oracle = fixture_stats();

    for (name, bars) in [("median_income", 24usize), ("house_age", 52usize)] {
        let cell = drawn
            .band_named(name)
            .unwrap_or_else(|| panic!("the band drew no cell for {name}"));
        let want = oracle
            .get(name)
            .unwrap_or_else(|| panic!("the fixture has no column {name}"));
        let stats = cell
            .stats
            .as_ref()
            .unwrap_or_else(|| panic!("{name} drew no statistics"));

        assert_eq!(
            cell.missing as usize, want.nulls,
            "{name}: the band says {} rows are missing and the file has {}",
            cell.missing, want.nulls
        );
        assert_eq!(
            cell.valid as usize,
            want.rows - want.nulls,
            "{name}: the valid count is the rows less the missing ones"
        );
        assert_eq!(
            cell.count_text,
            format!(
                "{} valid",
                brightfield_shell::receipt::share_text(cell.valid, want.rows as u64)
            ),
            "{name}: the band's count is the share of its rows that hold a valid value"
        );
        assert_eq!(
            stats.distinct as usize, want.distinct,
            "{name}: the band says {} distinct values and the file has {}",
            stats.distinct, want.distinct
        );
        assert!(
            (stats.mean - want.mean).abs() < EPSILON,
            "{name}: mean {} against the file's {}",
            stats.mean,
            want.mean
        );
        assert!(
            (stats.median - want.median).abs() < EPSILON,
            "{name}: median {} against the file's {} — DuckDB's median \
             interpolates, so an even row count gives the mean of the middle \
             pair",
            stats.median,
            want.median
        );
        let sd = stats
            .sd
            .unwrap_or_else(|| panic!("{name}: 240 rows have a sample deviation"));
        assert!(
            (sd - want.sd).abs() < EPSILON,
            "{name}: sd {sd} against the file's {} — the sample deviation, \
             over n-1",
            want.sd
        );

        let (min, max) = cell
            .range
            .as_ref()
            .unwrap_or_else(|| panic!("{name} drew no range"));
        // The band rounds a double's bounds as it rounds its statistics, so
        // the file's own bounds are written by the same rule to compare.
        assert_eq!(
            min,
            &format_value(want.min),
            "{name}: the band's minimum {min} against the file's {}",
            want.min
        );
        assert_eq!(
            max,
            &format_value(want.max),
            "{name}: the band's maximum {max} against the file's {}",
            want.max
        );

        assert_eq!(
            cell.bars.len(),
            bars,
            "{name}: {} distinct values should draw {bars} bars — one per \
             value at 64 or fewer, and 24 bins above that",
            want.distinct
        );
    }

    // The two branches really are two branches, and not one number twice.
    assert_ne!(
        drawn.band_named("median_income").expect("drawn").bars.len(),
        drawn.band_named("house_age").expect("drawn").bars.len(),
        "both columns drew the same number of bars, so this test would hold \
         with the per-value branch deleted"
    );
}

// ---------------------------------------------------------------------------
// The two densities are told apart by where the pane is, not by what is in it.
// ---------------------------------------------------------------------------

/// **The density follows the pane's place.**
///
/// The same document, the same table and the same session draw the compact
/// band beneath the hero and the full band as the canvas's view. Nothing about
/// the data differs between the two frames, so this pins the one thing that
/// does: which branch of the canvas drew, and what it wrote on the document
/// before it did.
#[test]
fn the_same_table_draws_two_densities_by_where_its_pane_is() {
    let mut win = Live::open();
    let compact = win.drawn();
    assert!(
        compact
            .band
            .iter()
            .all(|c| c.density == GridDensity::Compact
                && c.leaf.is_none()
                && c.stats.is_none()
                && c.bars.is_empty()
                && c.rug.is_some()
                && c.distinct.is_some()),
        "beneath the hero the band draws the compact rows — the distinct \
         count among them — and no others: {:?}",
        compact.band
    );

    win.click_table();
    let full = win.drawn();
    assert!(
        full.band
            .iter()
            .all(|c| c.density == GridDensity::Full && c.distinct.is_none()),
        "as the canvas's view the band draws at the full density, where the \
         distinct count is a clause of the caption rows rather than a row of \
         its own: {:?}",
        full.band
    );

    let names = |drawn: &brightfield_shell::data_grid::TableDrawn| -> Vec<String> {
        let mut out: Vec<String> = drawn.band.iter().map(|c| c.name.clone()).collect();
        out.sort();
        out
    };
    assert!(
        !names(&compact).is_empty() && !names(&full).is_empty(),
        "one of the two frames drew no columns"
    );
}

// ---------------------------------------------------------------------------
// AC2 — the compact band's own row states the distinct count.
// ---------------------------------------------------------------------------

/// **AC2 — the compact band draws the distinct count, off the file's own
/// numbers.**
///
/// `house_age` has 52 distinct values across 240 rows with no nulls, so a
/// regression that counted rows instead of distinct values reads 240 here,
/// not 52. The assertion above the read guards that: if a future fixture
/// swap ever gave `house_age` a distinct count equal to its row count, this
/// test would stop being able to tell the two apart, and that assertion is
/// what would say so. Checked against [`fixture_stats`], which reads the
/// CSV directly rather than through a second query.
#[test]
fn the_compact_bands_own_row_states_the_distinct_count() {
    let mut win = Live::open();
    let drawn = win.drawn();
    let oracle = fixture_stats();
    let want = oracle.get("house_age").expect("the fixture has house_age");
    assert_ne!(
        want.distinct, want.rows,
        "this test pins nothing if house_age's distinct count and its row \
         count happen to be the same number"
    );

    let cell = drawn
        .band_named("house_age")
        .unwrap_or_else(|| panic!("the compact band drew no cell for house_age"));
    assert_eq!(cell.density, GridDensity::Compact);
    #[allow(clippy::cast_possible_truncation)]
    let want_distinct = want.distinct as u64;
    assert_eq!(
        cell.distinct,
        Some(want_distinct),
        "the compact band's distinct count is {:?} and the file has {}",
        cell.distinct,
        want.distinct
    );
    let text = cell
        .distinct_text
        .clone()
        .unwrap_or_else(|| panic!("house_age drew no distinct-count text: {cell:?}"));
    assert_eq!(text, format!("{} distinct", want.distinct));

    // …and it is on screen, not merely in the record.
    let painted: Vec<String> = texts(&win.shapes())
        .into_iter()
        .filter(|(pos, _)| cell.cell.contains(*pos))
        .map(|(_, text)| text)
        .collect();
    assert!(
        painted.contains(&text),
        "the record says the compact band drew {text:?} and no galley inside \
         the cell carries it. Painted there: {painted:?}"
    );
}

// ---------------------------------------------------------------------------
// AC2 — the distinct count draws below the rug, never over it.
// ---------------------------------------------------------------------------

/// **AC2 — the compact band's distinct-count row is stacked below the range
/// row and the rug, not painted over the rug's pixel columns.**
///
/// The record above only says a galley carrying the right text exists
/// somewhere inside the cell — it says nothing about where, so a change that
/// painted the distinct count at the top of the plot area, on top of the rug,
/// would leave every other assertion in this file green while a reader saw
/// the count sitting on the distribution it is meant to sit under. This reads
/// the rects the frame actually drew and pins the stacking order: the centre
/// of the distinct row's line sits below the centre of the range row's, and
/// its box never overlaps the rug's at all. Centres, not edges — the comment
/// in the body says why.
#[test]
fn the_compact_bands_distinct_row_draws_below_the_range_and_never_over_the_rug() {
    let win = Live::open();
    let drawn = win.drawn();
    let cell = drawn
        .band_named("house_age")
        .unwrap_or_else(|| panic!("the compact band drew no cell for house_age"));
    assert_eq!(cell.density, GridDensity::Compact);

    let rug = cell
        .rug
        .unwrap_or_else(|| panic!("house_age drew no rug: {cell:?}"));
    let (range_lo, range_hi) = cell
        .range_rects
        .unwrap_or_else(|| panic!("house_age drew no range: {cell:?}"));
    let distinct_rect = cell
        .distinct_rect
        .unwrap_or_else(|| panic!("house_age drew no distinct-count rect: {cell:?}"));

    // Adjacent rows are packed tighter than a caption glyph's own ascent and
    // descent, so a correctly-stacked pair's bounding boxes can still touch
    // by a point at the seam — comparing bounding-box edges would read that
    // as a failure. The center of each painted line is the row it belongs
    // to, with none of that slop, so that is what stacking order is read
    // from here.
    let range_mid = (range_lo.center().y + range_hi.center().y) / 2.0;
    assert!(
        distinct_rect.center().y > range_mid,
        "the distinct row at {distinct_rect:?} (center y {}) is not below \
         the range row's own line (center y {range_mid}), so it is stacked \
         ahead of the range instead of below it",
        distinct_rect.center().y
    );
    assert!(
        !distinct_rect.intersects(rug),
        "the distinct row at {distinct_rect:?} overlaps the rug's rect \
         {rug:?} — a reader would see the count painted on the rug's pixel \
         columns instead of below them"
    );
    assert!(
        cell.cell.contains_rect(distinct_rect),
        "the distinct row at {distinct_rect:?} is not inside the band's own \
         cell {:?}",
        cell.cell
    );
}

// ---------------------------------------------------------------------------
// The grid view says how much of the table is across, like the grid pane beneath the hero.
// ---------------------------------------------------------------------------

/// **The grid as the canvas's view carries the `N of M columns` readout too.**
///
/// The full density's 128-point floor puts nine columns at 1,152 points before
/// the scrollbar, so at a narrower window where columns genuinely fall off the
/// trailing edge the lone grid pane draws its `"N of M columns"` readout inside
/// its own header band.
#[test]
fn the_grid_view_says_how_many_of_the_tables_columns_are_across() {
    let mut win = Live::open();
    win.click_table();
    // Narrow the window so trailing columns fall off screen rather than
    // sitting 94% visible at 1440x900 with the right rail shut.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, SCREEN.1));
    win.settle();
    let panes = win.app.canvas_panes().clone();
    let grid = panes
        .panes
        .iter()
        .find(|p| p.name == "grid")
        .expect("the grid pane drew");
    let drawn = win.drawn();
    assert!(
        drawn.on_screen() < drawn.columns,
        "all {} columns fit the grid pane's {} points at {:?}, so there \
         is no readout due and this test would hold with it deleted",
        drawn.columns,
        grid.body.width(),
        win.screen.size()
    );
    assert!(
        drawn.on_screen() > 0,
        "no column drew visibly, so the record the readout is built from says \
         the grid put nothing on screen"
    );
    let (rect, note) = panes
        .rows_note
        .clone()
        .expect("the grid pane drew its readout");
    assert_eq!(
        note,
        format!("{} of {} columns", drawn.on_screen(), drawn.columns),
        "the readout does not say what the frame laid out"
    );
    assert!(
        grid.header.contains_rect(rect),
        "the readout at {rect:?} is not inside the grid pane's own header band \
         {:?}",
        grid.header
    );
}

// ---------------------------------------------------------------------------
// What a column MEANS, in the full band's own row.
// ---------------------------------------------------------------------------
//
// The band's leaf-and-storage row is drawn either way, and until a type source
// reached this pane both halves of it said the same word: with no label to
// state, `ColumnFacts::leaf` falls back to the storage type and the full
// header read `VARCHAR   VARCHAR`. The three tests below are the two branches
// and the pair of them in one process.
//
// THE FIXTURE IS A COLUMN NO DATABASE TYPE COULD HAVE CLASSIFIED, which is the
// whole of why it is not the housing sample the rest of this file uses.
// `reply_addresses_sample.csv` holds email addresses under a column named
// `reply_to` — a name carrying no clue, so the label follows from the values —
// and DuckDB reads it as `VARCHAR`, the same answer it gives a column of
// postcodes and a column of free text. `identity.person.email` is what the
// product adds on top of that, and the two are different strings, so a
// regression to storage types reddens rather than passing on a coincidence.

/// An empty DuckDB extension directory of this call's own.
///
/// A fresh one per call rather than one per process: the two-sources test opens
/// the same file twice, and a second open that found what the first left behind
/// would be reading a cache again — a smaller version of the machine-shaped
/// cache this exists to remove.
fn cold_cache() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NTH: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "bf-cold-extensions-{}-{}",
        std::process::id(),
        NTH.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).expect("an empty extension directory");
    dir
}

/// The table whose one text column means something.
fn reply_addresses() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/reply_addresses_sample.csv")
}

/// The column of that table this section is about, and the two strings it is
/// held to.
const MEANT: &str = "reply_to";
const STORAGE: &str = "VARCHAR";
const LEAF: &str = "email";

/// A real FineType bundle, from `BRIGHTFIELD_FINETYPE_BUNDLE`.
///
/// Assembled by `scripts/fetch-finetype-bundle.sh` from the release
/// `packaging/finetype-pin.env` pins — a real extension and a real model, not
/// a synthesised trailer, because a stub that answered `identity.person.email`
/// would be this test asking itself a question. The tests that need one are
/// `#[ignore]`d so a plain `cargo test` on a machine with no bundle reports
/// them as skipped rather than failed; the workflow step named
/// `the grid names what a column means` in `.github/workflows/test.yml` fetches
/// one, runs them by name and holds libtest's executed count to a floor, which
/// is what stops "ignored in CI" being what this section quietly settles for.
fn bundle_from_env() -> TypeSourceSpec {
    let dir = std::path::PathBuf::from(
        std::env::var_os("BRIGHTFIELD_FINETYPE_BUNDLE")
            .expect("BRIGHTFIELD_FINETYPE_BUNDLE is not set"),
    );
    assert!(
        dir.join("finetype.duckdb_extension").is_file(),
        "BRIGHTFIELD_FINETYPE_BUNDLE={} carries no finetype.duckdb_extension, so it is \
         not a bundle",
        dir.display()
    );
    TypeSourceSpec::Bundle(dir)
}

/// One column's cell of the band the grid drew, by the name the table spells.
///
/// Named at three segments and not as the bare word, because
/// `the_prose_rules_separate_the_shipped_corpus` in
/// `crates/brightfield-shell/tests/start_interaction.rs` collects every `fn`
/// under `tests/` as a test name and holds the ones the shipped start prose
/// backticks to a four-segment floor. A helper called `cell` collides with a
/// start whose prose says `cell`, and the gate then reads a one-segment token
/// as a cited test.
fn band_cell_named(
    drawn: &brightfield_shell::data_grid::TableDrawn,
    name: &str,
) -> brightfield_shell::column_header::ColumnBandDrawn {
    drawn
        .band
        .iter()
        .find(|cell| cell.name == name)
        .unwrap_or_else(|| {
            let drew: Vec<&str> = drawn.band.iter().map(|c| c.name.as_str()).collect();
            panic!("the band drew no cell for {name:?}; it drew {drew:?}")
        })
        .clone()
}

/// **AC1 and AC2 — the full header names what the column means, not how it is
/// stored.**
///
/// Read off `ColumnBandDrawn`, which is recorded from the expressions that
/// paint, and then confirmed against the galleys the same frame put inside that
/// cell's own rect — so a record that says `email` while the pane draws
/// something else fails here rather than reading as a pass.
///
/// The two strings are asserted separately and then asserted to differ. Either
/// one alone is satisfiable by the bug: a header that had regressed to storage
/// types would draw `VARCHAR` in both halves of the row and still carry a
/// storage type where one is expected.
#[test]
#[ignore = "needs a FineType bundle: set BRIGHTFIELD_FINETYPE_BUNDLE"]
fn the_full_band_names_what_a_varchar_column_means() {
    let mut win = Live::open_typed(&reply_addresses(), Some(bundle_from_env()));
    win.click_table();
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(NodeView::Grid),
        "clicking the grid row puts the grid on the canvas"
    );
    let drawn = win.drawn();
    let cell = band_cell_named(&drawn, MEANT);
    assert_eq!(
        cell.density,
        GridDensity::Full,
        "the leaf-and-storage row is the full density's, so a cell drawn at the \
         compact one would state neither: {cell:?}"
    );
    assert_eq!(
        cell.storage.as_deref(),
        Some(STORAGE),
        "DuckDB stored {MEANT} as {STORAGE} and the band's storage half has to \
         say so: {cell:?}"
    );
    assert_eq!(
        cell.leaf.as_deref(),
        Some(LEAF),
        "{MEANT} holds email addresses and a build carrying a type source knows \
         it; the band's finetype half drew {:?}: {cell:?}",
        cell.leaf
    );
    assert_ne!(
        cell.leaf, cell.storage,
        "the two halves of the row drew the same word, which is the header \
         reading {STORAGE} twice — the state this fixture exists to fail on"
    );

    // …and on screen, inside this column's own cell.
    let painted: Vec<String> = texts(&win.shapes())
        .into_iter()
        .filter(|(pos, _)| cell.cell.contains(*pos))
        .map(|(_, text)| text)
        .collect();
    assert!(
        painted.iter().any(|t| t == LEAF),
        "the record says the band drew {LEAF:?} and no galley inside \
         {MEANT}'s cell {:?} carries it. Painted there: {painted:?}",
        cell.cell
    );
}

/// **AC3 — with no type source the header still states the storage type.**
///
/// The behaviour a build with no bundle had before this file named a type
/// source, held as a test rather than assumed: the row is drawn, both halves
/// say `VARCHAR`, and the window settles without a panic or a blank.
///
/// `None` is passed rather than left to `OpenOptions::default`, which looks for
/// a bundle beside the running executable — and what sits beside a test binary
/// is `target/debug/deps`, whose contents this test does not control.
#[test]
fn a_varchar_column_with_no_type_source_draws_its_storage_type() {
    let mut win = Live::open_typed(&reply_addresses(), None);
    win.click_table();
    let drawn = win.drawn();
    let cell = band_cell_named(&drawn, MEANT);
    assert_eq!(cell.density, GridDensity::Full);
    assert_eq!(
        cell.storage.as_deref(),
        Some(STORAGE),
        "with nobody to ask, the storage half is still DuckDB's answer: {cell:?}"
    );
    assert_eq!(
        cell.leaf.as_deref(),
        Some(STORAGE),
        "with nobody to ask, the finetype half falls back to the storage type — \
         it does not go empty, and it does not go missing: {cell:?}"
    );
    let painted: Vec<String> = texts(&win.shapes())
        .into_iter()
        .filter(|(pos, _)| cell.cell.contains(*pos))
        .map(|(_, text)| text)
        .collect();
    assert!(
        painted.iter().any(|t| t == STORAGE),
        "no galley inside {MEANT}'s cell {:?} carries {STORAGE}, so the row the \
         record claims is drawn is not on screen. Painted there: {painted:?}",
        cell.cell
    );
}

/// **AC4 — two type sources, one file, one process.**
///
/// The `OnceLock` inside `LoadOptions::packaged` resolves the bundle location
/// once per process, so a seam that had merely set it would let one case in a
/// suite answer for the cases after it — and a suite that can hold a single
/// type source cannot compare two. This opens the same file twice in one
/// process and each open answers its own way.
///
/// The order is deliberate: the bundle first, so the second open is the one
/// that would inherit a cached answer if anything cached one.
#[test]
#[ignore = "needs a FineType bundle: set BRIGHTFIELD_FINETYPE_BUNDLE"]
fn one_process_opens_one_file_with_a_type_source_and_without_one() {
    let path = reply_addresses();

    let mut labelled = Live::open_typed(&path, Some(bundle_from_env()));
    labelled.click_table();
    let with = band_cell_named(&labelled.drawn(), MEANT);

    let mut plain = Live::open_typed(&path, None);
    plain.click_table();
    let without = band_cell_named(&plain.drawn(), MEANT);

    assert_eq!(with.storage, without.storage, "one file, one storage type");
    assert_eq!(
        with.leaf.as_deref(),
        Some(LEAF),
        "the first open carried a bundle: {with:?}"
    );
    assert_eq!(
        without.leaf.as_deref(),
        Some(STORAGE),
        "the second open carried none, and got the first one's answer instead \
         of its own: {without:?}"
    );
}
