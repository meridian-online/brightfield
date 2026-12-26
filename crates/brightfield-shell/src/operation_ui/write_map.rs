//! `write-map`: write a table with a `GEOMETRY` column to a local map file
//! (GeoJSON, GeoJSONL, GeoPackage, Shapefile, FlatGeobuf, GML, KML, or Esri
//! FileGDB `.gdb` folder) using DuckDB's `spatial` extension.

use meridian_design::spacing;

use super::form::{
    available_columns, caption, choice_row, column_single_select, note, scroll_form, text_field,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{default_destination, draft_field, DestinationOptions};

/// Widget id for the fallback geometry column text input when no table schema is loaded yet.
pub const GEOMETRY_FIELD: &str = "op-write-map-geometry-text";

/// Widget id for the optional coordinate reference system input (`crs`).
pub const CRS_FIELD: &str = "op-write-map-crs";

const MAP_FORMATS: [(&str, &str); 8] = [
    ("geojson", "GeoJSON"),
    ("gpkg", "GeoPackage"),
    ("shp", "Shapefile"),
    ("fgb", "FlatGeobuf"),
    ("geojsonl", "GeoJSONL"),
    ("gml", "GML"),
    ("kml", "KML"),
    ("gdb", "FileGDB (.gdb)"),
];

const GEOMETRY_TYPES_OPTIONAL: [(&str, &str); 7] = [
    ("", "Auto"),
    ("POINT", "Point"),
    ("LINESTRING", "LineString"),
    ("POLYGON", "Polygon"),
    ("MULTIPOINT", "MultiPoint"),
    ("MULTILINESTRING", "MultiLineString"),
    ("MULTIPOLYGON", "MultiPolygon"),
];

const GEOMETRY_TYPES_REQUIRED: [(&str, &str); 6] = [
    ("POINT", "Point"),
    ("LINESTRING", "LineString"),
    ("POLYGON", "Polygon"),
    ("MULTIPOINT", "MultiPoint"),
    ("MULTILINESTRING", "MultiLineString"),
    ("MULTIPOLYGON", "MultiPolygon"),
];

fn is_geometry_storage(storage: &str) -> bool {
    storage.trim().to_ascii_uppercase().starts_with("GEOMETRY")
}

fn is_geometry_column(b: &Begin<'_>, column: &str) -> bool {
    b.facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(column))
        .is_some_and(|f| is_geometry_storage(&f.storage))
}

fn preferred_geometry_column<'a>(b: &'a Begin<'a>) -> Option<&'a str> {
    if let Some(col) = b.column.filter(|c| is_geometry_column(b, c)) {
        return Some(col);
    }
    if let Some(col) = b.columns.iter().find(|c| is_geometry_column(b, c)) {
        return Some(col.as_str());
    }
    b.column.or_else(|| b.columns.first().map(String::as_str))
}

/// The recognised map format extension carried by `path`, if any.
fn matched_extension(path: &str) -> Option<&'static str> {
    let trimmed = path.trim().trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    MAP_FORMATS
        .iter()
        .map(|(ext, _)| *ext)
        .find(|ext| lower.ends_with(&format!(".{ext}")))
}

/// The map format extension currently selected by `path`, falling back to
/// `"geojson"`.
#[must_use]
pub fn active_extension(path: &str) -> &'static str {
    matched_extension(path).unwrap_or("geojson")
}

/// Rewrite `path` to carry `.{new_ext}`, preserving its folder and stem, or
/// fall back to `exports/<slug(table)>.<new_ext>` when `path` is empty.
#[must_use]
pub fn path_with_extension(path: &str, new_ext: &str, table: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        let slug = crate::generated::slug(table);
        return default_destination(&slug, new_ext, false);
    }
    let lower = trimmed.to_ascii_lowercase();
    for (ext, _) in MAP_FORMATS {
        let suffix = format!(".{ext}");
        if lower.ends_with(&suffix) {
            let stem = &trimmed[..trimmed.len() - suffix.len()];
            return format!("{stem}.{new_ext}");
        }
    }
    format!("{trimmed}.{new_ext}")
}

fn switch_format(draft: &mut Draft, new_ext: &'static str) {
    let table = draft.on.as_deref().unwrap_or("export").to_string();
    let current = draft.value("path").unwrap_or_default().to_string();
    draft.set("path", path_with_extension(&current, new_ext, &table));
    if new_ext == "gdb"
        && draft
            .value("geometry_type")
            .is_none_or(|v| v.trim().is_empty())
    {
        draft.set("geometry_type", "POINT".to_string());
    }
}

fn format_note(ext: &str) -> &'static str {
    match ext {
        "shp" => {
            "Shapefile writes sidecar .shx and .dbf files (and .prj with a CRS), trims column \
             names to 10 characters, and stores timestamps as text."
        }
        "gml" => "GML writes a companion .xsd schema file beside the .gml file.",
        "fgb" => "FlatGeobuf requires a non-null geometry on every row.",
        "kml" => {
            "KML coordinates are longitude and latitude; set CRS when shapes use another \
             coordinate system."
        }
        "gdb" => "FileGDB writes a local .gdb folder and requires a single geometry type.",
        _ => "Local map file written with DuckDB's spatial extension.",
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table.", super::title("write-map")))?;
    let mut draft = Draft::empty("write-map");
    draft.on = Some(table.to_string());
    if let Some(col) = preferred_geometry_column(b) {
        draft.set("geometry", col.to_string());
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut event = FormEvent::None;
    scroll_form(ui, "op-write-map", |ui| {
        let matched = matched_extension(draft.value("path").unwrap_or_default());
        caption(ui, cx, "FORMAT");
        if let Some(next) = choice_row(ui, &MAP_FORMATS, matched.unwrap_or("")) {
            switch_format(draft, next);
            event = FormEvent::Changed;
        }
        let ext = active_extension(draft.value("path").unwrap_or_default());
        let is_gdb = ext == "gdb";
        note(ui, cx, format_note(ext));

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "DESTINATION");
        // Every map format, including `.gdb` geodatabase folders, names an
        // output path ending in its extension (such as `exports/sites.gdb`),
        // so the save panel proposes `<slug>.<ext>` rather than picking a bare
        // directory that cannot name a new `.gdb` bundle.
        let options = DestinationOptions {
            default_ext: ext,
            allow_directory: false,
            allow_remote: false,
            inside_only: false,
        };
        let dest_ev = draft_field(ui, draft, "path", false, options, cx.protocol_dir);
        if dest_ev != FormEvent::None {
            event = dest_ev;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "GEOMETRY COLUMN");
        let mut columns = available_columns(cx);
        let has_geom = columns.iter().any(|col| is_geometry_column(cx.begin, col));
        if !cx.begin.facts.is_empty() && !has_geom {
            note(
                ui,
                cx,
                "No GEOMETRY column was detected on this table; derive one with ST_Point or \
                 ST_GeomFromText before running.",
            );
        }
        if columns.is_empty() {
            if let Some(geom) = text_field(ui, draft, "geometry", GEOMETRY_FIELD, "Column name") {
                draft.set("geometry", geom);
                event = FormEvent::Changed;
            }
        } else {
            if let Some(current) = draft
                .value("geometry")
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                if !columns.iter().any(|c| c.eq_ignore_ascii_case(current)) {
                    columns.push(current.to_string());
                }
            }
            if let Some(picked) = column_single_select(
                ui,
                cx,
                "op-write-map-geometry",
                &columns,
                draft.value("geometry"),
                None,
            ) {
                draft.set("geometry", picked.unwrap_or_default());
                event = FormEvent::Changed;
            }
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "COORDINATE SYSTEM (OPTIONAL)");
        if let Some(crs) = text_field(ui, draft, "crs", CRS_FIELD, "EPSG:4326") {
            draft.set("crs", crs);
            event = FormEvent::Changed;
        }
        note(
            ui,
            cx,
            "Labels the output CRS (such as EPSG:4326) without reprojecting coordinates.",
        );

        ui.add_space(spacing::SPACE_3);
        caption(
            ui,
            cx,
            if is_gdb {
                "GEOMETRY TYPE (REQUIRED FOR .GDB)"
            } else {
                "GEOMETRY TYPE (OPTIONAL)"
            },
        );
        let current_type = draft.value("geometry_type").unwrap_or_default();
        let choices: &[(&'static str, &str)] = if is_gdb {
            &GEOMETRY_TYPES_REQUIRED
        } else {
            &GEOMETRY_TYPES_OPTIONAL
        };
        if let Some(next) = choice_row(ui, choices, current_type) {
            draft.set("geometry_type", next.to_string());
            event = FormEvent::Changed;
        }
    });
    event
}

/// The `write-map` operation in the window.
pub static UI: OperationUi = OperationUi {
    long_name: "write-map",
    verb: "write-map",
    stage: Stage::Publish,
    icon: "map",
    starts: &[Start::DestinationModal {
        default_ext: "geojson",
        allow_directory: false,
        allow_remote: false,
    }],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "map",
        from: By::Nothing,
        with_by: false,
    },
};

/// Slot reader for [`super::OPERATIONS`].
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::{empty_description, test_fact};
    use brightfield_protocol::silver::FinetypeTransforms;

    #[test]
    fn begin_prefers_geometry_column_and_format_switch_rewrites_extension_and_gdb_type() {
        let cols = vec!["name".to_string(), "shape".to_string()];
        let facts = vec![test_fact("name", "VARCHAR"), test_fact("shape", "GEOMETRY")];
        let desc = empty_description("write-map");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: UI.starts[0],
            table: Some("sites"),
            column: Some("name"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins on table");
        assert_eq!(draft.value("geometry"), Some("shape"));
        draft.set("path", "exports/sites.geojson".to_string());

        switch_format(&mut draft, "gpkg");
        assert_eq!(draft.value("path"), Some("exports/sites.gpkg"));
        assert_eq!(draft.value("geometry_type"), None);

        switch_format(&mut draft, "gdb");
        assert_eq!(draft.value("path"), Some("exports/sites.gdb"));
        assert_eq!(draft.value("geometry_type"), Some("POINT"));

        let args: serde_json::Map<String, serde_json::Value> = draft
            .request()
            .args
            .into_iter()
            .map(|(k, v)| (k, serde_json::Value::String(v)))
            .collect();
        let built = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "write-map",
            on: draft.on.as_deref(),
            reads: &serde_json::Map::new(),
            name: "sites_map",
            arguments: &args,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
        })
        .expect("arc accepts gdb write-map request");
        assert!(crate::generated::is_sink_model(&built.model));
        assert!(built.model.contains("DRIVER 'OpenFileGDB'"));
        assert!(built.model.contains("GEOMETRY_TYPE 'POINT'"));
    }
}
