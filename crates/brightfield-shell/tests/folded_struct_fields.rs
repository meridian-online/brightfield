//! End-to-end contract for folded reference STRUCT columns:
//! `silver_sql` packs folded references into one `STRUCT` column named by
//! `fold_column`, the profiler surfaces leaf fields (`category.name`,
//! `category.margin`) inside one scan pass, column explorer filters emit
//! `"category"."name"` predicates, and the chart shelf, generated dashboard,
//! and four-square suggestions bind struct fields via Mosaic's native
//! `{ sql: '"category"."name"', label: "category.name" }` channel syntax.

use std::path::PathBuf;

use brightfield_engine::{
    ColumnProfile, Engine, ProfileOutcome, RebinScale, SemanticType, ValueCheck,
};
use brightfield_ossie::read;
use brightfield_protocol::silver::{silver_sql, FinetypeTransforms};
use brightfield_protocol::write_chart_edit;
use brightfield_shell::dashboard::Dashboard;
use brightfield_shell::explorer_filter::{numeric_range_path, ExplorerFilterState};
use brightfield_shell::four_square::{self, Cell};
use brightfield_shell::one_step::OneStepProtocol;
use brightfield_shell::pipeline::LiveDashboard;
use brightfield_shell::shelf::{Binding, ShelfChannels};
use brightfield_shell::shelf_edit;
use brightfield_spec::analysis::{analyse_spec, ComponentPath};
use brightfield_spec::ast::{AggregateFunc, SpecValue};
use brightfield_spec::layout::PlotAxis;
use brightfield_spec::{parse_spec, Format};
use duckdb::Connection;

const MODEL_YAML: &str = r#"version: 0.2.0.dev0
name: retail
datasets:
- name: products
  source: products.csv
  fields:
  - name: sku
    expression: {sql: x}
  - name: name
    expression: {sql: x}
  - name: category_id
    expression: {sql: x}
  - name: unit_price
    expression: {sql: x}
  custom_extensions:
  - {vendor_name: MERIDIAN, data: '{"role":"entity","decided_by":"dovetail","source_file":"products.csv"}'}
- name: categories
  source: categories.csv
  fields:
  - name: category_id
    expression: {sql: x}
  - name: name
    expression: {sql: x}
  - name: margin
    expression: {sql: x}
  custom_extensions:
  - {vendor_name: MERIDIAN, data: '{"role":"reference","folded_into":"products","fold_column":"category","decided_by":"dovetail","source_file":"categories.csv"}'}
relationships:
- name: products_categories
  from: products
  to: categories
  from_columns: [category_id]
  to_columns: [category_id]
  custom_extensions:
  - vendor_name: MERIDIAN
    data: '{"grade":"likely","evidence":{"value_overlap":1.0,"orphans":0,"child_rows":5,"child_type":"BIGINT","parent_type":"BIGINT","types_agree":true,"name_similarity":1.0},"cardinality":"N:1","verified":"full","decided_by":"dovetail"}'
custom_extensions:
- {vendor_name: MERIDIAN, data: '{"generator":"test"}'}
"#;

/// Materialise the silver `products` table with folded `category` STRUCT column
/// into a Parquet file and return its path.
fn write_folded_products_parquet() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let parquet = dir.path().join("products.parquet");
    let model = read(MODEL_YAML).expect("model parses");
    let sql = silver_sql(&model, "products", &FinetypeTransforms::vendored());
    assert!(sql.contains("struct_pack("), "{sql}");
    assert!(sql.contains("END AS \"category\""), "{sql}");

    let conn = Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(
        "CREATE TABLE raw_products AS SELECT * FROM (VALUES
           ('p.csv', NULL::VARCHAR, 1::BIGINT, 'BEV-1', 'Cold brew', 10::BIGINT, 4.5::DOUBLE),
           ('p.csv', NULL::VARCHAR, 2::BIGINT, 'BEV-2', 'Oat latte', 10::BIGINT, 5.5::DOUBLE),
           ('p.csv', NULL::VARCHAR, 3::BIGINT, 'SNK-1', 'Almond bar', 20::BIGINT, 3.0::DOUBLE),
           ('p.csv', NULL::VARCHAR, 4::BIGINT, 'SNK-2', 'Pretzels',   20::BIGINT, 2.5::DOUBLE),
           ('p.csv', NULL::VARCHAR, 5::BIGINT, 'BAK-1', 'Croissant',  30::BIGINT, 4.0::DOUBLE),
           ('p.csv', NULL::VARCHAR, 6::BIGINT, 'UNK-1', 'Mystery',    99::BIGINT, 1.5::DOUBLE)
         ) t(__source_file, __source_part, __source_row, sku, name, category_id, unit_price);
         CREATE TABLE raw_categories AS SELECT * FROM (VALUES
           ('c.csv', NULL::VARCHAR, 1::BIGINT, 10::BIGINT, 'Beverages', 0.45::DOUBLE),
           ('c.csv', NULL::VARCHAR, 2::BIGINT, 20::BIGINT, 'Snacks',    0.30::DOUBLE),
           ('c.csv', NULL::VARCHAR, 3::BIGINT, 30::BIGINT, 'Bakery',    0.60::DOUBLE)
         ) t(__source_file, __source_part, __source_row, category_id, name, margin);",
    )
    .expect("seed raw tables");
    conn.execute_batch(&sql).expect("build silver products");
    conn.execute_batch(&format!(
        "COPY products TO '{}' (FORMAT PARQUET)",
        parquet.to_string_lossy().replace('\'', "''")
    ))
    .expect("export parquet");
    (dir, parquet)
}

fn load_and_profile(
    parquet: &std::path::Path,
) -> (brightfield_engine::Session, Vec<ColumnProfile>) {
    let spec_text = format!(
        "data:\n  products: {{ file: '{}' }}\nplot:\n  - mark: dot\n    data: {{ from: products }}\n    x: unit_price\n    y: unit_price\n",
        parquet.to_string_lossy().replace('\'', "''")
    );
    let parsed = parse_spec(&spec_text, Format::Yaml).expect("parse");
    let analysis = analyse_spec(&parsed.spec).expect("analyse");
    let loaded = Engine::new()
        .load_spec(parsed.spec, analysis, None)
        .expect("load");
    let (profiles, tally) = loaded.session.profile_sources_counting_scans();
    assert!(
        tally
            .scans()
            .is_some_and(|s| s <= brightfield_engine::profile::SCANS_PER_SOURCE),
        "profiling folded struct table must stay within SCANS_PER_SOURCE: {tally:?}"
    );
    let ProfileOutcome::Profiled { columns, .. } = profiles.into_iter().next().unwrap().outcome
    else {
        panic!("expected profiled outcome");
    };
    (loaded.session, columns)
}

#[test]
fn folded_struct_fields_flow_through_profiler_filter_shelf_save_and_engine() {
    let (_dir, parquet) = write_folded_products_parquet();
    let (session, raw_profiles) = load_and_profile(&parquet);

    // 1. Top-level profiles preserve `category` while attaching leaf profiles.
    let cat = raw_profiles
        .iter()
        .find(|c| c.name == "category")
        .expect("category struct column present");
    assert_eq!(cat.struct_fields.len(), 2);
    let expanded = ColumnProfile::expand_struct_fields(&raw_profiles);
    let cat_name = expanded
        .iter()
        .find(|c| c.name == "category.name")
        .expect("category.name expanded");
    let cat_margin = expanded
        .iter()
        .find(|c| c.name == "category.margin")
        .expect("category.margin expanded");
    assert_eq!(cat_name.struct_path, vec!["category", "name"]);
    assert_eq!(cat_name.non_null, 5);
    assert_eq!(cat_name.nulls, 1);
    assert_eq!(cat_name.distinct, 3);
    assert_eq!(cat_margin.struct_path, vec!["category", "margin"]);
    assert!(cat_margin.moments.is_some());

    // 2. Column Explorer filters over struct fields emit valid DuckDB SQL.
    let mut filter = ExplorerFilterState::default();
    filter.toggle_value_with_path(
        "category.name",
        &cat_name.struct_path,
        Some("Beverages".into()),
    );
    filter.set_range_with_path(
        "category.margin",
        &cat_margin.struct_path,
        numeric_range_path("category.margin", &cat_margin.struct_path, 0.4, 0.5, true),
    );
    let combined = filter.combined_sql(None, None).expect("combined sql");
    assert_eq!(
        combined,
        "\"category\".\"margin\" >= 0.4 AND \"category\".\"margin\" <= 0.5 AND \"category\".\"name\" = 'Beverages'"
    );
    let rebin = session
        .rebin_numeric_path(
            "products",
            "category.margin",
            &cat_margin.struct_path,
            Some(&combined),
            RebinScale::Log,
        )
        .expect("rebin over struct field with struct filter");
    assert_eq!(rebin.included, 2);

    // 3. Shelf edits bind struct fields using Mosaic `{ sql: ..., label: ... }`
    //    and auto-summarise bars with `{ avg: { sql: ... } }`, save cleanly on
    //    one line via `write_chart_edit`, and execute cleanly in the engine.
    let base_yaml = format!(
        "data:\n  products: {{ file: '{}' }}\nplot:\n  - mark: barY\n    data: {{ from: products }}\n    x: sku\n    y: {{ avg: unit_price }}\n",
        parquet.to_string_lossy().replace('\'', "''")
    );
    let mut spec = parse_spec(&base_yaml, Format::Yaml).expect("parse").spec;
    let plot_path = ComponentPath("root".to_string());

    let edits_x = shelf_edit::put_column(
        &mut spec,
        &plot_path,
        PlotAxis::X,
        "category.name",
        &expanded,
    )
    .expect("put category.name on x");
    let edits_y = shelf_edit::put_column(
        &mut spec,
        &plot_path,
        PlotAxis::Y,
        "category.margin",
        &expanded,
    )
    .expect("put category.margin on y");

    let plot = brightfield_spec::edit::plot_at_path(&spec, "root").expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("shelf channels");
    assert_eq!(channels.x, Binding::Column("category.name".to_string()));
    assert_eq!(
        channels.y,
        Binding::Summary {
            func: AggregateFunc::Avg,
            column: Some("category.margin".to_string()),
        }
    );

    // These edits save cleanly through `write_chart_edit` without losing YAML shape.
    let mut saved = base_yaml.clone();
    for edit in edits_x.iter().chain(edits_y.iter()) {
        saved = write_chart_edit(&saved, edit)
            .unwrap_or_else(|e| panic!("write_chart_edit failed for {edit:?}: {e}"));
    }
    assert!(saved.contains(r#"\"category\".\"name\""#), "{saved}");
    assert!(saved.contains(r#"\"category\".\"margin\""#), "{saved}");

    let reparsed = parse_spec(&saved, Format::Yaml).expect("reparsed saved chart");
    assert_eq!(reparsed.spec, spec);
    let mut live =
        LiveDashboard::load_str(&saved, None).expect("saved struct-field bar chart loads cleanly");
    assert!(
        live.diagnostics().diagnostics.is_empty(),
        "unexpected diagnostics on saved bar chart: {:?}",
        live.diagnostics().diagnostics
    );
    let composed = live
        .present()
        .expect("saved struct-field bar chart executes and composes cleanly");
    assert!(
        composed.mark_faults.is_empty(),
        "unexpected mark faults on saved bar chart: {:?}",
        composed.mark_faults
    );
    let grouped_rows: usize = live
        .coordinator()
        .chart_rows(0)
        .expect("grouped bar chart rows")
        .iter()
        .map(|batch| batch.num_rows())
        .sum();
    assert_eq!(
        grouped_rows, 4,
        "bar chart groups products into 3 matched categories + 1 NULL category"
    );

    // 4. Colouring dots by a struct field also writes `{ sql: ... }` and executes.
    let dot_yaml = format!(
        "data:\n  products: {{ file: '{}' }}\nplot:\n  - mark: dot\n    data: {{ from: products }}\n    x: unit_price\n    y: unit_price\n",
        parquet.to_string_lossy().replace('\'', "''")
    );
    let mut dot_spec = parse_spec(&dot_yaml, Format::Yaml).expect("parse dot").spec;
    let colour_edits =
        shelf_edit::put_colour(&mut dot_spec, &plot_path, "category.name", &expanded)
            .expect("put category.name on colour");
    let dot_plot = brightfield_spec::edit::plot_at_path(&dot_spec, "root").expect("dot plot");
    let dot_channels = ShelfChannels::of_plot(dot_plot).expect("dot shelf channels");
    assert_eq!(
        dot_channels.colour,
        Binding::Column("category.name".to_string())
    );
    let mut saved_dot = dot_yaml;
    for edit in &colour_edits {
        saved_dot = write_chart_edit(&saved_dot, edit)
            .unwrap_or_else(|e| panic!("write_chart_edit dot colour {edit:?}: {e}"));
    }
    let mut live_dot = LiveDashboard::load_str(&saved_dot, None)
        .expect("saved dot chart coloured by struct field loads cleanly");
    assert!(
        live_dot.diagnostics().diagnostics.is_empty(),
        "unexpected diagnostics on saved dot chart: {:?}",
        live_dot.diagnostics().diagnostics
    );
    let composed_dot = live_dot
        .present()
        .expect("saved dot chart coloured by struct field executes and composes cleanly");
    assert!(
        composed_dot.mark_faults.is_empty(),
        "unexpected mark faults on saved dot chart: {:?}",
        composed_dot.mark_faults
    );
}

#[test]
fn dashboard_and_four_square_generate_executable_specs_over_folded_struct_fields() {
    let (_dir, parquet) = write_folded_products_parquet();
    let (_session, raw_profiles) = load_and_profile(&parquet);

    let dashboard = Dashboard::of(&parquet, &raw_profiles);
    let tile_columns: Vec<&str> = dashboard.tiles().iter().map(|t| t.column()).collect();
    assert!(
        tile_columns.contains(&"category.name"),
        "dashboard includes category.name tile: {tile_columns:?}"
    );
    assert!(
        tile_columns.contains(&"category.margin"),
        "dashboard includes category.margin tile: {tile_columns:?}"
    );

    // OneStepProtocol::of keeps 1-to-1 tile ordering with dashboard.plot_order()
    // including struct leaf tiles.
    let protocol = OneStepProtocol::of(&parquet, &raw_profiles, &dashboard);
    let expected_order: Vec<&str> = dashboard.plot_order().iter().map(|t| t.column()).collect();
    let actual_order: Vec<&str> = protocol.tiles.iter().map(|f| f.column.as_str()).collect();
    assert_eq!(
        actual_order, expected_order,
        "OneStepProtocol::tiles must align 1-to-1 with dashboard.plot_order()"
    );

    let dash_yaml = dashboard.to_spec();
    assert!(
        dash_yaml.contains(r#"\"category\".\"name\""#),
        "{dash_yaml}"
    );
    assert!(
        dash_yaml.contains(r#"\"category\".\"margin\""#),
        "{dash_yaml}"
    );
    let mut live_dash = LiveDashboard::load_str(&dash_yaml, None)
        .expect("generated dashboard over folded struct fields loads cleanly");
    assert!(
        live_dash.diagnostics().blocking().is_empty(),
        "unexpected blocking diagnostics on generated dashboard: {:?}",
        live_dash.diagnostics().blocking()
    );
    let composed_dash = live_dash
        .present()
        .expect("generated dashboard over folded struct fields executes and composes cleanly");
    assert!(
        composed_dash.mark_faults.is_empty(),
        "unexpected mark faults on generated dashboard: {:?}",
        composed_dash.mark_faults
    );

    // Four-square suggestions also rebind struct fields cleanly and execute every mark.
    let cells = four_square::suggestions(&raw_profiles, "products", &parquet, None);
    let data_header = format!(
        "data:\n  products: {{ file: '{}' }}\n",
        parquet.to_string_lossy().replace('\'', "''")
    );
    let mut executed = 0usize;
    for cell in &cells {
        if let Cell::Chart { spec, .. } | Cell::Dashboard { spec, .. } = cell {
            let full = format!("{data_header}{spec}");
            let mut live = LiveDashboard::load_str(&full, None)
                .unwrap_or_else(|e| panic!("four-square load failed: {e}\n{full}"));
            assert!(
                live.diagnostics().blocking().is_empty(),
                "unexpected blocking diagnostics on four-square cell: {:?}\n{full}",
                live.diagnostics().blocking()
            );
            let composed = live
                .present()
                .unwrap_or_else(|e| panic!("four-square present failed: {e}\n{full}"));
            assert!(
                composed.mark_faults.is_empty(),
                "unexpected mark faults on four-square cell: {:?}\n{full}",
                composed.mark_faults
            );
            executed += 1;
        }
    }
    assert!(executed >= 2, "expected executable four-square cells");
}

/// Struct leaf coordinates produce executable point-map specs in both
/// `Dashboard` and `four_square::suggestions`, exclude struct text fields from
/// `channels:` tooltips and unpickable choropleth offers, and keep shelf
/// projection / `add_layer` edits consistent with struct coordinate channels.
#[test]
fn struct_point_map_and_country_field_behaviour() {
    let dir = tempfile::tempdir().expect("tempdir");
    let parquet = dir.path().join("sites.parquet");
    let conn = Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(&format!(
        "COPY (SELECT * FROM (VALUES \
            ('S1', 12.0::DOUBLE, struct_pack(\"lon\" := 151.209::DOUBLE, \"lat\" := -33.868::DOUBLE, \"city\" := 'Sydney', \"country\" := 'Australia')), \
            ('S2', 18.0::DOUBLE, struct_pack(\"lon\" := 144.963::DOUBLE, \"lat\" := -37.813::DOUBLE, \"city\" := 'Melbourne', \"country\" := 'Australia')), \
            ('S3', 24.0::DOUBLE, struct_pack(\"lon\" := -0.127::DOUBLE,  \"lat\" :=  51.507::DOUBLE, \"city\" := 'London', \"country\" := 'United Kingdom')), \
            ('S4', 30.0::DOUBLE, struct_pack(\"lon\" := -74.006::DOUBLE, \"lat\" :=  40.712::DOUBLE, \"city\" := 'New York', \"country\" := 'United States')) \
         ) t(site_id, score, location)) TO '{}' (FORMAT PARQUET)",
        parquet.to_string_lossy().replace('\'', "''")
    ))
    .expect("write sites parquet");

    let (_session, mut profiles) = load_and_profile(&parquet);
    let labelled = |label: &str| SemanticType::Labelled {
        label: label.to_string(),
        confidence: 0.99,
        check: ValueCheck::Checked {
            checked: 4,
            failed: 0,
        },
    };
    let loc = profiles
        .iter_mut()
        .find(|c| c.name == "location")
        .expect("location struct profile");
    for leaf in &mut loc.struct_fields {
        match leaf.name.as_str() {
            "location.lon" => leaf.semantic = labelled("geography.coordinate.longitude"),
            "location.lat" => leaf.semantic = labelled("geography.coordinate.latitude"),
            "location.city" => leaf.semantic = labelled("geography.location.city"),
            "location.country" => leaf.semantic = labelled("geography.location.country"),
            _ => {}
        }
    }

    // 1. Dashboard point map emits `{ sql: ... }` for both coordinates, skips
    //    struct fields in `channels:`, and presents without errors or mark faults.
    let dashboard = Dashboard::of(&parquet, &profiles);
    let dash_yaml = dashboard.to_spec();
    assert!(
        dash_yaml.contains("projectionType: equirectangular"),
        "expected point-map tile in dashboard:\n{dash_yaml}"
    );
    assert!(dash_yaml.contains("\"location\".\"lon\""), "{dash_yaml}");
    assert!(dash_yaml.contains("\"location\".\"lat\""), "{dash_yaml}");
    assert!(
        !dash_yaml.contains("location.city': 'location.city")
            && !dash_yaml.contains("location.city\": \"location.city"),
        "struct text leaf must not be emitted into channels:\n{dash_yaml}"
    );
    let mut live_dash = LiveDashboard::load_str(&dash_yaml, None)
        .expect("struct point-map dashboard loads cleanly");
    assert!(
        live_dash.diagnostics().blocking().is_empty(),
        "unexpected blocking diagnostics: {:?}",
        live_dash.diagnostics().blocking()
    );
    let composed_dash = live_dash
        .present()
        .expect("struct point-map dashboard presents cleanly");
    assert!(
        composed_dash.mark_faults.is_empty(),
        "unexpected mark faults: {:?}",
        composed_dash.mark_faults
    );

    // 2. Four-square suggestions emit an executable point map and do NOT offer
    //    a choropleth for a struct leaf country column.
    let cells = four_square::suggestions(&profiles, "sites", &parquet, None);
    assert!(
        cells.iter().all(|c| !matches!(c, Cell::Choropleth { .. })),
        "struct leaf country must not produce an unpickable choropleth offer: {cells:?}"
    );
    let countries_line = brightfield_shell::boundaries::bundled_backdrop_copy()
        .map(|p| {
            format!(
                "  countries: {{ file: '{}' }}\n",
                p.to_string_lossy().replace('\'', "''")
            )
        })
        .unwrap_or_default();
    let data_header = format!(
        "data:\n  sites: {{ file: '{}' }}\n{countries_line}",
        parquet.to_string_lossy().replace('\'', "''")
    );
    let mut saw_point_map = false;
    for cell in &cells {
        if let Cell::Chart { kind, spec, .. } = cell {
            if *kind == brightfield_shell::chart_kinds::POINT_MAP {
                saw_point_map = true;
                assert!(spec.contains("\"location\".\"lon\""), "{spec}");
                assert!(spec.contains("\"location\".\"lat\""), "{spec}");
            }
            let full = format!("{data_header}{spec}");
            let mut live = LiveDashboard::load_str(&full, None)
                .unwrap_or_else(|e| panic!("four-square load failed: {e}\n{full}"));
            assert!(
                live.diagnostics().blocking().is_empty(),
                "unexpected blocking diagnostics: {:?}\n{full}",
                live.diagnostics().blocking()
            );
            let composed = live
                .present()
                .unwrap_or_else(|e| panic!("four-square present failed: {e}\n{full}"));
            assert!(
                composed.mark_faults.is_empty(),
                "unexpected mark faults: {:?}\n{full}",
                composed.mark_faults
            );
        }
    }
    assert!(saw_point_map, "expected point-map cell in four-square");

    // 3. Shelf edits detect the struct coordinate pair: replacing x removes
    //    `projectionType`, restoring `location.lon` puts it back, and
    //    `add_layer` on a projected map binds struct coordinates via `{ sql: ... }`.
    let map_yaml = format!(
        "data:\n  sites: {{ file: '{}' }}\nplot:\n  - mark: dot\n    data: {{ from: sites }}\n    x: {{ sql: '\"location\".\"lon\"', label: 'location.lon' }}\n    y: {{ sql: '\"location\".\"lat\"', label: 'location.lat' }}\nprojectionType: equirectangular\n",
        parquet.to_string_lossy().replace('\'', "''")
    );
    let mut map_spec = parse_spec(&map_yaml, Format::Yaml).expect("parse map").spec;
    let plot_path = ComponentPath("root".to_string());

    let (_layer_edits, new_layer_idx) =
        shelf_edit::add_layer(&mut map_spec, &plot_path, "sites", &profiles)
            .expect("add_layer on projected struct map");
    let plot_after_layer = brightfield_spec::edit::plot_at_path(&map_spec, "root").expect("plot");
    let layer_channels =
        ShelfChannels::of_plot_layer(plot_after_layer, new_layer_idx).expect("new layer channels");
    assert_eq!(
        layer_channels.x,
        Binding::Column("location.lon".to_string())
    );
    assert_eq!(
        layer_channels.y,
        Binding::Column("location.lat".to_string())
    );
    let added_mark = plot_after_layer
        .items
        .iter()
        .filter_map(|c| match c {
            brightfield_spec::ast::Component::Mark(m) => Some(m),
            _ => None,
        })
        .nth(1)
        .expect("added mark");
    assert!(
        matches!(
            added_mark.options.get("x"),
            Some(brightfield_spec::ast::ValueOrParamRef::Value(
                SpecValue::Transform(_)
            ))
        ),
        "added layer must bind struct x via Transform, not flat string: {:?}",
        added_mark.options.get("x")
    );

    // Replace x on a single-layer map with `score`: projectionType drops; put
    // `location.lon` back: projectionType returns.
    let mut single_map = parse_spec(&map_yaml, Format::Yaml).expect("parse map").spec;
    shelf_edit::put_column(&mut single_map, &plot_path, PlotAxis::X, "score", &profiles)
        .expect("replace lon with score");
    let plot_non_map = brightfield_spec::edit::plot_at_path(&single_map, "root").expect("plot");
    assert!(
        !plot_non_map.attributes.contains_key("projectionType"),
        "replacing struct lon with score must drop projectionType"
    );

    shelf_edit::put_column(
        &mut single_map,
        &plot_path,
        PlotAxis::X,
        "location.lon",
        &profiles,
    )
    .expect("restore location.lon");
    let plot_restored = brightfield_spec::edit::plot_at_path(&single_map, "root").expect("plot");
    assert_eq!(
        plot_restored.attributes.get("projectionType"),
        Some(&SpecValue::String("equirectangular".to_string())),
        "restoring struct lon must re-add projectionType"
    );
}
