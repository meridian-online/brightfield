//! **One column mark across all five surfaces**: draws the same table's
//! columns in the grid header band, the Column Explorer (closed row, open card
//! header, and filter bar), the chart shelf (shelf band chips and column list
//! rows), SQL surfaces (step SQL editor tokens + chip strip and statement card),
//! and the grid's filter line (`where` and `order by`), asserting identical
//! `(kind, glyph, glyph_colour, text_colour)` across every surface in both
//! Light and Dark themes.
//!
//! Covers the six required cases plus unlabelled `UUID` and `ENUM` storage:
//! 1. a place (`geography.location.city`),
//! 2. a date (`datetime.date.iso`),
//! 3. a number (`DOUBLE`),
//! 4. words (`VARCHAR`),
//! 5. a column whose FineType label is unusable (`SemanticType::Unusable`),
//! 6. an unlabelled latitude and longitude coordinate pair (`coordinate_pair`).

use brightfield_engine::{lex_sql, ColumnProfile, SemanticType, ValueCheck};
use brightfield_shell::app::ChartDoc;
use brightfield_shell::column_explorer::{
    draw_column_explorer, explorer_columns, ColumnExplorerState, ExplorerFilter, ExplorerInput,
    RebinState,
};
use brightfield_shell::column_header::{
    column_header_frame, draw_column_band, ColumnBandFacts, GridDensity,
};
use brightfield_shell::column_mark::{ColumnMarkDrawn, ColumnMarkIndex};
use brightfield_shell::design::Mode;
use brightfield_shell::editor::Access;
use brightfield_shell::explorer_filter::ExplorerFilterState;
use brightfield_shell::grid_foot::{foot_band, FootBandInput, FootState, FOOT_BAND_HEIGHT};
use brightfield_shell::one_step::facts_of_column;
use brightfield_shell::shelf::{
    Binding, ColumnList, ColumnListRequest, ListColumn, ShelfBand, ShelfChannels,
};
use brightfield_shell::step_editor::{
    draw_step_sql_editor, sql_layout_job_with_marks, StepEditorInput, StepEditorState,
};
use brightfield_shell::typed_card::StatementCard;
use brightfield_shell::typed_sql::TypedReads;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::chrome;
use meridian_design::semantic::ColumnKind;

#[derive(Clone, Debug, PartialEq, Eq)]
struct MarkSignature {
    kind: Option<ColumnKind>,
    glyph: &'static str,
    glyph_colour: egui::Color32,
    text_colour: egui::Color32,
}

impl MarkSignature {
    fn of(drawn: &ColumnMarkDrawn) -> Self {
        Self {
            kind: drawn.kind,
            glyph: drawn.glyph,
            glyph_colour: drawn.glyph_colour,
            text_colour: drawn.text_colour,
        }
    }
}

fn stub_profile(name: &str, type_name: &str, semantic: SemanticType) -> ColumnProfile {
    ColumnProfile {
        name: name.to_owned(),
        type_name: type_name.to_owned(),
        non_null: 100,
        nulls: 0,
        distinct: 12,
        distinct_approximate: false,
        min: None,
        max: None,
        semantic,
        top: None,
        moments: None,
        temporal: None,
        top_values: Vec::new(),
        example: None,
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    }
}

fn six_case_table() -> (Vec<ColumnProfile>, ColumnBandFacts, ColumnMarkIndex) {
    let mut profiles = vec![
        // 1. Place (FineType geography label)
        stub_profile(
            "city",
            "VARCHAR",
            SemanticType::Labelled {
                label: "geography.location.city".to_owned(),
                confidence: 0.99,
                check: ValueCheck::NoConstraint,
            },
        ),
        // 2. Date (FineType datetime label over VARCHAR)
        stub_profile(
            "recorded_on",
            "VARCHAR",
            SemanticType::Labelled {
                label: "datetime.date.iso".to_owned(),
                confidence: 0.99,
                check: ValueCheck::NoConstraint,
            },
        ),
        // 3. Number (unlabelled DOUBLE)
        stub_profile("magnitude", "DOUBLE", SemanticType::Unlabelled),
        // 4. Words (unlabelled VARCHAR)
        stub_profile("status_note", "VARCHAR", SemanticType::Unlabelled),
        // 5. Unusable label (rejected geography label must fall back to storage: Words)
        stub_profile(
            "bad_city",
            "VARCHAR",
            SemanticType::Unusable {
                label: "geography.location.city".to_owned(),
                confidence: 0.42,
                checked: 100,
                failed: 95,
                first_failure: Some("not a city".to_owned()),
            },
        ),
        // 6. Unlabelled latitude and longitude pair (detected by coordinate_pair)
        stub_profile("latitude", "DOUBLE", SemanticType::Unlabelled),
        stub_profile("longitude", "DOUBLE", SemanticType::Unlabelled),
        // Bonus: unlabelled UUID and ENUM storage draw letter-case (`Words`)
        stub_profile("record_id", "UUID", SemanticType::Unlabelled),
        stub_profile("severity", "ENUM('low', 'high')", SemanticType::Unlabelled),
    ];

    // Give numeric columns realistic bounds so coordinate_pair recognises lat/lon.
    for (name, min, max) in [
        ("magnitude", "1.0", "9.0"),
        ("latitude", "-35.0", "-32.0"),
        ("longitude", "150.0", "152.0"),
    ] {
        if let Some(p) = profiles.iter_mut().find(|p| p.name == name) {
            p.min = Some(min.to_owned());
            p.max = Some(max.to_owned());
        }
    }

    // Build `ColumnMarkIndex` from the raw profiles alone so unlabelled
    // latitude/longitude resolution goes through `dashboard::coordinate_pair`.
    let mark_index = ColumnMarkIndex::from_profiles(&profiles, None, None);
    assert_eq!(
        mark_index.get("latitude").expect("latitude").kind,
        Some(ColumnKind::Place),
        "unlabelled latitude must be recognised via coordinate_pair"
    );
    assert_eq!(
        mark_index.get("longitude").expect("longitude").kind,
        Some(ColumnKind::Place),
        "unlabelled longitude must be recognised via coordinate_pair"
    );

    let facts_vec: Vec<_> = profiles
        .iter()
        .map(|profile| {
            let mut f = facts_of_column(profile);
            if matches!(profile.name.as_str(), "latitude" | "longitude") {
                f.coordinate = true;
            }
            f
        })
        .collect();
    let band_facts = ColumnBandFacts::new(&facts_vec);
    (profiles, band_facts, mark_index)
}

#[test]
fn same_column_draws_same_kind_colour_and_glyph_in_all_five_places() {
    let (profiles, band_facts, mark_index) = six_case_table();

    let expected: [(&str, Option<ColumnKind>, &str); 9] = [
        ("city", Some(ColumnKind::Place), "map-pin"),
        ("recorded_on", Some(ColumnKind::DateTime), "calendar"),
        ("magnitude", Some(ColumnKind::Number), "hash"),
        ("status_note", Some(ColumnKind::Words), "letter-case"),
        ("bad_city", Some(ColumnKind::Words), "letter-case"),
        ("latitude", Some(ColumnKind::Place), "current-location"),
        ("longitude", Some(ColumnKind::Place), "current-location"),
        ("record_id", Some(ColumnKind::Words), "letter-case"),
        ("severity", Some(ColumnKind::Words), "letter-case"),
    ];

    for mode in [Mode::Light, Mode::Dark] {
        let ctx = egui::Context::default();
        brightfield_shell::apply_theme_without_unaligned_marker(&ctx, mode);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 2600.0));

        // 1. Grid header band (`draw_column_band`)
        let mut grid_marks = Vec::new();
        let frame_style = column_header_frame(GridDensity::Compact, mode);
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                for (idx, fact) in band_facts.columns().enumerate() {
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(idx as f32 * 140.0, 0.0),
                        egui::vec2(140.0, frame_style.extent()),
                    );
                    let drawn = draw_column_band(ui.painter(), cell, idx, fact, idx, &frame_style);
                    grid_marks.push(drawn.mark);
                }
            },
        );

        // 2. Column Explorer (closed row, open card header, and filter bar chips)
        let explorer_cols = explorer_columns(&profiles, &ColumnBandFacts::default(), None);
        let mut explorer_state = ColumnExplorerState::default();
        let no_rebins = |_: &str, _| RebinState::None;
        let mut closed_explorer = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 1200.0));
                let input = ExplorerInput {
                    columns: &explorer_cols,
                    mode,
                    rebin_of: &no_rebins,
                    filter: ExplorerFilter::default(),
                    takes_keys: false,
                    reference_joins: None,
                };
                closed_explorer = Some(draw_column_explorer(ui, area, &input, &mut explorer_state));
            },
        );
        let closed_explorer = closed_explorer.expect("closed explorer drawn");

        for col in &explorer_cols {
            explorer_state.open.insert(col.name().to_owned());
        }
        let mut open_explorer = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 2400.0));
                let input = ExplorerInput {
                    columns: &explorer_cols,
                    mode,
                    rebin_of: &no_rebins,
                    filter: ExplorerFilter::default(),
                    takes_keys: false,
                    reference_joins: None,
                };
                open_explorer = Some(draw_column_explorer(ui, area, &input, &mut explorer_state));
            },
        );
        let open_explorer = open_explorer.expect("open explorer drawn");

        // 3. Shelf (`ShelfBand` chips for each column + `ColumnList` rows for these columns)
        let list_cols: Vec<ListColumn> = profiles
            .iter()
            .map(|p| ListColumn {
                name: p.name.clone(),
                kind: p.type_name.clone(),
                moments: p.moments.clone(),
            })
            .collect();
        let mut list = ColumnList::new(ColumnListRequest {
            tile: "chart".to_owned(),
            channel: ShelfChannel::X,
            channels: ShelfChannels {
                mark: "dot".to_owned(),
                x: Binding::Column("city".to_owned()),
                y: Binding::Column("magnitude".to_owned()),
                colour: Binding::Column("recorded_on".to_owned()),
                own: None,
            },
            columns: list_cols,
        });
        list.set_column_marks(mark_index.clone());
        let mut shelf_list_drawn = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                ui.set_width(320.0);
                shelf_list_drawn = Some(list.show(ui, mode));
            },
        );
        let shelf_list_drawn = shelf_list_drawn.expect("shelf list drawn");

        let mut shelf_band_marks = Vec::new();
        for (name, _, _) in expected {
            let mut band = ShelfBand::new(ShelfChannels {
                mark: "dot".to_owned(),
                x: Binding::Column(name.to_owned()),
                y: Binding::Unset,
                colour: Binding::Unset,
                own: None,
            });
            band.set_column_marks(mark_index.clone());
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(720.0);
                    let drawn = band.show(ui, mode);
                    let x_mark = drawn.column_marks[ShelfChannel::X.index()]
                        .clone()
                        .unwrap_or_else(|| panic!("{mode:?}: shelf band missing mark for {name}"));
                    shelf_band_marks.push(x_mark);
                },
            );
        }

        // 4. SQL (`draw_step_sql_editor` chip strip + `sql_layout_job_with_marks` + `StatementCard`)
        let mut sql_text = "SELECT city, recorded_on, magnitude, status_note, bad_city, \
                            latitude, longitude, record_id, severity FROM sample"
            .to_owned();
        let sql_tokens = lex_sql(&sql_text);
        let sql_job = sql_layout_job_with_marks(
            &sql_text,
            &sql_tokens,
            None,
            None,
            Some(&mark_index),
            egui::FontId::monospace(12.0),
            mode.is_dark(),
        );
        let mut editor_state = StepEditorState::default();
        let mut sql_editor_marks = Vec::new();
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 200.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
                let outcome = draw_step_sql_editor(
                    &mut child,
                    &mut editor_state,
                    StepEditorInput {
                        id_salt: "five-place-sql",
                        text: &mut sql_text,
                        access: Access::ReadOnly,
                        foot_trailing: 0.0,
                        mode,
                        tokens: &sql_tokens,
                        active_select_span: None,
                        active_expr_span: None,
                        schema: None,
                        analysis: None,
                        completions_available: false,
                        column_marks: Some(&mark_index),
                    },
                );
                sql_editor_marks = outcome.column_marks;
            },
        );

        let mut card = StatementCard::new(sql_text.clone(), None);
        card.set_column_marks(mark_index.clone());
        let mut no_help: Option<TypedReads> = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let place =
                    egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(1100.0, 300.0));
                let _ = card.show(ui.ctx(), place, None, &mut no_help);
            },
        );
        let card_marks = card.column_marks().to_vec();

        // 5. Filter line (`grid_foot::foot_band` resting `where` and `order by` chips
        //    + Column Explorer filter bar chips)
        let mut filter_line_marks = Vec::new();
        let mut explorer_filter_bar_marks = Vec::new();
        for (name, _, _) in expected {
            // Grid foot `where` and `order by` chips
            let mut doc = ChartDoc::empty();
            let mut foot_state = FootState::default();
            let fixed = [format!("{name} IS NOT NULL"), format!("{name} DESC")];
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let rect = egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, FOOT_BAND_HEIGHT),
                    );
                    let _ = foot_band(
                        ui,
                        rect,
                        &mut doc,
                        &mut foot_state,
                        FootBandInput {
                            counts: (100, profiles.len()),
                            fixed: Some(&fixed),
                            mode,
                            column_marks: &mark_index,
                        },
                    );
                },
            );
            let drawn = foot_state.drawn().expect("foot band drawn");
            let where_mark = drawn
                .where_marks
                .iter()
                .find(|m| m.column == name)
                .unwrap_or_else(|| panic!("{mode:?}: foot where missing chip for {name}"))
                .clone();
            let order_mark = drawn
                .order_marks
                .iter()
                .find(|m| m.column == name)
                .unwrap_or_else(|| panic!("{mode:?}: foot order by missing chip for {name}"))
                .clone();
            assert_eq!(
                MarkSignature::of(&where_mark),
                MarkSignature::of(&order_mark),
                "{mode:?} {name}: where vs order by chip mismatch"
            );
            filter_line_marks.push(where_mark);

            // Column Explorer filter bar chip
            let mut ef = ExplorerFilterState::default();
            ef.toggle_value(name, Some("x".to_owned()));
            let mut ef_state = ColumnExplorerState::default();
            let mut ef_drawn = None;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let area =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 200.0));
                    let input = ExplorerInput {
                        columns: &explorer_cols,
                        mode,
                        rebin_of: &no_rebins,
                        filter: ExplorerFilter {
                            state: Some(&ef),
                            ..ExplorerFilter::default()
                        },
                        takes_keys: false,
                        reference_joins: None,
                    };
                    ef_drawn = Some(draw_column_explorer(ui, area, &input, &mut ef_state));
                },
            );
            let bar = ef_drawn
                .expect("explorer filter bar drawn")
                .filter_bar
                .expect("filter bar present");
            let chip = bar
                .column_marks
                .into_iter()
                .find(|m| m.column == name)
                .unwrap_or_else(|| panic!("{mode:?}: explorer filter bar missing chip for {name}"));
            explorer_filter_bar_marks.push(chip);
        }

        // Compare all five places for every single column!
        for (name, expected_kind, expected_glyph) in expected {
            let find = |marks: &[ColumnMarkDrawn], surface: &str| {
                MarkSignature::of(
                    marks
                        .iter()
                        .find(|m| m.column == name)
                        .unwrap_or_else(|| panic!("{mode:?}: {surface} missing mark for {name}")),
                )
            };

            let grid = find(&grid_marks, "grid");
            let explorer_row = MarkSignature::of(
                &closed_explorer
                    .rows
                    .iter()
                    .find(|r| r.column == name)
                    .unwrap_or_else(|| panic!("{mode:?}: explorer row missing {name}"))
                    .mark,
            );
            let explorer_card = MarkSignature::of(
                &open_explorer
                    .cards
                    .iter()
                    .find(|c| c.column == name)
                    .unwrap_or_else(|| panic!("{mode:?}: explorer card missing {name}"))
                    .header
                    .mark,
            );
            let explorer_bar = find(&explorer_filter_bar_marks, "explorer filter bar");
            let shelf_band = find(&shelf_band_marks, "shelf band");
            let shelf_list = MarkSignature::of(
                shelf_list_drawn
                    .rows
                    .iter()
                    .find(|r| r.column == name)
                    .and_then(|r| r.mark.as_ref())
                    .unwrap_or_else(|| panic!("{mode:?}: shelf list missing mark for {name}")),
            );
            let sql_editor = find(&sql_editor_marks, "SQL step editor");
            let sql_card = find(&card_marks, "SQL statement card");
            let filter_line = find(&filter_line_marks, "grid filter line");

            assert_eq!(grid.kind, expected_kind, "{mode:?} {name}: expected kind");
            assert_eq!(
                grid.glyph, expected_glyph,
                "{mode:?} {name}: expected glyph"
            );

            assert_eq!(explorer_row, grid, "{mode:?} {name}: explorer row != grid");
            assert_eq!(
                explorer_card, grid,
                "{mode:?} {name}: explorer card != grid"
            );
            assert_eq!(
                explorer_bar, grid,
                "{mode:?} {name}: explorer filter bar != grid"
            );
            assert_eq!(shelf_band, grid, "{mode:?} {name}: shelf band != grid");
            assert_eq!(shelf_list, grid, "{mode:?} {name}: shelf list != grid");
            assert_eq!(sql_editor, grid, "{mode:?} {name}: SQL editor != grid");
            assert_eq!(sql_card, grid, "{mode:?} {name}: SQL card != grid");
            assert_eq!(filter_line, grid, "{mode:?} {name}: filter line != grid");

            // Also verify the SQL LayoutJob coloured and underlined the column token identically.
            let tok_sec = sql_job
                .sections
                .iter()
                .find(|s| &sql_job.text[s.byte_range.start.0..s.byte_range.end.0] == name)
                .unwrap_or_else(|| panic!("{mode:?}: SQL layout job missing section for {name}"));
            let expected_inks = mark_index.get(name).expect("in index").inks(mode);
            assert_eq!(
                tok_sec.format.color,
                chrome::colour(expected_inks.text),
                "{mode:?} {name}: SQL token text colour mismatch"
            );
            assert_eq!(
                tok_sec.format.underline,
                egui::Stroke::new(1.0, chrome::colour(expected_inks.bar)),
                "{mode:?} {name}: SQL token underline colour mismatch"
            );
        }
    }
}

#[test]
fn typed_preview_newly_computed_coordinate_pair_matches_in_grid_and_explorer() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use brightfield_shell::data_grid::PreviewStatistics;
    use brightfield_shell::typed_sql::TypedProfile;

    // A typed statement projecting two varying numeric expressions as
    // `latitude` and `longitude` with no FineType labels and no loaded-table
    // coordinate facts.
    let mut lat = stub_profile("latitude", "DOUBLE", SemanticType::Unlabelled);
    lat.min = Some("32.5".to_owned());
    lat.max = Some("42.0".to_owned());
    let mut lon = stub_profile("longitude", "DOUBLE", SemanticType::Unlabelled);
    lon.min = Some("-124.3".to_owned());
    lon.max = Some("-114.1".to_owned());
    let amount = stub_profile("amount", "DOUBLE", SemanticType::Unlabelled);

    let profiles: Arc<[ColumnProfile]> = Arc::from(vec![lat.clone(), lon.clone(), amount.clone()]);
    let raw_facts: Arc<[_]> = profiles.iter().map(facts_of_column).collect();
    let typed_profile =
        TypedProfile::Read(raw_facts, Arc::clone(&profiles), Arc::new(BTreeMap::new()));
    let PreviewStatistics::Read(preview_facts) =
        PreviewStatistics::of(&typed_profile, &ColumnBandFacts::default())
    else {
        panic!("expected PreviewStatistics::Read");
    };

    for mode in [Mode::Light, Mode::Dark] {
        let ctx = egui::Context::default();
        brightfield_shell::apply_theme_without_unaligned_marker(&ctx, mode);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let frame_style = column_header_frame(GridDensity::Compact, mode);

        let mut grid_marks = Vec::new();
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                for (idx, fact) in preview_facts.columns().enumerate() {
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(idx as f32 * 140.0, 0.0),
                        egui::vec2(140.0, frame_style.extent()),
                    );
                    grid_marks.push(
                        draw_column_band(ui.painter(), cell, idx, fact, idx, &frame_style).mark,
                    );
                }
            },
        );

        let explorer_cols = explorer_columns(&profiles, preview_facts.as_ref(), None);
        let mut explorer_state = ColumnExplorerState::default();
        let no_rebins = |_: &str, _| RebinState::None;
        let mut explorer_out = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 600.0));
                let input = ExplorerInput {
                    columns: &explorer_cols,
                    mode,
                    rebin_of: &no_rebins,
                    filter: ExplorerFilter::default(),
                    takes_keys: false,
                    reference_joins: None,
                };
                explorer_out = Some(draw_column_explorer(ui, area, &input, &mut explorer_state));
            },
        );
        let explorer_out = explorer_out.expect("explorer drawn");

        for name in ["latitude", "longitude"] {
            let grid = MarkSignature::of(
                grid_marks
                    .iter()
                    .find(|m| m.column == name)
                    .expect("grid mark"),
            );
            let explorer = MarkSignature::of(
                &explorer_out
                    .rows
                    .iter()
                    .find(|r| r.column == name)
                    .expect("explorer row")
                    .mark,
            );
            assert_eq!(
                grid.kind,
                Some(ColumnKind::Place),
                "{mode:?} {name}: grid must be Place"
            );
            assert_eq!(
                grid.glyph, "current-location",
                "{mode:?} {name}: grid glyph"
            );
            assert_eq!(explorer, grid, "{mode:?} {name}: explorer != grid");
        }
    }
}
