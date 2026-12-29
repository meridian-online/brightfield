//! `make-geometry` in the window: turn coordinate columns, WKT, WKB, hex WKB,
//! or GeoJSON into a column of map shapes.

use super::map_shapes::{form as draw_fields, Field, FieldKind, When};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::chart_kinds::type_base;

const FORMATS: [(&str, &str); 5] = [
    ("coordinates", "Coordinates"),
    ("wkt", "WKT"),
    ("wkb", "WKB"),
    ("hex_wkb", "Hex WKB"),
    ("geojson", "GeoJSON"),
];

const UNREADABLE: [(&str, &str); 2] = [("fail", "Stop step"), ("null", "Leave null")];

/// Fields drawn for `make-geometry` in the inspector's Operation section.
pub static FIELDS: [Field; 7] = [
    Field {
        key: "format",
        caption: "FORMAT",
        kind: FieldKind::Choice {
            options: &FORMATS,
            default: Some("coordinates"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "x",
        caption: "X OR LONGITUDE",
        kind: FieldKind::TableColumn { optional: None },
        when: Some(When {
            key: "format",
            values: &["coordinates"],
        }),
        note: None,
    },
    Field {
        key: "y",
        caption: "Y OR LATITUDE",
        kind: FieldKind::TableColumn { optional: None },
        when: Some(When {
            key: "format",
            values: &["coordinates"],
        }),
        note: None,
    },
    Field {
        key: "column",
        caption: "SHAPE TEXT OR BINARY COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: Some(When {
            key: "format",
            values: &["wkt", "wkb", "hex_wkb", "geojson"],
        }),
        note: None,
    },
    Field {
        key: "crs",
        caption: "COORDINATE SYSTEM (OPTIONAL)",
        kind: FieldKind::Text { hint: "EPSG:4326" },
        when: None,
        note: None,
    },
    Field {
        key: "unreadable",
        caption: "UNREADABLE VALUES",
        kind: FieldKind::Choice {
            options: &UNREADABLE,
            default: Some("fail"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "into",
        caption: "NEW COLUMN (OPTIONAL)",
        kind: FieldKind::NewColumn { hint: "geometry" },
        when: None,
        note: None,
    },
];

/// Find a FineType-identified `(longitude, latitude)` coordinate pair from
/// `b.facts`: either explicit `geography.coordinate.longitude` /
/// `geography.coordinate.latitude` labels, or a `coordinate` / `paired` pair
/// resolved by label or name.
fn finetype_coordinate_pair(b: &Begin<'_>) -> Option<(String, String)> {
    let lon_by_label = b
        .facts
        .iter()
        .find(|f| f.label.as_deref() == Some("geography.coordinate.longitude"));
    let lat_by_label = b
        .facts
        .iter()
        .find(|f| f.label.as_deref() == Some("geography.coordinate.latitude"));
    if let (Some(lon), Some(lat)) = (lon_by_label, lat_by_label) {
        if !lon.column.eq_ignore_ascii_case(&lat.column) {
            return Some((lon.column.clone(), lat.column.clone()));
        }
    }
    for fact in b.facts {
        let Some(other_name) = fact.paired.as_deref() else {
            continue;
        };
        if !fact.coordinate {
            continue;
        }
        let is_lon = |name: &str| {
            ["longitude", "lon", "lng"]
                .iter()
                .any(|c| name.eq_ignore_ascii_case(c))
        };
        let is_lat = |name: &str| {
            ["latitude", "lat"]
                .iter()
                .any(|c| name.eq_ignore_ascii_case(c))
        };
        if is_lon(&fact.column) && is_lat(other_name) {
            return Some((fact.column.clone(), other_name.to_string()));
        }
        if is_lat(&fact.column) && is_lon(other_name) {
            return Some((other_name.to_string(), fact.column.clone()));
        }
    }
    None
}

fn cursor_is_text(b: &Begin<'_>) -> Option<String> {
    let col = b.column?;
    let fact = b
        .facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(col))?;
    matches!(
        type_base(&fact.storage).as_str(),
        "VARCHAR" | "TEXT" | "STRING"
    )
    .then(|| col.to_string())
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("make-geometry");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let mut draft = Draft::empty("make-geometry");
    draft.on = Some(table.to_string());
    if let Some((lon, lat)) = finetype_coordinate_pair(b) {
        draft.set("x", lon);
        draft.set("y", lat);
        draft.set("crs", "EPSG:4326".to_string());
    } else if let Some(col) = cursor_is_text(b) {
        draft.set("format", "wkt".to_string());
        draft.set("column", col);
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draw_fields(draft, ui, cx, &FIELDS)
}

static UI: OperationUi = OperationUi {
    long_name: "make-geometry",
    verb: "make-geometry",
    stage: Stage::Model,
    icon: "map-pin",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "shapes",
        from: By::Nothing,
        with_by: false,
    },
};

/// Brightfield's slot for `make-geometry`.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::{empty_description, test_fact};
    use crate::operation_ui::map_shapes::{effective_value, switch};
    use brightfield_protocol::silver::FinetypeTransforms;

    #[test]
    fn begin_detects_coordinate_pair_text_wkt_or_empty_coordinates() {
        let desc = empty_description("make-geometry");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();

        // 1. FineType coordinate pair -> coordinates with EPSG:4326.
        let mut lon = test_fact("lon", "DOUBLE");
        lon.label = Some("geography.coordinate.longitude".into());
        let mut lat = test_fact("lat", "DOUBLE");
        lat.label = Some("geography.coordinate.latitude".into());
        let cols = vec!["lon".into(), "lat".into(), "name".into()];
        let facts = vec![lon, lat, test_fact("name", "VARCHAR")];
        let b = Begin {
            start: Start::Cell,
            table: Some("places"),
            column: Some("name"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins with coordinates");
        assert_eq!(effective_value(&draft, &FIELDS, "format"), "coordinates");
        assert_eq!(draft.value("x"), Some("lon"));
        assert_eq!(draft.value("y"), Some("lat"));
        assert_eq!(draft.value("crs"), Some("EPSG:4326"));

        // Switching to `wkt` empties `x` and `y`.
        switch(&mut draft, &FIELDS, "format", "wkt");
        assert_eq!(draft.value("x"), Some(""));
        assert_eq!(draft.value("y"), Some(""));

        // 2. Text cursor with no coordinate pair -> `wkt` on cursor, no CRS guessed.
        let text_cols = vec!["id".into(), "wkt_col".into()];
        let text_facts = vec![test_fact("id", "BIGINT"), test_fact("wkt_col", "VARCHAR")];
        let b_text = Begin {
            column: Some("wkt_col"),
            columns: &text_cols,
            facts: &text_facts,
            ..b
        };
        let draft_wkt = begin(&b_text).expect("begins on wkt");
        assert_eq!(draft_wkt.value("format"), Some("wkt"));
        assert_eq!(draft_wkt.value("column"), Some("wkt_col"));
        assert_eq!(draft_wkt.value("crs"), None);

        // 3. Numeric cursor with no coordinate pair -> empty coordinates, no CRS guessed.
        let b_num = Begin {
            column: Some("id"),
            columns: &text_cols,
            facts: &text_facts,
            ..b
        };
        let draft_empty = begin(&b_num).expect("begins empty");
        assert_eq!(
            effective_value(&draft_empty, &FIELDS, "format"),
            "coordinates"
        );
        assert_eq!(draft_empty.value("x"), None);
        assert_eq!(draft_empty.value("y"), None);
        assert_eq!(draft_empty.value("crs"), None);
    }
}
