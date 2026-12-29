//! The dense regions of a two-column plot, found off the UI thread and drawn
//! over the plot.
//!
//! Every test reads what a person would see: which plots get regions, when
//! they arrive, that a zoom recomputes them over what is on screen, and that
//! two names never sit on top of each other. The fixture is the earthquake
//! start's panel, over the start's own table, with no GPU.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use brightfield_engine::{ColumnProfile, SemanticType};
use brightfield_render::channel::Channel;
use brightfield_render::scale::ViewExtent;
use brightfield_shell::app::ChartDoc;
use brightfield_shell::data_file::OpenOptions;
use brightfield_shell::design::Mode;
use brightfield_shell::navigation::NavOutcome;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::region_names::MIN_CATEGORY_LETTERS;
use brightfield_shell::regions::{place_names, qualifying_layer, RegionsWorker};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_spec::{parse_spec, Format};

fn start_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/starts/usgs-earthquakes-2025")
        .canonicalize()
        .expect("the earthquake start is in the repository")
}

/// The SELECT query inside a `CREATE OR REPLACE TABLE` model file, skipping
/// leading `--` comments and stripping a trailing semicolon.
fn model_select(sql: &str, table: &str) -> String {
    let body: String = sql
        .lines()
        .skip_while(|line| {
            let trimmed = line.trim();
            trimmed.is_empty() || trimmed.starts_with("--")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let quoted = format!("CREATE OR REPLACE TABLE \"{table}\" AS");
    let unquoted = format!("CREATE OR REPLACE TABLE {table} AS");
    let rest = body
        .trim_start()
        .strip_prefix(&quoted)
        .or_else(|| body.trim_start().strip_prefix(&unquoted))
        .unwrap_or_else(|| panic!("expected CREATE OR REPLACE TABLE {table} AS in:\n{sql}"));
    rest.trim().trim_end_matches(';').trim().to_string()
}

/// The start's panel, unchanged, over its table: the start's own model step
/// (`models/02_earthquakes.sql`) as a `query:` source reading the start's
/// Parquet, which is the table the panel reads once the start has run, and its
/// countries step (`models/03_countries.sql`) as the source of the countries
/// the map draws behind its points.
fn earthquake_spec() -> String {
    let dir = start_dir();
    let panel = std::fs::read_to_string(dir.join("panels/dashboard.yaml")).expect("panel");
    let model = std::fs::read_to_string(dir.join("models/02_earthquakes.sql")).expect("model");
    let parquet = dir.join("data/earthquakes_2025.parquet");
    let select = model_select(&model, "earthquakes").replace(
        "FROM raw_earthquakes",
        &format!("FROM '{}'", parquet.display()),
    );
    let select: String = select
        .lines()
        .map(|line| format!("      {line}\n"))
        .collect();
    let countries = model_select(
        &std::fs::read_to_string(dir.join("models/03_countries.sql")).expect("the countries step"),
        "countries",
    )
    .replace(
        "'data/boundaries/",
        &format!("'{}/data/boundaries/", dir.display()),
    );
    format!("data:\n  earthquakes:\n    query: |\n{select}  countries:\n    query: {countries:?}\n{panel}")
}

/// A live chart document over `spec`, composed at the spec's own size.
fn doc_over(spec: &str) -> ChartDoc {
    let mut live = LiveDashboard::load_str(spec, None).expect("the spec loads");
    let composed = live.present().expect("the spec composes");
    let mut doc = ChartDoc::headless(composed);
    doc.attach_live(live);
    doc
}

/// Frame the document until no region run is in flight.
fn settle_regions(doc: &mut ChartDoc) {
    let deadline = Instant::now() + Duration::from_secs(60);
    doc.tend_regions(None);
    while doc.regions_pending() {
        assert!(Instant::now() < deadline, "the region run did not finish");
        std::thread::sleep(Duration::from_millis(5));
        doc.tend_regions(None);
    }
}

fn worker(doc: &ChartDoc) -> &RegionsWorker {
    doc.live_dashboard().expect("a live document").regions()
}

/// The `(lo, hi)` the plot's scale on `channel` is drawn at.
fn displayed(doc: &ChartDoc, plot: usize, channel: Channel) -> (f64, f64) {
    let scale = doc.composed.plots[plot]
        .scales
        .get(channel)
        .expect("a positional scale");
    let (a, b) = (
        scale.domain_min().expect("continuous"),
        scale.domain_max().expect("continuous"),
    );
    (a.min(b), a.max(b))
}

#[test]
fn the_earthquake_panel_qualifies_on_its_dot_layer() {
    let spec = parse_spec(&earthquake_spec(), Format::Yaml)
        .expect("parses")
        .spec;
    let doc = doc_over(&earthquake_spec());
    let map = &doc.composed.plots[0].path;
    assert_eq!(
        qualifying_layer(&spec, map),
        Some((1, "longitude".to_string(), "latitude".to_string())),
        "the grey dot layer over the whole table is the one regions describe, \
         not the countries below it or the brushed hexbin above it"
    );
}

#[test]
fn a_bar_or_band_plot_does_not_qualify() {
    let source = earthquake_spec();
    let spec = parse_spec(&source, Format::Yaml).expect("parses").spec;
    let doc = doc_over(&source);
    for plot in &doc.composed.plots[1..] {
        assert_eq!(
            qualifying_layer(&spec, &plot.path),
            None,
            "{} draws bars, so it has no regions",
            plot.path
        );
    }

    // A dot plot whose spec asks for a band scale on an axis.
    let banded = "data:\n  t:\n    - { a: 1, b: 2 }\n    - { a: 3, b: 4 }\n\
                  plot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\nxScale: band\n";
    let spec = parse_spec(banded, Format::Yaml).expect("parses").spec;
    assert_eq!(qualifying_layer(&spec, "root"), None);

    // A dot plot over a text column: the spec cannot tell, the drawn scale
    // can, and no run starts for it.
    let mut text = String::from("data:\n  t:\n");
    for i in 0..40 {
        text.push_str(&format!("    - {{ a: \"k{}\", b: {i} }}\n", i % 4));
    }
    text.push_str("plot:\n  - mark: dot\n    data: { from: t }\n    x: a\n    y: b\n");
    let mut doc = doc_over(&text);
    settle_regions(&mut doc);
    assert_eq!(
        worker(&doc).started(),
        0,
        "a band axis starts no region run"
    );
}

#[test]
fn regions_arrive_after_the_first_compose_without_blocking_it() {
    let mut doc = doc_over(&earthquake_spec());
    let map = doc.composed.plots[0].path.clone();
    assert!(
        worker(&doc).regions(&map).is_none(),
        "nothing is computed by the compose itself"
    );
    doc.tend_regions(None);
    assert_eq!(worker(&doc).started(), 1, "the frame starts one run");
    assert!(
        worker(&doc).regions(&map).is_none() && doc.regions_pending(),
        "the frame returns with the run still in flight"
    );
    settle_regions(&mut doc);
    let regions = worker(&doc).regions(&map).expect("the run's answer lands");
    assert!(
        !regions.regions.is_empty(),
        "the earthquake map has regions"
    );
    assert_eq!(regions.names.len(), regions.regions.len());
    assert_eq!(regions.outlines.len(), regions.regions.len());
    assert_eq!(regions.anchors.len(), regions.regions.len());
    assert!(
        regions.names.iter().any(Option::is_some),
        "some region of the map is named from its rows: {:?}",
        regions.names
    );
}

#[test]
fn a_result_for_a_stale_extent_is_dropped() {
    let doc = doc_over(&earthquake_spec());
    let first = doc.region_job(0).expect("the map has a job");
    let mut second = doc.region_job(0).expect("the map has a job");
    second.extent.x = (140.0, 170.0);
    second.extent.y = (35.0, 60.0);
    let wanted = second.extent.clone();
    let map = first.plot_path.clone();

    let mut worker = RegionsWorker::default();
    worker.request(first);
    worker.request(second);
    let deadline = Instant::now() + Duration::from_secs(60);
    while worker.pending() {
        assert!(Instant::now() < deadline, "the region run did not finish");
        std::thread::sleep(Duration::from_millis(5));
        worker.poll();
    }
    assert_eq!(worker.started(), 2);
    assert_eq!(
        worker.superseded(),
        1,
        "the first run was stopped for the second"
    );
    let kept = worker
        .regions(&map)
        .expect("the second run's answer is kept");
    assert_eq!(
        kept.extent, wanted,
        "only the newer extent's answer is kept"
    );
}

#[test]
fn a_settled_zoom_recomputes_over_the_view() {
    let mut doc = doc_over(&earthquake_spec());
    let map = doc.composed.plots[0].path.clone();
    settle_regions(&mut doc);
    let wide = worker(&doc).regions(&map).expect("wide regions").clone();

    assert!(doc.zoom_view(4.0), "the zoom settles");
    settle_regions(&mut doc);
    let zoomed = worker(&doc).regions(&map).expect("zoomed regions");
    assert_eq!(zoomed.extent.x, displayed(&doc, 0, Channel::X));
    assert_eq!(zoomed.extent.y, displayed(&doc, 0, Channel::Y));
    assert_ne!(zoomed.extent, wide.extent, "the zoom moved the grid");
    assert_ne!(
        (&zoomed.regions, &zoomed.names),
        (&wide.regions, &wide.names),
        "the regions were found again over the view"
    );
}

#[test]
fn a_zoom_onto_empty_space_draws_no_regions() {
    let mut doc = doc_over(&earthquake_spec());
    let map = doc.composed.plots[0].path.clone();
    settle_regions(&mut doc);
    // Open ocean off South America's east coast, where no quake of 2025
    // struck.
    let outcome = NavOutcome {
        extent: ViewExtent {
            x: Some((-45.0, -40.0)),
            y: Some((-45.0, -40.0)),
        },
        refused: Vec::new(),
    };
    assert!(doc.note_navigation(0, &outcome));
    doc.settle_navigation();
    doc.pump_navigation();
    settle_regions(&mut doc);
    let regions = worker(&doc).regions(&map).expect("an answer, empty");
    assert_eq!(regions.extent.x, displayed(&doc, 0, Channel::X));
    assert!(regions.regions.is_empty(), "no rows, no regions");
    assert!(place_names(&doc.composed.plots[0], regions).is_empty());
}

#[test]
fn two_names_never_overlap() {
    let mut doc = doc_over(&earthquake_spec());
    settle_regions(&mut doc);
    let plot = &doc.composed.plots[0];
    let regions = worker(&doc).regions(&plot.path).expect("regions");
    let placed = place_names(plot, regions);
    assert!(
        placed.len() >= 2,
        "the wide map places more than one name: {placed:?}"
    );
    for (i, a) in placed.iter().enumerate() {
        for b in &placed[i + 1..] {
            let apart = a.rect.x1 <= b.rect.x0
                || b.rect.x1 <= a.rect.x0
                || a.rect.y1 <= b.rect.y0
                || b.rect.y1 <= a.rect.y0;
            assert!(apart, "{:?} and {:?} overlap", a.text, b.text);
        }
    }
}

/// Two square clusters of a hundred points, at (20, 20) and (75, 75), drawn on
/// axes fixed at 0–100, and filtered by `$threshold`.
const FILTERED: &str = "params:\n  threshold: 0\n\
data:\n  t:\n    query: |\n      \
SELECT 20 + i % 10 AS x, 20 + (i // 10) % 10 AS y FROM range(100) r(i)\n      \
UNION ALL SELECT 75 + i % 10, 75 + (i // 10) % 10 FROM range(100) r(i)\n\
plot:\n  - mark: dot\n    data: { from: t, filter: \"x > $threshold\" }\n    x: x\n    y: y\n\
xDomain: [0, 100]\nyDomain: [0, 100]\n";

#[test]
fn a_parameter_that_filters_the_layer_finds_the_regions_again() {
    let mut doc = doc_over(FILTERED);
    let path = doc.composed.plots[0].path.clone();
    settle_regions(&mut doc);
    let before = worker(&doc).regions(&path).expect("regions").clone();
    assert_eq!(before.regions.len(), 2, "both clusters are regions");
    assert_eq!(worker(&doc).started(), 1);

    assert!(doc.set_param("threshold", 50.0));
    assert_eq!(
        displayed(&doc, 0, Channel::X),
        (0.0, 100.0),
        "the fixed axes keep the extent where it was"
    );
    settle_regions(&mut doc);
    assert_eq!(worker(&doc).started(), 2, "the new rows start a run");
    let after = worker(&doc).regions(&path).expect("regions");
    assert_eq!(after.extent, before.extent);
    assert_eq!(after.regions.len(), 1, "one cluster is left");
    assert_ne!(after.regions, before.regions);
}

#[test]
fn a_slider_drag_finds_the_regions_once_it_lets_go() {
    let mut doc = doc_over(FILTERED);
    let path = doc.composed.plots[0].path.clone();
    settle_regions(&mut doc);
    assert_eq!(worker(&doc).started(), 1);
    assert!(worker(&doc).drawn_on(&doc.composed.plots[0]).is_some());

    // The slider is held down across several frames, each moving the
    // threshold and so the rows the plot draws.
    doc.set_input_dragging(true);
    for threshold in [10.0, 20.0, 30.0, 40.0, 50.0] {
        assert!(doc.set_param("threshold", threshold));
        doc.tend_regions(None);
        assert_eq!(
            worker(&doc).started(),
            1,
            "no run starts while the slider is dragged (threshold {threshold})"
        );
        assert!(
            worker(&doc).regions(&path).is_some(),
            "the answer for the old rows is still held"
        );
        assert!(
            worker(&doc).drawn_on(&doc.composed.plots[0]).is_none(),
            "but it is not drawn over the rows the slider filtered"
        );
    }

    doc.set_input_dragging(false);
    settle_regions(&mut doc);
    assert_eq!(
        worker(&doc).started(),
        2,
        "letting go starts one run, for where the slider was left"
    );
    let drawn = worker(&doc)
        .drawn_on(&doc.composed.plots[0])
        .expect("the new rows' regions are drawn");
    assert_eq!(drawn.regions.len(), 1, "one cluster is left");
}

#[test]
fn old_regions_are_hidden_while_a_zoom_is_answered() {
    let mut doc = doc_over(&earthquake_spec());
    let path = doc.composed.plots[0].path.clone();
    settle_regions(&mut doc);
    assert!(
        worker(&doc).drawn_on(&doc.composed.plots[0]).is_some(),
        "the wide map draws its regions"
    );

    // The zoom settles and starts a run; no frame has taken its answer yet.
    assert!(doc.zoom_view(4.0));
    assert!(doc.regions_pending());
    assert!(
        worker(&doc).regions(&path).is_some(),
        "the wide answer is still held"
    );
    assert!(
        worker(&doc).drawn_on(&doc.composed.plots[0]).is_none(),
        "the wide answer is not drawn over the zoomed map"
    );

    settle_regions(&mut doc);
    assert!(worker(&doc).drawn_on(&doc.composed.plots[0]).is_some());
}

/// Two square clusters of a hundred points each, as [`FILTERED`] draws them,
/// with a `kind` column that says which cluster a row is in.
const KINDS: &str = "data:\n  t:\n    query: |\n      \
SELECT 20 + i % 10 AS x, 20 + (i // 10) % 10 AS y, 'low' AS kind FROM range(100) r(i)\n      \
UNION ALL SELECT 75 + i % 10, 75 + (i // 10) % 10, 'high' FROM range(100) r(i)\n\
plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n\
xDomain: [0, 100]\nyDomain: [0, 100]\n";

/// A text column's profile over the fixture's two hundred rows.
fn text_profile(name: &str) -> ColumnProfile {
    ColumnProfile {
        name: name.to_string(),
        type_name: "VARCHAR".to_string(),
        non_null: 200,
        nulls: 0,
        distinct: 2,
        min: None,
        max: None,
        semantic: SemanticType::NotAsked,
        temporal: None,
        top: None,
        example: None,
        moments: None,
        distinct_approximate: false,
        top_values: Vec::new(),
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    }
}

#[test]
fn a_profile_column_the_rows_lack_leaves_the_outlines() {
    let doc = doc_over(KINDS);
    let mut job = doc.region_job(0).expect("the plot has a job");
    // The profiles carried from an earlier open name a column the rows no
    // longer have, beside one they do.
    job.profiles = Some(vec![text_profile("gone"), text_profile("kind")]);
    let regions = job.run().expect("the regions are found all the same");
    assert_eq!(regions.regions.len(), 2, "both clusters are regions");
    assert_eq!(regions.outlines.len(), 2, "and both are outlined");
    assert!(regions.outlines.iter().all(|rings| !rings.is_empty()));
    assert_eq!(regions.names.len(), 2);
    assert!(
        regions.names.iter().flatten().all(|n| !n.contains("gone")),
        "no name reads the missing column: {:?}",
        regions.names
    );
    assert!(
        regions.names.iter().any(Option::is_some),
        "the column the rows have still names them: {:?}",
        regions.names
    );
}

/// The frame a region answer lands on draws the regions over the page the
/// window already holds: it composes no page and issues no query, and the page
/// it leaves is the page a whole compose draws with those regions on it.
#[test]
fn the_frame_the_regions_land_on_composes_no_page() {
    let mut doc = doc_over(&earthquake_spec());
    let map = doc.composed.plots[0].path.clone();
    let bare_paths = doc.composed.scene.encoding().path_data.len();
    let deadline = Instant::now() + Duration::from_secs(60);
    doc.tend_regions(None);
    let landed = loop {
        assert!(Instant::now() < deadline, "the region run did not finish");
        std::thread::sleep(Duration::from_millis(5));
        let count = |doc: &ChartDoc| {
            let live = doc.live_dashboard().expect("live");
            (live.composes(), live.executes())
        };
        let before = count(&doc);
        if doc.tend_regions(None) {
            break (before, count(&doc));
        }
    };
    assert_eq!(
        landed.1 .0, landed.0 .0,
        "the landing frame composed the page again"
    );
    assert_eq!(
        landed.1 .1, landed.0 .1,
        "the landing frame queried the marks"
    );
    let regions = worker(&doc).regions(&map).expect("the run's answer lands");
    assert!(!regions.regions.is_empty(), "the map has regions");
    let inked = doc.composed.scene.encoding().path_data.clone();
    assert!(
        inked.len() > bare_paths,
        "the regions are drawn over the page"
    );

    // A whole compose, there and back through the other mode: its geometry is
    // the page the landing frame left.
    assert!(doc.set_mode(Mode::Dark) && doc.set_mode(Mode::Light));
    assert_eq!(
        doc.composed.scene.encoding().path_data,
        inked,
        "the page the regions landed on is the page a whole compose draws"
    );
}

/// A zoom on the whole panel moves the map's drawn frame, its brushed hexbin
/// layer included: the hexbin's lattice does not widen the frame back to the
/// whole table once the reader has chosen a narrower one.
#[test]
fn a_zoom_moves_the_frame_of_a_plot_with_a_hexbin_layer() {
    let mut doc = doc_over(&earthquake_spec());
    let (x0, x1) = displayed(&doc, 0, Channel::X);
    let (y0, y1) = displayed(&doc, 0, Channel::Y);

    assert!(doc.zoom_view(4.0), "the zoom settles");
    let (zx0, zx1) = displayed(&doc, 0, Channel::X);
    let (zy0, zy1) = displayed(&doc, 0, Channel::Y);
    assert!(
        zx1 - zx0 < (x1 - x0) / 2.0,
        "the x frame did not zoom: {:?} then {:?}",
        (x0, x1),
        (zx0, zx1)
    );
    assert!(
        zy1 - zy0 < (y1 - y0) / 2.0,
        "the y frame did not zoom: {:?} then {:?}",
        (y0, y1),
        (zy0, zy1)
    );
}

/// Bundled Natural Earth 1:110m countries Parquet used for the point-map
/// backdrop in global-coordinate regression tests.
fn bundled_countries_parquet() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets/boundaries/countries_110m.parquet")
        .canonicalize()
        .expect("bundled countries parquet exists")
}

/// Write a four-continent global point CSV (North America = United States,
/// South America = Brazil, multi-country Africa with `dst = 'U'` across its
/// rows, and multi-country Eurasia with `utc_offset` in `4..=10` above the
/// other continents). When `include_places` is false, `city` and `country`
/// are omitted so the test exercises the no-place-column geographic path too.
fn write_global_airports_csv(name: &str, include_places: bool) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("regions_overlay_global")
        .join(format!("{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp csv dir");
    let path = dir.join(format!("{name}.csv"));

    let mut csv = if include_places {
        String::from("id,name,city,country,latitude,longitude,utc_offset,dst\n")
    } else {
        String::from("id,latitude,longitude,utc_offset,dst\n")
    };
    let mut id = 1_u32;
    let mut push_cluster =
        |lon0: f64, lat0: f64, countries: &[&str], utc_range: (f64, f64), dst: &str| {
            for i in 0..80_u32 {
                let dx = f64::from(i % 10) * 1.2;
                let dy = f64::from(i / 10) * 1.2;
                let lon = lon0 + dx;
                let lat = lat0 + dy;
                let frac = f64::from(i % 8) / 7.0;
                let utc = utc_range.0 + (utc_range.1 - utc_range.0) * frac;
                if include_places {
                    let country = countries[(i as usize) % countries.len()];
                    csv.push_str(&format!(
                        "{id},Station {id},City {id},{country},{lat:.2},{lon:.2},{utc:.1},{dst}\n"
                    ));
                } else {
                    csv.push_str(&format!("{id},{lat:.2},{lon:.2},{utc:.1},{dst}\n"));
                }
                id += 1;
            }
        };

    // North America: 100% United States.
    push_cluster(-104.0, 34.0, &["United States"], (-8.0, -5.0), "A");
    // South America: 100% Brazil.
    push_cluster(-56.0, -20.0, &["Brazil"], (-5.0, -3.0), "S");
    // Africa: five countries (20% each -> none clears 50%), 100% dst = 'U'.
    push_cluster(
        14.0,
        -10.0,
        &["Nigeria", "Kenya", "Egypt", "Morocco", "Ghana"],
        (0.0, 2.0),
        "U",
    );
    // Eurasia: five countries (20% each -> none clears 50%), utc_offset strictly 4..10.
    push_cluster(
        68.0,
        36.0,
        &["France", "Germany", "India", "China", "Japan"],
        (4.0, 10.0),
        "E",
    );

    std::fs::write(&path, csv).expect("write global csv");
    path
}

/// Boot an auto-generated point-map dashboard over `csv` inside an
/// `egui_kittest::Harness` at 1440x900, settle the background region worker,
/// and return `(region_count, placed_labels)`.
fn settled_point_map_labels(csv: &std::path::Path) -> (usize, Vec<String>) {
    let options = OpenOptions {
        countries: brightfield_shell::data_file::CountriesBackdrop::File(
            bundled_countries_parquet(),
        ),
        ..OpenOptions::default()
    };
    let boot = Boot::data_file_with(csv.to_str().expect("utf-8 csv path"), &options)
        .expect("open global csv");
    let app = MeridianApp::headless(boot, Mode::Light);
    if app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        app.open_queue().ask_verb("show-chart");
        if !app.rail_is_collapsed(brightfield_workbench::arrangement::INSPECTOR_RAIL) {
            app.open_queue().ask_verb("toggle-inspector-rail");
        }
    }
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .build_ui_state(
            |ui, app: &mut MeridianApp| {
                app.draw(ui);
            },
            app,
        );
    harness.step();
    harness.step();
    harness.step();
    let deadline = Instant::now() + Duration::from_secs(60);
    while harness.state().chart_doc().regions_pending() {
        assert!(Instant::now() < deadline, "the region run did not finish");
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    harness.step();

    let doc = harness.state().chart_doc();
    let live = doc.live_dashboard().expect("a live document");
    let plot = doc
        .composed
        .plots
        .iter()
        .find(|p| qualifying_layer(live.spec(), &p.path).is_some())
        .expect("the auto-generated point map qualifies for regions");
    let regions = live
        .regions()
        .drawn_on(plot)
        .expect("regions landed on the point map");
    let labels = place_names(plot, regions)
        .into_iter()
        .map(|placed| placed.text)
        .collect();
    (regions.regions.len(), labels)
}

#[test]
fn a_global_point_map_names_readable_places_and_omits_opaque_codes_or_ranges() {
    let csv = write_global_airports_csv("global_with_places", true);
    let (region_count, labels) = settled_point_map_labels(&csv);

    assert!(
        region_count >= 4,
        "expected four continental clusters on the global point map, found {region_count}"
    );
    assert!(
        labels.iter().any(|l| l == "United States"),
        "North America cluster should be named 'United States', got {labels:?}"
    );
    assert!(
        labels.iter().any(|l| l == "Brazil"),
        "South America cluster should be named 'Brazil', got {labels:?}"
    );
    for label in &labels {
        assert!(
            matches!(label.as_str(), "United States" | "Brazil"),
            "unexpected non-place or multi-country fallback label {label:?} in {labels:?}"
        );
        assert!(
            label.chars().filter(|c| c.is_alphabetic()).count() >= MIN_CATEGORY_LETTERS,
            "truncated or short opaque label {label:?} leaked onto the map"
        );
        assert!(
            !label.contains("utc_offset"),
            "raw numeric range label {label:?} leaked onto the map"
        );
    }
}

#[test]
fn a_global_point_map_without_place_columns_never_renders_opaque_codes_or_numeric_ranges() {
    let csv = write_global_airports_csv("global_without_places", false);
    let (region_count, labels) = settled_point_map_labels(&csv);

    assert!(
        region_count >= 4,
        "expected four continental clusters on the global point map, found {region_count}"
    );
    assert!(
        labels.is_empty(),
        "a global point map with only dst codes and utc_offset numbers must draw no labels, got {labels:?}"
    );
}

#[test]
fn dropping_worker_joins_in_flight_duckdb_region_runs() {
    use std::sync::Arc;

    let doc = doc_over(&earthquake_spec());
    for _ in 0..5 {
        let first = doc.region_job(0).expect("the map has a job");
        let mut second = doc.region_job(0).expect("the map has a job");
        second.extent.x = (140.0, 170.0);
        second.extent.y = (35.0, 60.0);

        let probe = Arc::new(());
        let wake_probe = Arc::clone(&probe);
        let mut worker = RegionsWorker::default();
        worker.set_wake(move || {
            let _keep = &wake_probe;
        });
        worker.request(first);
        worker.request(second);
        // Drop immediately while both the superseded and active runs are in
        // flight inside DuckDB. Every spawned thread holds a clone of `wake`
        // until it exits, so strong_count == 1 after drop proves every worker
        // thread was joined.
        drop(worker);
        assert_eq!(
            Arc::strong_count(&probe),
            1,
            "every region worker thread exited and was joined before drop returned"
        );
    }
}
