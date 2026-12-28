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

const SEEDED_GDB_GEOMETRY_TYPE: &str = "seeded-gdb-geometry-type";

fn clear_seeded_gdb_type_if_left_gdb(draft: &mut Draft) -> bool {
    if draft.form_mode == Some(SEEDED_GDB_GEOMETRY_TYPE)
        && matched_extension(draft.value("path").unwrap_or_default())
            .is_some_and(|ext| ext != "gdb")
    {
        draft.set("geometry_type", String::new());
        draft.form_mode = None;
        return true;
    }
    false
}

fn switch_format(draft: &mut Draft, new_ext: &'static str) {
    let table = draft.on.as_deref().unwrap_or("export").to_string();
    let current = draft.value("path").unwrap_or_default().to_string();
    draft.set("path", path_with_extension(&current, new_ext, &table));
    if new_ext == "gdb" {
        if draft
            .value("geometry_type")
            .is_none_or(|v| v.trim().is_empty())
        {
            draft.set("geometry_type", "POINT".to_string());
            draft.form_mode = Some(SEEDED_GDB_GEOMETRY_TYPE);
        }
    } else {
        clear_seeded_gdb_type_if_left_gdb(draft);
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
        if clear_seeded_gdb_type_if_left_gdb(draft) && event == FormEvent::None {
            event = FormEvent::Changed;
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
            draft.form_mode = None;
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
            connection: None,
        })
        .expect("arc accepts gdb write-map request");
        assert!(crate::generated::is_sink_model(&built.model));
        assert!(built.model.contains("DRIVER 'OpenFileGDB'"));
        assert!(built.model.contains("GEOMETRY_TYPE 'POINT'"));

        // Switching away from FileGDB clears the auto-seeded POINT type so
        // non-point datasets do not inherit a stale POINT layer constraint.
        switch_format(&mut draft, "gpkg");
        assert_eq!(draft.value("path"), Some("exports/sites.gpkg"));
        assert!(
            draft
                .request()
                .args
                .iter()
                .all(|(k, _)| k != "geometry_type"),
            "seeded geometry_type must clear when leaving .gdb: {:?}",
            draft.request().args
        );

        // An explicitly picked geometry type survives switching away from .gdb.
        switch_format(&mut draft, "gdb");
        assert_eq!(draft.value("geometry_type"), Some("POINT"));
        draft.set("geometry_type", "POLYGON".to_string());
        draft.form_mode = None;
        switch_format(&mut draft, "gpkg");
        assert_eq!(draft.value("geometry_type"), Some("POLYGON"));

        // Editing the path directly to a non-.gdb extension (for example via
        // the destination field or Browse) also clears a seeded POINT type,
        // while a half-typed `.gd` path keeps it until a recognised format
        // is reached.
        let mut path_draft = Draft::empty("write-map");
        path_draft.on = Some("sites".to_string());
        path_draft.set("path", "exports/sites.geojson".to_string());
        switch_format(&mut path_draft, "gdb");
        assert_eq!(path_draft.value("geometry_type"), Some("POINT"));
        path_draft.set("path", "exports/sites.gd".to_string());
        assert!(!clear_seeded_gdb_type_if_left_gdb(&mut path_draft));
        assert_eq!(path_draft.value("geometry_type"), Some("POINT"));
        path_draft.set("path", "exports/sites.gpkg".to_string());
        assert!(clear_seeded_gdb_type_if_left_gdb(&mut path_draft));
        assert!(path_draft
            .request()
            .args
            .iter()
            .all(|(k, _)| k != "geometry_type"));
    }

    fn collect_drawn_text(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            egui::Shape::Vec(list) => {
                for s in list {
                    collect_drawn_text(s, out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn geometry_picker_handles_empty_schema_preview_fallback_and_unknown_column() {
        use crate::data_grid::{GridColumn, GridPage};
        use crate::design::Mode;
        use crate::operation::StepRequest;
        use crate::operation_ui::draft::DraftModel;
        use crate::operation_ui::reads::DraftAnswer;

        let desc = crate::operation_ui::form::empty_description("write-map");
        let quote = |s: &str| s.to_string();
        let transforms = crate::operation_ui::transforms();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 1200.0));

        let begin_empty = Begin {
            start: Start::DestinationModal {
                default_ext: "geojson",
                allow_directory: false,
                allow_remote: false,
            },
            table: Some("sites"),
            column: None,
            columns: &[],
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms,
            quote: &quote,
        };

        // 1. Empty schema and no preview answer -> GEOMETRY_FIELD renders and edits `geometry`.
        let cx_none = FormCx {
            begin: &begin_empty,
            answer: None,
            other_tables: &[],
            protocol_dir: None,
            mode: Mode::Light,
        };
        let mut draft = Draft::empty("write-map");
        draft.on = Some("sites".to_string());
        draft.set("path", "exports/sites.geojson".to_string());
        draft.set("geometry", "saved_geom".to_string());

        let ctx = egui::Context::default();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    form(&mut draft, ui, &cx_none);
                });
            },
        );
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect_drawn_text(&clipped.shape, &mut texts);
        }
        assert!(texts.iter().any(|t| t == "saved_geom"), "{texts:?}");

        ctx.memory_mut(|m| m.request_focus(egui::Id::new(GEOMETRY_FIELD)));
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Text("_2".to_string())],
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    form(&mut draft, ui, &cx_none);
                });
            },
        );
        assert!(
            draft.value("geometry").is_some_and(|v| v.contains("_2")),
            "GEOMETRY_FIELD must edit geometry: {:?}",
            draft.value("geometry")
        );

        // 2. Empty `begin.columns` with preview answer populates `column_single_select`.
        let preview_answer = DraftAnswer {
            request: StepRequest {
                long_name: "write-map".to_string(),
                on: Some("sites".to_string()),
                reads: Vec::new(),
                args: Vec::new(),
            },
            name: "sites_map".to_string(),
            model: DraftModel {
                model: String::new(),
                notes: Vec::new(),
                extensions: Vec::new(),
                preview_sql: None,
                outputs: Vec::new(),
            },
            page: GridPage {
                window: 0..0,
                columns: vec![
                    GridColumn {
                        name: "id".to_string(),
                        numeric: false,
                        unit: None,
                        storage: None,
                    },
                    GridColumn {
                        name: "shape".to_string(),
                        numeric: false,
                        unit: None,
                        storage: None,
                    },
                ],
                rows: Vec::new(),
            },
            rows: 0,
            rows_in: 0,
            missing: Vec::new(),
            unread: None,
            join_profile: None,
            join_subgrid: None,
        };
        let cx_preview = FormCx {
            begin: &begin_empty,
            answer: Some(&preview_answer),
            other_tables: &[],
            protocol_dir: None,
            mode: Mode::Light,
        };
        draft.set("geometry", "saved_geom".to_string());
        let out_preview = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    form(&mut draft, ui, &cx_preview);
                });
            },
        );
        let mut texts_preview = Vec::new();
        for clipped in &out_preview.shapes {
            collect_drawn_text(&clipped.shape, &mut texts_preview);
        }
        assert!(
            texts_preview.iter().any(|t| t == "id")
                && texts_preview.iter().any(|t| t == "shape")
                && texts_preview.iter().any(|t| t == "saved_geom"),
            "preview columns must populate geometry picker while keeping saved column: {texts_preview:?}"
        );

        // 3. Populated schema preserves an unknown saved geometry column.
        let cols = vec!["id".to_string(), "geom".to_string()];
        let begin_cols = Begin {
            columns: &cols,
            ..begin_empty
        };
        let cx_cols = FormCx {
            begin: &begin_cols,
            answer: None,
            other_tables: &[],
            protocol_dir: None,
            mode: Mode::Light,
        };
        draft.set("geometry", "legacy_shape".to_string());
        let out_unknown = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    form(&mut draft, ui, &cx_cols);
                });
            },
        );
        let mut texts_unknown = Vec::new();
        for clipped in &out_unknown.shapes {
            collect_drawn_text(&clipped.shape, &mut texts_unknown);
        }
        assert!(
            texts_unknown.iter().any(|t| t == "id")
                && texts_unknown.iter().any(|t| t == "geom")
                && texts_unknown.iter().any(|t| t == "legacy_shape"),
            "populated schema picker must show schema columns alongside unknown saved geometry column: {texts_unknown:?}"
        );

        // 4. Editing the path to `.gpkg` while `form` runs clears a seeded
        // FileGDB `POINT` geometry_type and reports `FormEvent::Changed`.
        let mut gdb_draft = Draft::empty("write-map");
        gdb_draft.on = Some("sites".to_string());
        gdb_draft.set("path", "exports/sites.geojson".to_string());
        switch_format(&mut gdb_draft, "gdb");
        assert_eq!(gdb_draft.value("geometry_type"), Some("POINT"));
        gdb_draft.set("path", "exports/sites.gpkg".to_string());
        let mut form_ev = FormEvent::None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    form_ev = form(&mut gdb_draft, ui, &cx_cols);
                });
            },
        );
        assert_eq!(form_ev, FormEvent::Changed);
        assert!(
            gdb_draft
                .request()
                .args
                .iter()
                .all(|(k, _)| k != "geometry_type"),
            "form must clear seeded FileGDB geometry_type once path leaves .gdb: {:?}",
            gdb_draft.request().args
        );
    }
}
