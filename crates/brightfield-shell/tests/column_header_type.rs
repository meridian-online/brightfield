//! **The compact header band names each column's type by its catalogue title
//! and icon.**
//!
//! The title and icon reach the band on the column's own facts, set from a
//! catalogue by its label, so these tests build a small catalogue inline and
//! need no bundle. Its email entry carries the title and icon FineType's
//! catalogue gives that label from v0.6.69; its full-name entry carries no
//! icon, as every entry of an earlier catalogue carries none.

use brightfield_engine::semantic::{parse_schema_catalogue, SchemaCatalogue};
use brightfield_shell::column_header::{
    band_content_width, column_header_frame, draw_column_band, ColumnBandDrawn, GridDensity,
};
use brightfield_shell::design::Mode;
use brightfield_shell::one_step::ColumnFacts;
use meridian_design::spacing;

const EMAIL: &str = "identity.person.email";
const FULL_NAME: &str = "identity.person.full_name";

/// A catalogue of this test's own, in the shape the bundle's exporter emits.
fn catalogue() -> SchemaCatalogue {
    parse_schema_catalogue(
        r#"[
          {"x-finetype-label": "identity.person.email", "title": "Email Address",
           "pattern": "^.+@.+$", "x-finetype-icon": "mail"},
          {"x-finetype-label": "identity.person.full_name", "title": "Full Name",
           "pattern": "^.+$"}
        ]"#,
    )
    .expect("a well-formed catalogue")
}

/// A column the way an open names it: the title and icon come from `catalogue`
/// by the label, as `OneStepProtocol::name_types` sets them.
fn facts(column: &str, label: Option<&str>) -> ColumnFacts {
    let catalogue = catalogue();
    ColumnFacts {
        column: column.to_string(),
        label: label.map(str::to_string),
        leaf: label
            .map_or("VARCHAR", |l| l.rsplit('.').next().unwrap_or(l))
            .to_string(),
        storage: "VARCHAR".to_string(),
        tile: None,
        because: String::new(),
        paired: None,
        coordinate: false,
        rows: 240,
        nulls: 4,
        invalid: 0,
        min: None,
        max: None,
        moments: None,
        distinct: 0,
        distinct_approximate: false,
        top_values: Vec::new(),
        temporal: None,
        title: label.and_then(|l| catalogue.title(l)).map(str::to_string),
        icon: label.and_then(|l| catalogue.icon(l)).map(str::to_string),
        representation: brightfield_shell::representation::Representation::default(),

        struct_path: Vec::new(),
    }
}

/// Draw `facts` as a compact band cell `width` points wide; hand back what it
/// drew and every string painted inside the cell.
fn draw(facts: &ColumnFacts, width: f32, mode: Mode) -> (ColumnBandDrawn, Vec<String>) {
    let frame = column_header_frame(GridDensity::Compact, mode);
    let origin = egui::pos2(8.0, 8.0);
    let cell = egui::Rect::from_min_size(origin, egui::vec2(width, frame.extent()));
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(cell.right() + 8.0, cell.bottom() + 8.0),
        )),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut drawn = None;
    let out = ctx.run_ui(raw, |ui| {
        drawn = Some(draw_column_band(ui.painter(), cell, 0, facts, 0, &frame));
    });
    let mut texts = Vec::new();
    for clipped in &out.shapes {
        collect(&clipped.shape, &mut texts);
    }
    (drawn.expect("the band drew"), texts)
}

/// Each galley's text as placed, row by row: `Galley::text` is the source
/// string, which an elided title still carries whole.
fn collect(shape: &egui::epaint::Shape, into: &mut Vec<String>) {
    match shape {
        egui::epaint::Shape::Text(t) => {
            into.push(t.galley.rows.iter().map(|row| row.text()).collect());
        }
        egui::epaint::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, into)),
        _ => {}
    }
}

#[test]
fn compact_band_reads_title_and_icon_by_text() {
    let title = "Email Address";

    let (drawn, texts) = draw(&facts("reply_to", Some(EMAIL)), 220.0, Mode::Light);
    assert_eq!(drawn.title.as_deref(), Some(title));
    assert!(
        drawn.hover_text.contains(title),
        "the band's hover tooltip must name {title:?}; got {:?}",
        drawn.hover_text
    );
    assert!(
        !texts.iter().any(|t| t == title),
        "the compact band keeps the FineType title on hover rather than at rest; it painted {texts:?}"
    );
    // The catalogue's icon leads the cell, in place of the `user` icon the
    // label's family would otherwise give it.
    assert_eq!(drawn.glyph, "mail");
    assert!(
        drawn.missing_mark.is_some(),
        "a column with missing values draws an amber mark at rest"
    );

    // An unlabelled column names no type.
    let (plain, texts) = draw(&facts("note", None), 220.0, Mode::Light);
    assert_eq!(plain.title, None);
    assert!(!plain.hover_text.contains(title));
    assert!(!texts.iter().any(|t| t == title));
}

#[test]
fn a_label_the_catalogue_names_no_icon_for_takes_its_family_icon() {
    assert_eq!(
        catalogue().icon(FULL_NAME),
        None,
        "this catalogue names no icon for a full name"
    );
    let (drawn, texts) = draw(&facts("sender", Some(FULL_NAME)), 220.0, Mode::Light);
    assert_eq!(drawn.glyph, "user");
    assert_eq!(drawn.icon, None);
    assert!(drawn.title_rect.is_none());
    assert!(
        drawn.hover_text.contains("Full Name"),
        "the family-icon column carries its catalogue title on hover: {:?}",
        drawn.hover_text
    );
    assert!(
        texts.iter().any(|t| t == "sender"),
        "the name is drawn at rest: {texts:?}"
    );
    assert!(
        drawn.missing_mark.is_some(),
        "missing values show the amber mark at rest"
    );
}

#[test]
fn a_narrow_column_still_names_its_type_by_title() {
    let (drawn, texts) = draw(&facts("reply_to", Some(EMAIL)), 96.0, Mode::Light);
    assert_eq!(drawn.title.as_deref(), Some("Email Address"));
    assert_eq!(drawn.glyph, "mail");
    assert!(texts.iter().any(|t| t == "reply_to"), "the name is whole");
    assert!(
        drawn.hover_text.contains("Email Address") && drawn.hover_text.contains("missing"),
        "the hover tooltip carries both the title and missing count: {:?}",
        drawn.hover_text
    );
    let dot = drawn.missing_mark.expect("the amber mark was drawn");
    assert!(
        dot.right() <= drawn.cell.right() - spacing::SPACE_2 + 0.5,
        "the amber mark stays inside the cell's trailing inset"
    );
}

/// **The compact band claims width for the amber missing-value mark** when a
/// column has missing or invalid rows, without widening columns for hover-only
/// FineType titles.
#[test]
fn the_width_a_compact_column_claims_covers_its_title() {
    let frame = column_header_frame(GridDensity::Compact, Mode::Light);
    let with_missing = facts("id", Some(EMAIL));
    let mut clean = with_missing.clone();
    clean.nulls = 0;
    let ctx = egui::Context::default();
    let mut widths = None;
    let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
        widths = Some((
            band_content_width(ui.painter(), &with_missing, &frame),
            band_content_width(ui.painter(), &clean, &frame),
        ));
    });
    let (with, without) = widths.expect("measured");
    assert!(
        with > without,
        "the amber missing mark widens the claim: {with} with it, {without} without"
    );
}

fn snapshot(mode: Mode, name: &str) {
    let columns = [facts("reply_to", Some(EMAIL)), facts("note", None)];
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(480.0, 100.0))
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui(move |ui| {
            brightfield_shell::design::apply(ui.ctx(), mode);
            let frame = column_header_frame(GridDensity::Compact, mode);
            for (i, column) in columns.iter().enumerate() {
                let left = 8.0 + i as f32 * 232.0;
                let cell = egui::Rect::from_min_size(
                    egui::pos2(left, 8.0),
                    egui::vec2(224.0, frame.extent()),
                );
                draw_column_band(ui.painter(), cell, i, column, i, &frame);
            }
        });
    harness.run();
    crate::support::gpu_jitter::harness_snapshot(&mut harness, name);
}

#[test]
fn compact_band_light_baseline() {
    snapshot(Mode::Light, "column_header_type_light");
}

#[test]
fn compact_band_dark_baseline() {
    snapshot(Mode::Dark, "column_header_type_dark");
}
