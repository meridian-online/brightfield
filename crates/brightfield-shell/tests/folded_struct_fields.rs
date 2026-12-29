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
        live_dash.diagnostics().diagnostics.is_empty(),
        "unexpected diagnostics on generated dashboard: {:?}",
        live_dash.diagnostics().diagnostics
    );
    let parsed_dash = parse_spec(&dash_yaml, Format::Yaml).expect("parse dash");
    let dash_analysis = analyse_spec(&parsed_dash.spec).expect("analyse dash");
    assert!(
        !dash_analysis.highlight_bindings.is_empty(),
        "generated dashboard with struct-field barX tiles must retain highlight bindings"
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
                live.diagnostics().diagnostics.is_empty(),
                "unexpected diagnostics on four-square cell: {:?}\n{full}",
                live.diagnostics().diagnostics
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

/// Struct-field band channels lift simple bar summaries (`{ count: }`,
/// `{ avg: col }`), honour `select: highlight` for additive summaries while
/// withholding it for non-additive ones, preserve shelf summary recognition
/// across save/reparse, and merge host saved preferences with folded dataset
/// `FieldRecord` metadata in `data_file::settled`.
#[test]
fn struct_bar_highlight_summary_and_settled_preference_merge() {
    let (_dir, parquet) = write_folded_products_parquet();
    let (_session, raw_profiles) = load_and_profile(&parquet);
    let expanded = ColumnProfile::expand_struct_fields(&raw_profiles);
    let pq = parquet.to_string_lossy().replace('\'', "''");

    // 1. Additive bar summaries over a struct band channel (`{ count: }` and
    //    `{ sum: { sql: ... } }`) honour `select: highlight` with zero warnings
    //    and emit `__bf_selected_count` under an active selection.
    for value_yaml in [
        "{ count: }",
        "{ sum: { sql: '\"category\".\"margin\"', label: 'category.margin' } }",
    ] {
        let yaml = format!(
            "params:\n  sel: {{ select: crossfilter }}\ndata:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: barX\n    data: {{ from: products }}\n    x: {value_yaml}\n    y: {{ sql: '\"category\".\"name\"', label: 'category.name' }}\n  - select: toggleY\n    as: $sel\n  - select: highlight\n    by: $sel\n"
        );
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parse additive barX");
        assert!(
            parsed.warnings.is_empty(),
            "unexpected parse warnings for {value_yaml}: {:?}",
            parsed.warnings
        );
        let analysis = analyse_spec(&parsed.spec).expect("analyse additive barX");
        assert!(
            analysis.warnings.is_empty(),
            "unexpected analysis warnings for {value_yaml}: {:?}",
            analysis.warnings
        );
        assert_eq!(
            analysis.highlight_bindings.len(),
            1,
            "additive barX over struct band must bind highlight for {value_yaml}"
        );
        let selections = vec![(
            "sel".to_string(),
            vec![(
                "root/other".to_string(),
                brightfield_sql::ir::Predicate::Expr("unit_price > 3.0".to_string()),
            )],
        )];
        let emitted = brightfield_sql::emit::emit_query(&parsed.spec, 0, None, Some(&selections))
            .expect("emit");
        assert!(
            emitted.sql.contains("__bf_selected_count"),
            "additive barX over struct band must project __bf_selected_count for {value_yaml}: {}",
            emitted.sql
        );
    }

    // Non-additive bar summaries (`{ avg: unit_price }` and `{ avg: { sql: ... } }`)
    // withhold highlight with `HighlightOnNonAdditiveAggregate`.
    for value_yaml in [
        "{ avg: unit_price }",
        "{ avg: { sql: '\"category\".\"margin\"', label: 'category.margin' } }",
    ] {
        let yaml = format!(
            "params:\n  sel: {{ select: crossfilter }}\ndata:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: barY\n    data: {{ from: products }}\n    x: {{ sql: '\"category\".\"name\"', label: 'category.name' }}\n    y: {value_yaml}\n  - select: toggleX\n    as: $sel\n  - select: highlight\n    by: $sel\n"
        );
        let parsed = parse_spec(&yaml, Format::Yaml).expect("parse non-additive barY");
        let analysis = analyse_spec(&parsed.spec).expect("analyse non-additive barY");
        assert!(
            analysis.highlight_bindings.is_empty(),
            "non-additive barY must withhold highlight for {value_yaml}"
        );
        assert!(
            analysis.warnings.iter().any(|w| matches!(
                w,
                brightfield_spec::ParseWarning::HighlightOnNonAdditiveAggregate { .. }
            )),
            "expected HighlightOnNonAdditiveAggregate for {value_yaml}: {:?}",
            analysis.warnings
        );
    }

    // 2. Putting a struct field on `x` beside `y: { avg: unit_price }` keeps
    //    exact AST equality across save/reparse and stays recognised as a
    //    summary on the shelf.
    let bar_yaml = format!(
        "data:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: barY\n    data: {{ from: products }}\n    x: sku\n    y: {{ avg: unit_price }}\n"
    );
    let mut spec = parse_spec(&bar_yaml, Format::Yaml).expect("parse").spec;
    let plot_path = ComponentPath("root".to_string());
    let edits = shelf_edit::put_column(
        &mut spec,
        &plot_path,
        PlotAxis::X,
        "category.name",
        &expanded,
    )
    .expect("put category.name on x");
    let mut saved = bar_yaml;
    for edit in &edits {
        saved = write_chart_edit(&saved, edit).expect("write_chart_edit");
    }
    let reparsed = parse_spec(&saved, Format::Yaml).expect("reparse saved barY");
    assert_eq!(reparsed.spec, spec, "exact AST round-trip:\n{saved}");
    let plot = brightfield_spec::edit::plot_at_path(&reparsed.spec, "root").expect("plot");
    let channels = ShelfChannels::of_plot(plot).expect("shelf channels");
    assert_eq!(channels.x, Binding::Column("category.name".to_string()));
    assert_eq!(
        channels.y,
        Binding::Summary {
            func: AggregateFunc::Avg,
            column: Some("unit_price".to_string()),
        }
    );
    let summary = shelf_edit::axis_summary(plot, 0, PlotAxis::Y).expect("axis_summary");
    assert_eq!(summary.func, Some(AggregateFunc::Avg));
    assert_eq!(summary.column.as_deref(), Some("unit_price"));

    // 3. `data_file::settled` merges host saved display preferences with the
    //    folded dataset's FineType label and `written` metadata.
    let proto_dir = tempfile::tempdir().expect("proto tempdir");
    let proto = proto_dir.path();
    std::fs::write(proto.join("arcform.yaml"), "name: retail\n").expect("arcform.yaml");
    std::fs::write(proto.join("model.ossie.yaml"), MODEL_YAML).expect("model.ossie.yaml");
    let pkg_dir = proto.join("packages").join("retail");
    std::fs::create_dir_all(&pkg_dir).expect("pkg dir");
    let pkg_path = pkg_dir.join("datapackage.json");
    let mut cat_fields = std::collections::BTreeMap::new();
    cat_fields.insert(
        "margin".to_string(),
        brightfield_shell::column_record::FieldRecord {
            label: Some("finance.currency.amount".to_string()),
            nominated: true,
            written: brightfield_shell::column_record::Written {
                currency_symbol: Some("$".to_string()),
                negatives: Some(brightfield_shell::column_record::Negatives::Parentheses),
            },
            prefer: brightfield_shell::column_record::Prefer::default(),
        },
    );
    brightfield_shell::column_record::write_record(
        &pkg_path,
        "categories",
        &brightfield_shell::column_record::SourceRecord {
            fields: cat_fields,
            source: None,
        },
    )
    .expect("write categories package record");
    brightfield_shell::column_record::write_record(
        &pkg_path,
        "products",
        &brightfield_shell::column_record::SourceRecord::default(),
    )
    .expect("write products package record");

    let grid_dir = proto.join(".grid");
    std::fs::create_dir_all(&grid_dir).expect("grid dir");
    let grid_parquet = grid_dir.join("products.parquet");
    std::fs::copy(&parquet, &grid_parquet).expect("copy grid parquet");

    brightfield_shell::data_file::set_preference_record(
        &grid_parquet,
        "category.margin",
        brightfield_shell::column_record::Prefer {
            number_format: Some("$,.2f".to_string()),
            date_format: None,
        },
    )
    .expect("save preference on folded struct field");

    let settled = brightfield_shell::data_file::settled(&grid_parquet);
    assert_eq!(
        settled
            .given_labels
            .get("category.margin")
            .map(String::as_str),
        Some("finance.currency.amount"),
        "settled must keep folded dataset FineType label after saving host preference"
    );
    let rec = settled
        .fields
        .get("category.margin")
        .expect("category.margin field record");
    assert!(rec.nominated);
    assert_eq!(rec.written.currency_symbol.as_deref(), Some("$"));
    assert_eq!(
        rec.written.negatives,
        Some(brightfield_shell::column_record::Negatives::Parentheses)
    );
    assert_eq!(rec.prefer.number_format.as_deref(), Some("$,.2f"));
    let margin_profile = expanded
        .iter()
        .find(|p| p.name == "category.margin")
        .expect("category.margin profile");
    let money_display = brightfield_protocol::display::Display {
        number_format: Some("$,.2f".to_string()),
        money: true,
        ..Default::default()
    };
    let rep = brightfield_shell::representation::representation_of(
        margin_profile,
        Some(&money_display),
        Some(rec),
        false,
    );
    assert_eq!(rep.symbol.as_deref(), Some("$"));
    assert_eq!(rep.tick_format.as_deref(), Some("$,.2f"));

    // 4. Bar-ordering outcomes are offered for a bar summarising a struct leaf
    //    field on `y` (`y: { avg: { sql: '"category"."margin"', ... } }`).
    let struct_bar_yaml = format!(
        "data:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: barY\n    data: {{ from: products }}\n    x: {{ sql: '\"category\".\"name\"', label: 'category.name' }}\n    y: {{ avg: {{ sql: '\"category\".\"margin\"', label: 'category.margin' }} }}\n"
    );
    let struct_bar_spec = parse_spec(&struct_bar_yaml, Format::Yaml)
        .expect("parse struct barY")
        .spec;
    let struct_bar_plot =
        brightfield_spec::edit::plot_at_path(&struct_bar_spec, "root").expect("plot");
    let struct_bar_channels = ShelfChannels::of_plot(struct_bar_plot).expect("channels");
    let taken_steps = std::collections::BTreeSet::new();
    let order_outcomes = brightfield_shell::outcomes::outcomes(
        &brightfield_shell::outcomes::Facts {
            spec: &struct_bar_spec,
            path: &plot_path,
            layer: 0,
            channels: &struct_bar_channels,
            settings: &brightfield_shell::shelf::ChannelSettings::default(),
            table: &raw_profiles,
            protocol_table: None,
            taken_steps: &taken_steps,
            protocol_tables: None,
        },
        brightfield_shell::outcomes::Part::Marks,
    );
    let ids: Vec<&str> = order_outcomes.iter().map(|o| o.id.as_str()).collect();
    assert!(
        ids.contains(&"sort-biggest") && ids.contains(&"sort-smallest"),
        "bar summarising a struct leaf must offer sort-biggest and sort-smallest: {ids:?}"
    );

    // 4b. `unpivot-columns` omits struct numeric leaves so DuckDB UNPIVOT
    //     receives top-level numeric columns.
    let single_measure_profiles: Vec<ColumnProfile> = raw_profiles
        .iter()
        .filter(|p| p.name != "category_id")
        .cloned()
        .collect();
    let single_line_yaml = format!(
        "data:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: lineY\n    data: {{ from: products }}\n    x: sku\n    y: unit_price\n"
    );
    let single_line_spec = parse_spec(&single_line_yaml, Format::Yaml)
        .expect("parse lineY")
        .spec;
    let single_line_plot =
        brightfield_spec::edit::plot_at_path(&single_line_spec, "root").expect("plot");
    let single_line_channels = ShelfChannels::of_plot(single_line_plot).expect("channels");
    let no_unpivot =
        brightfield_shell::outcomes::every_outcome(&brightfield_shell::outcomes::Facts {
            spec: &single_line_spec,
            path: &plot_path,
            layer: 0,
            channels: &single_line_channels,
            settings: &brightfield_shell::shelf::ChannelSettings::default(),
            table: &single_measure_profiles,
            protocol_table: None,
            taken_steps: &taken_steps,
            protocol_tables: None,
        });
    assert!(
        !no_unpivot.iter().any(|o| o.id == "unpivot-columns"),
        "one top-level numeric column + one struct numeric leaf must not offer unpivot-columns"
    );
    let with_unpivot =
        brightfield_shell::outcomes::every_outcome(&brightfield_shell::outcomes::Facts {
            spec: &single_line_spec,
            path: &plot_path,
            layer: 0,
            channels: &single_line_channels,
            settings: &brightfield_shell::shelf::ChannelSettings::default(),
            table: &raw_profiles,
            protocol_table: None,
            taken_steps: &taken_steps,
            protocol_tables: None,
        });
    let unpivot = with_unpivot
        .iter()
        .find(|o| o.id == "unpivot-columns")
        .expect("two top-level numeric columns offer unpivot-columns");
    if let Some(brightfield_shell::outcomes::Change::WithStep { step, .. }) = unpivot.change() {
        let cols_arg = step
            .args
            .iter()
            .find(|(k, _)| k == "columns")
            .expect("columns arg")
            .1
            .to_string();
        assert!(
            !cols_arg.contains("category.margin"),
            "unpivot-table must omit struct leaf fields: {cols_arg}"
        );
    } else {
        panic!("expected WithStep for unpivot-columns");
    }

    // 4c. `top-five-other` on a struct band field with > 5 distinct values
    //     emits `"category"."name"` and `avg("category"."margin")`, updates
    //     matching `fill`, and executes cleanly in DuckDB.
    let mut wide_profiles = raw_profiles.clone();
    for col in &mut wide_profiles {
        for leaf in &mut col.struct_fields {
            if leaf.name == "category.name" {
                leaf.distinct = 8;
            }
        }
    }
    let coloured_bar_yaml = format!(
        "data:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: barY\n    data: {{ from: products }}\n    x: {{ sql: '\"category\".\"name\"', label: 'category.name' }}\n    y: {{ avg: {{ sql: '\"category\".\"margin\"', label: 'category.margin' }} }}\n    fill: {{ sql: '\"category\".\"name\"', label: 'category.name' }}\n"
    );
    let coloured_bar_spec = parse_spec(&coloured_bar_yaml, Format::Yaml)
        .expect("parse coloured struct barY")
        .spec;
    let coloured_bar_plot =
        brightfield_spec::edit::plot_at_path(&coloured_bar_spec, "root").expect("plot");
    let coloured_bar_channels = ShelfChannels::of_plot(coloured_bar_plot).expect("channels");
    let top_five_outcomes =
        brightfield_shell::outcomes::every_outcome(&brightfield_shell::outcomes::Facts {
            spec: &coloured_bar_spec,
            path: &plot_path,
            layer: 0,
            channels: &coloured_bar_channels,
            settings: &brightfield_shell::shelf::ChannelSettings::default(),
            table: &wide_profiles,
            protocol_table: None,
            taken_steps: &taken_steps,
            protocol_tables: None,
        });
    let top_five = top_five_outcomes
        .iter()
        .find(|o| o.id == "top-five-other")
        .expect("bar over struct leaf with > 5 distinct values offers top-five-other");
    let Some(brightfield_shell::outcomes::Change::WithStep { step, edits }) = top_five.change()
    else {
        panic!("expected WithStep for top-five-other");
    };
    let expr = step
        .args
        .iter()
        .find(|(k, _)| k == "expression")
        .and_then(|(_, v)| v.as_str())
        .expect("derive-column expression");
    assert!(
        expr.contains("\"category\".\"name\"") && expr.contains("avg(\"category\".\"margin\")"),
        "top-five-other SQL must quote struct path and struct rank expression: {expr}"
    );
    assert!(
        edits.iter().any(|e| matches!(
            e,
            brightfield_spec::edit::ChartEdit::SetChannel { channel, .. } if channel == "fill"
        )),
        "top-five-other must update matching struct fill channel: {edits:?}"
    );
    let conn = Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(&format!(
        "CREATE VIEW products AS SELECT * FROM read_parquet('{pq}'); SELECT {expr} FROM products;"
    ))
    .expect("top-five-other derive-column expression executes cleanly in DuckDB");

    // 5. `text` mark summarising a struct field on `y` with a summarised
    //    top-level label (`text: { avg: unit_price }`): clearing `y`'s summary
    //    unwraps `text` to `unit_price`, and changing `x` preserves `text`.
    let text_yaml = format!(
        "data:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: text\n    data: {{ from: products }}\n    x: sku\n    y: {{ avg: {{ sql: '\"category\".\"margin\"', label: 'category.margin' }} }}\n    text: {{ avg: unit_price }}\n"
    );
    let mut cleared = parse_spec(&text_yaml, Format::Yaml)
        .expect("parse text")
        .spec;
    shelf_edit::put_summary(
        &mut cleared,
        &plot_path,
        0,
        PlotAxis::Y,
        None,
        &shelf_edit::RuleWritten::default(),
        &expanded,
    )
    .expect("clear y summary on text mark");
    let cleared_plot = brightfield_spec::edit::plot_at_path(&cleared, "root").expect("plot");
    let cleared_mark = cleared_plot
        .items
        .iter()
        .find_map(|c| match c {
            brightfield_spec::ast::Component::Mark(m) => Some(m),
            _ => None,
        })
        .expect("text mark");
    assert_eq!(
        cleared_mark.options.get("text"),
        Some(&brightfield_spec::ast::ValueOrParamRef::Value(
            SpecValue::String("unit_price".to_string())
        )),
        "clearing y summary must unwrap unlifted aggregate label to plain column"
    );

    let mut regrouped = parse_spec(&text_yaml, Format::Yaml)
        .expect("parse text")
        .spec;
    shelf_edit::put_column(
        &mut regrouped,
        &plot_path,
        PlotAxis::X,
        "category.name",
        &expanded,
    )
    .expect("put category.name on x of text mark");
    let regrouped_plot = brightfield_spec::edit::plot_at_path(&regrouped, "root").expect("plot");
    let regrouped_mark = regrouped_plot
        .items
        .iter()
        .find_map(|c| match c {
            brightfield_spec::ast::Component::Mark(m) => Some(m),
            _ => None,
        })
        .expect("text mark");
    let text_agg = match regrouped_mark.options.get("text") {
        Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Aggregate {
            func,
            column,
        })) => Some((*func, column.clone())),
        Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Transform(c))) => {
            c.as_simple_aggregate()
        }
        _ => None,
    };
    assert_eq!(
        text_agg,
        Some((AggregateFunc::Avg, Some("unit_price".to_string()))),
        "changing x on a summarised text mark must preserve the summarised unit_price label"
    );

    // 6. Custom `label:` on a struct channel (`label: 'Margin'` or
    //    `label: 'name'` colliding with top-level `products.name`) keeps the
    //    parsed struct path as column identity rather than degrading to `label:`.
    let custom_label_yaml = format!(
        "data:\n  products: {{ file: '{pq}' }}\nplot:\n  - mark: barY\n    data: {{ from: products }}\n    x: {{ sql: '\"category\".\"name\"', label: 'name' }}\n    y: {{ sql: '\"category\".\"margin\"', label: 'Margin' }}\n"
    );
    let mut custom_spec = parse_spec(&custom_label_yaml, Format::Yaml)
        .expect("parse custom label")
        .spec;
    let avg_edits = shelf_edit::put_summary(
        &mut custom_spec,
        &plot_path,
        0,
        PlotAxis::Y,
        Some(AggregateFunc::Avg),
        &shelf_edit::RuleWritten::default(),
        &expanded,
    )
    .expect("summarise custom-labelled struct field");
    assert!(!avg_edits.is_empty());
    let custom_plot = brightfield_spec::edit::plot_at_path(&custom_spec, "root").expect("plot");
    let custom_mark = custom_plot
        .items
        .iter()
        .find_map(|c| match c {
            brightfield_spec::ast::Component::Mark(m) => Some(m),
            _ => None,
        })
        .expect("bar mark");
    let Some(brightfield_spec::ast::ValueOrParamRef::Value(SpecValue::Transform(y_computed))) =
        custom_mark.options.get("y")
    else {
        panic!(
            "expected Transform on y: {:?}",
            custom_mark.options.get("y")
        );
    };
    assert_eq!(
        y_computed.as_aggregate_struct_field(),
        Some((
            AggregateFunc::Avg,
            vec!["category".to_string(), "margin".to_string()],
            "Margin".to_string()
        )),
        "choosing Average on custom-labelled struct channel must preserve struct path and label"
    );
    // Putting the real top-level `name` on x must NOT be treated as a no-op
    // when x holds `"category"."name"` with `label: 'name'`.
    let x_edits =
        shelf_edit::put_column(&mut custom_spec, &plot_path, PlotAxis::X, "name", &expanded)
            .expect("put top-level name on x");
    assert!(
        !x_edits.is_empty(),
        "putting top-level `name` onto `\"category\".\"name\"` (label: name) must emit an edit"
    );
}

/// Opening a table with a folded `STRUCT` column in a real `MeridianApp`:
/// - omits the parent `STRUCT` column (`category`) from the held-table shelf
///   column list while offering its leaf fields (`category.name`,
///   `category.margin`),
/// - persists a kept `FormatPreferenceOffer` for a struct leaf field and
///   updates its `ColumnFacts` representation, and
/// - keeps shelf-band `ColumnMarkIndex` and colour auto-pivot moments working
///   over struct leaf fields.
#[test]
fn app_shelf_picker_format_preference_and_band_over_folded_struct_fields() {
    use brightfield_shell::app::CHART;
    use brightfield_shell::column_format::FormatKind;
    use brightfield_shell::data_file::{self, OpenOptions};
    use brightfield_shell::design::Mode;
    use brightfield_shell::shelf::{FormatPreferenceOffer, FORMAT_ROW};
    use brightfield_shell::startup::default_layout;
    use brightfield_shell::window::{Boot, MeridianApp};
    use brightfield_workbench::PaneKey;

    use crate::support::harness::key_down as key_event;

    let (dir, parquet) = write_folded_products_parquet();
    let boot = Boot::data_file_with(
        &parquet.to_string_lossy(),
        &OpenOptions {
            type_source: None,
            ..OpenOptions::default()
        },
    )
    .expect("folded parquet opens");
    let mut app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    app.set_history(Some(brightfield_protocol::HistoryStore::At(
        dir.path().join("history"),
    )));
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let time = std::cell::Cell::new(0.0_f64);
    let run = |app: &mut MeridianApp, events: Vec<egui::Event>| {
        let now = time.get() + 0.5;
        time.set(now);
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(now),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(raw, |ui| app.draw(ui));
    };

    for _ in 0..3 {
        run(&mut app, Vec::new());
    }
    if app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        app.open_queue().ask_verb("show-chart");
        for _ in 0..3 {
            run(&mut app, Vec::new());
        }
    }
    assert!(app.focus_pane(PaneKey::new(CHART)));
    for _ in 0..2 {
        run(&mut app, Vec::new());
    }

    // 1. Open shelf X column list (`e`, `x`): struct leaves appear and parent
    //    `category` STRUCT column is omitted.
    for (key, letter) in [(egui::Key::E, "e"), (egui::Key::X, "x")] {
        run(
            &mut app,
            vec![key_event(key), egui::Event::Text(letter.to_string())],
        );
        run(&mut app, Vec::new());
    }
    let displayed: Vec<String> = app
        .protocol_model()
        .column_list()
        .expect("column list open")
        .display()
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert!(
        displayed.iter().any(|c| c == "category.name"),
        "picker must offer category.name: {displayed:?}"
    );
    assert!(
        displayed.iter().any(|c| c == "category.margin"),
        "picker must offer category.margin: {displayed:?}"
    );
    assert!(
        !displayed.iter().any(|c| c == "category"),
        "picker must omit expanded parent STRUCT column: {displayed:?}"
    );

    // 2. Move cursor to `category.margin`, press Enter to bind X to it, reopen
    //    X settings (`e`, `x`, `Tab`), step format to `short` (`~s`), and click
    //    the preference offer.
    let mut steps = 0usize;
    while app.protocol_model().column_list().and_then(|l| l.cursor()) != Some("category.margin") {
        assert!(steps < 20, "failed to reach category.margin: {displayed:?}");
        run(
            &mut app,
            vec![key_event(egui::Key::J), egui::Event::Text("j".to_string())],
        );
        run(&mut app, Vec::new());
        steps += 1;
    }
    run(&mut app, vec![key_event(egui::Key::Enter)]);
    run(&mut app, Vec::new());

    for (key, letter) in [
        (egui::Key::E, "e"),
        (egui::Key::X, "x"),
        (egui::Key::Tab, ""),
    ] {
        let mut ev = vec![key_event(key)];
        if !letter.is_empty() {
            ev.push(egui::Event::Text(letter.to_string()));
        }
        run(&mut app, ev);
        run(&mut app, Vec::new());
    }
    let mut row_steps = 0usize;
    while app
        .protocol_model()
        .column_list()
        .and_then(|l| l.setting_cursor().map(|r| r.name))
        != Some(FORMAT_ROW)
    {
        assert!(row_steps < 20, "failed to reach format row");
        run(
            &mut app,
            vec![key_event(egui::Key::J), egui::Event::Text("j".to_string())],
        );
        run(&mut app, Vec::new());
        row_steps += 1;
    }
    // Step auto -> number -> short (`~s`).
    for _ in 0..2 {
        run(
            &mut app,
            vec![key_event(egui::Key::L), egui::Event::Text("l".to_string())],
        );
        run(&mut app, Vec::new());
    }
    let row = app
        .protocol_model()
        .column_list()
        .expect("list open")
        .setting_cursor()
        .expect("format row")
        .clone();
    assert_eq!(
        row.format.and_then(|f| f.prefer_offer),
        Some(FormatPreferenceOffer {
            column: "category.margin".to_string(),
            kind: FormatKind::Number,
            specifier: "~s".to_string(),
        })
    );
    let offer_rect = app
        .shelf_card_drawn()
        .expect("card drawn")
        .list
        .settings
        .iter()
        .find(|r| r.name == FORMAT_ROW)
        .and_then(|r| r.prefer_rect)
        .expect("format preference offer rect");
    let at = offer_rect.center();
    run(
        &mut app,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    run(&mut app, Vec::new());

    assert_eq!(
        data_file::preference_of(&parquet, "category.margin")
            .number_format
            .as_deref(),
        Some("~s"),
        "accepting FormatPreferenceOffer for struct leaf must persist preference"
    );
    assert_eq!(
        app.chart_doc()
            .column_facts()
            .get("category.margin")
            .and_then(|f| f.representation.cell_format.as_deref()),
        Some("~s"),
        "accepting FormatPreferenceOffer for struct leaf must update column representation"
    );
}
