//! Layered Grid column shading (storage-type ink, muted italic `NULL`, amber
//! sentinel pills, resting vertical type washes, `Source`/`Filtered`/`Preview`
//! role wash overrides, invalid cell tints) and compact categorical proportion
//! bars in `GridDensity::Compact` headers.

use std::collections::BTreeMap;

use crate::support::operations::OpWindow;
use brightfield_engine::RowsView;
use brightfield_shell::column_header::{
    column_header_frame, draw_column_band_with_role, CategoryBarKind, ColumnBandFacts, GridDensity,
};
use brightfield_shell::data_grid::{
    is_known_sentinel, show_table_sized, CellInk, CellText, ColumnKind, ColumnRoleWash,
    ColumnRoles, ColumnWidths, GridColumn, HeaderStyle, RowSource, SetWidths, TableOptions,
};
use brightfield_shell::design::Mode;
use brightfield_shell::grid_shading::resolve_column_wash_for_row;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::chrome;
use meridian_design::semantic;

const SCREEN: (f32, f32) = (1440.0, 900.0);

fn collect_filled_rects(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Rect, egui::Color32)> {
    fn walk(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(egui::Rect, egui::Color32)>) {
        match shape {
            egui::Shape::Rect(r)
                if r.fill != egui::Color32::TRANSPARENT && clip.intersect(r.rect).area() > 0.0 =>
            {
                out.push((r.rect, r.fill));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, clip, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, clipped.clip_rect, &mut out);
    }
    out
}

fn write_csv(dir: &tempfile::TempDir, name: &str, body: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, body).expect("write test csv");
    path
}

fn open_settled(
    path: &std::path::Path,
    mode: Mode,
) -> (MeridianApp, egui::Context, Vec<egui::epaint::ClippedShape>) {
    let boot = Boot::data_file(path.to_str().expect("utf-8 path")).expect("open csv");
    let mut app = MeridianApp::headless(boot, mode);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(SCREEN.0, SCREEN.1));
    let mut last_shapes = Vec::new();
    for _ in 0..4 {
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        last_shapes = out.shapes;
    }
    (app, ctx, last_shapes)
}

fn render_frame(app: &mut MeridianApp, ctx: &egui::Context) -> Vec<egui::epaint::ClippedShape> {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(SCREEN.0, SCREEN.1));
    let mut last_shapes = Vec::new();
    for _ in 0..3 {
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| app.draw(ui),
        );
        last_shapes = out.shapes;
    }
    last_shapes
}

#[test]
fn cells_take_storage_type_ink_and_resting_wash_in_light_and_dark() {
    for sentinel in ["\\N", "NA", "N/A", "NULL", "null", "None", "NaN"] {
        assert!(is_known_sentinel(sentinel), "{sentinel:?} must match");
    }
    assert!(!is_known_sentinel("SFO"));
    assert!(!is_known_sentinel(""));

    let dir = tempfile::tempdir().expect("tempdir");
    // Column 0: altitude (BIGINT), Column 1: iata (VARCHAR with \N sentinel + NULL + text),
    // Column 2: opened (DATE).
    let csv = write_csv(
        &dir,
        "airports_sample.csv",
        "altitude,iata,opened\n\
         13,SFO,2024-01-15\n\
         250,\\N,2024-03-20\n\
         510,,2024-06-05\n\
         90,JFK,2024-09-12\n",
    );

    for mode in [Mode::Light, Mode::Dark] {
        let (app, _ctx, shapes) = open_settled(&csv, mode);
        let drawn = app
            .chart_doc()
            .grid_drawn()
            .expect("grid drew a table")
            .clone();
        let sem = semantic(mode.is_dark());
        let shade = sem.column_shading;

        let num_col = drawn
            .column_shading_named("altitude")
            .expect("altitude column shading");
        let text_col = drawn
            .column_shading_named("iata")
            .expect("iata column shading");
        let temp_col = drawn
            .column_shading_named("opened")
            .expect("opened column shading");

        assert_eq!(num_col.kind, Some(ColumnKind::Number));
        assert_eq!(text_col.kind, Some(ColumnKind::Words));
        assert_eq!(temp_col.kind, Some(ColumnKind::DateTime));

        assert_eq!(num_col.wash, Some(chrome::colour(shade.numeric_wash)));
        assert_eq!(text_col.wash, Some(chrome::colour(shade.text_wash)));
        assert_eq!(temp_col.wash, Some(chrome::colour(shade.temporal_wash)));
        assert_ne!(num_col.wash, text_col.wash);
        assert_ne!(text_col.wash, temp_col.wash);
        assert_ne!(num_col.wash, temp_col.wash);

        assert_eq!(
            num_col.header_bar,
            Some(chrome::colour(shade.numeric_accent))
        );
        assert_eq!(text_col.header_bar, Some(chrome::colour(shade.text_accent)));
        assert_eq!(
            temp_col.header_bar,
            Some(chrome::colour(shade.temporal_accent))
        );

        // Row 0: numeric (13), text (SFO), temporal (2024-01-15) — all distinct inks.
        let num_cell = drawn.cell_shading_at(0, 0).expect("row 0 altitude cell");
        let text_cell = drawn.cell_shading_at(0, 1).expect("row 0 iata cell");
        let temp_cell = drawn.cell_shading_at(0, 2).expect("row 0 opened cell");

        assert_eq!(num_cell.ink, CellInk::Numeric);
        assert_eq!(num_cell.ink_colour, chrome::colour(shade.numeric_ink));
        assert_eq!(num_cell.wash, Some(chrome::colour(shade.numeric_wash)));
        assert!(!num_cell.italic);

        assert_eq!(text_cell.ink, CellInk::Text);
        assert_eq!(text_cell.ink_colour, chrome::colour(shade.text_ink));
        assert_eq!(text_cell.wash, Some(chrome::colour(shade.text_wash)));
        assert!(!text_cell.italic);

        assert_eq!(temp_cell.ink, CellInk::Temporal);
        assert_eq!(temp_cell.ink_colour, chrome::colour(shade.temporal_ink));
        assert_eq!(temp_cell.wash, Some(chrome::colour(shade.temporal_wash)));
        assert!(!temp_cell.italic);

        assert_ne!(num_cell.ink_colour, text_cell.ink_colour);
        assert_ne!(text_cell.ink_colour, temp_cell.ink_colour);
        assert_ne!(num_cell.ink_colour, temp_cell.ink_colour);

        // Odd (striped) rows in typed columns stay visually distinct from even
        // (plain) rows so zebra striping is not erased by opaque column washes.
        let num_row1 = drawn.cell_shading_at(1, 0).expect("row 1 altitude cell");
        let text_row1 = drawn.cell_shading_at(1, 1).expect("row 1 iata cell");
        let temp_row1 = drawn.cell_shading_at(1, 2).expect("row 1 opened cell");
        assert_eq!(
            num_row1.wash,
            resolve_column_wash_for_row(Some(ColumnKind::Number), ColumnRoleWash::None, true, mode)
        );
        assert_ne!(
            num_cell.wash, num_row1.wash,
            "{mode:?}: odd row numeric wash must differ from even row"
        );
        assert_ne!(
            text_cell.wash, text_row1.wash,
            "{mode:?}: odd row text wash must differ from even row"
        );
        assert_ne!(
            temp_cell.wash, temp_row1.wash,
            "{mode:?}: odd row temporal wash must differ from even row"
        );

        // Find the \N sentinel cell and SQL NULL cell across the 4 rows (total order may
        // reorder rows deterministically, so locate by ink rather than raw CSV line).
        let iata_cells: Vec<_> = drawn.cell_shading.iter().filter(|c| c.col == 1).collect();
        let sentinel_cell = iata_cells
            .iter()
            .find(|c| c.ink == CellInk::Sentinel)
            .unwrap_or_else(|| {
                panic!("{mode:?}: expected a Sentinel cell in iata: {iata_cells:?}")
            });
        assert_eq!(sentinel_cell.ink_colour, chrome::colour(shade.sentinel_ink));
        assert!(!sentinel_cell.italic);
        let (pill_rect, pill_fill) = sentinel_cell
            .sentinel_pill
            .expect("sentinel cell painted a pill");
        assert_eq!(pill_fill, chrome::colour(shade.sentinel_fill));
        assert!(pill_rect.width() > 0.0 && pill_rect.height() > 0.0);

        let rects = collect_filled_rects(&shapes);
        assert!(
            rects
                .iter()
                .any(|(r, fill)| *fill == pill_fill && r.intersects(pill_rect)),
            "{mode:?}: sentinel pill fill was not painted at {pill_rect:?}"
        );

        let null_cell = iata_cells
            .iter()
            .find(|c| c.ink == CellInk::Muted)
            .unwrap_or_else(|| {
                panic!("{mode:?}: expected a Muted NULL cell in iata: {iata_cells:?}")
            });
        assert!(null_cell.italic, "{mode:?}: SQL NULL must render italic");
        assert_eq!(null_cell.ink_colour, chrome::colour(sem.text.muted));
        assert_eq!(null_cell.sentinel_pill, None);
    }
}

struct SyntheticSource {
    columns: Vec<GridColumn>,
    rows: Vec<Vec<CellText>>,
}

impl RowSource for SyntheticSource {
    fn prepare(&mut self, _visible: std::ops::Range<u64>) {}

    fn total_rows(&self) -> u64 {
        self.rows.len() as u64
    }

    fn columns(&self) -> &[GridColumn] {
        &self.columns
    }

    fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
        self.rows
            .get(usize::try_from(row).ok()?)
            .and_then(|r| r.get(col))
            .cloned()
    }
}

#[test]
fn active_source_and_preview_role_washes_override_resting_type_wash() {
    for mode in [Mode::Light, Mode::Dark] {
        let sem = semantic(mode.is_dark());
        let shade = sem.column_shading;

        let mut source = SyntheticSource {
            columns: vec![
                GridColumn {
                    name: "src_num".to_owned(),
                    numeric: true,
                    unit: None,
                    storage: Some("BIGINT".to_owned()),
                },
                GridColumn {
                    name: "filt_text".to_owned(),
                    numeric: false,
                    unit: None,
                    storage: Some("VARCHAR".to_owned()),
                },
                GridColumn {
                    name: "prev_num".to_owned(),
                    numeric: true,
                    unit: None,
                    storage: Some("DOUBLE".to_owned()),
                },
                GridColumn {
                    name: "rest_date".to_owned(),
                    numeric: false,
                    unit: None,
                    storage: Some("DATE".to_owned()),
                },
            ],
            rows: vec![vec![
                CellText::numeric("10"),
                CellText::text("NZ"),
                CellText::numeric("20.5"),
                CellText::temporal("2024-05-01"),
            ]],
        };

        let mut roles: ColumnRoles = BTreeMap::new();
        roles.insert("src_num".to_owned(), ColumnRoleWash::Source);
        roles.insert("filt_text".to_owned(), ColumnRoleWash::Filtered);
        roles.insert("prev_num".to_owned(), ColumnRoleWash::Preview);

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720.0, 200.0));
        let mut drawn = None;
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    drawn = Some(show_table_sized(
                        ui,
                        "role-wash-test",
                        mode,
                        &mut source,
                        TableOptions {
                            widths: ColumnWidths::Natural,
                            header: HeaderStyle::Plain,
                            set: &SetWidths::new(),
                            cursor: None,
                            column_roles: Some(&roles),
                        },
                    ));
                });
            },
        );
        let drawn = drawn.expect("table drew");

        let src = drawn.column_shading_named("src_num").expect("src_num");
        let filt = drawn.column_shading_named("filt_text").expect("filt_text");
        let prev = drawn.column_shading_named("prev_num").expect("prev_num");
        let rest = drawn.column_shading_named("rest_date").expect("rest_date");

        assert_eq!(src.role, ColumnRoleWash::Source);
        assert_eq!(src.wash, Some(chrome::colour(shade.source_wash)));
        assert_eq!(src.header_bar, Some(chrome::colour(shade.source_bar)));

        assert_eq!(filt.role, ColumnRoleWash::Filtered);
        assert_eq!(filt.wash, Some(chrome::colour(shade.source_wash)));
        assert_eq!(filt.header_bar, Some(chrome::colour(shade.source_bar)));

        assert_eq!(prev.role, ColumnRoleWash::Preview);
        assert_eq!(prev.wash, Some(chrome::colour(shade.preview_wash)));
        assert_eq!(prev.header_bar, Some(chrome::colour(shade.preview_bar)));

        assert_eq!(rest.role, ColumnRoleWash::None);
        assert_eq!(rest.wash, Some(chrome::colour(shade.temporal_wash)));
        assert_eq!(rest.header_bar, Some(chrome::colour(shade.temporal_accent)));

        // Cells inherit the overridden role wash rather than resting type wash.
        assert_eq!(
            drawn.cell_shading_at(0, 0).expect("src cell").wash,
            Some(chrome::colour(shade.source_wash))
        );
        assert_eq!(
            drawn.cell_shading_at(0, 1).expect("filt cell").wash,
            Some(chrome::colour(shade.source_wash))
        );
        assert_eq!(
            drawn.cell_shading_at(0, 2).expect("prev cell").wash,
            Some(chrome::colour(shade.preview_wash))
        );
        assert_eq!(
            drawn.cell_shading_at(0, 3).expect("rest cell").wash,
            Some(chrome::colour(shade.temporal_wash))
        );

        let rects = collect_filled_rects(&out.shapes);
        assert!(rects
            .iter()
            .any(|(_, c)| *c == chrome::colour(shade.source_bar)));
        assert!(rects
            .iter()
            .any(|(_, c)| *c == chrome::colour(shade.preview_bar)));
        assert!(rects
            .iter()
            .any(|(_, c)| *c == chrome::colour(shade.source_wash)));
        assert!(rects
            .iter()
            .any(|(_, c)| *c == chrome::colour(shade.preview_wash)));
    }

    // End-to-end check: applying a grid `where` filter on `iata` automatically
    // switches `iata` to `ColumnRoleWash::Filtered` (`source_wash` + `source_bar`)
    // in the header band, and clearing `where` restores resting shading.
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = write_csv(
        &dir,
        "filter_role.csv",
        "altitude,iata\n10,SFO\n20,\\N\n30,JFK\n",
    );
    let (mut app, ctx, _) = open_settled(&csv, Mode::Light);
    let shade = semantic(false).column_shading;

    app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("\"iata\" = '\\N'".to_owned()),
        order: None,
    });
    let _ = render_frame(&mut app, &ctx);
    let drawn = app.chart_doc().grid_drawn().expect("filtered grid").clone();
    let iata_band = drawn.band_named("iata").expect("iata band");
    let alt_band = drawn.band_named("altitude").expect("altitude band");
    assert_eq!(iata_band.role, ColumnRoleWash::Filtered);
    assert_eq!(
        iata_band.header_bar.map(|(_, c)| c),
        Some(chrome::colour(shade.source_bar))
    );
    assert_eq!(alt_band.role, ColumnRoleWash::None);
    assert_eq!(
        alt_band.header_bar.map(|(_, c)| c),
        Some(chrome::colour(shade.numeric_accent))
    );

    app.chart_doc_mut().apply_grid_view(RowsView::default());
    let _ = render_frame(&mut app, &ctx);
    let restored = app.chart_doc().grid_drawn().expect("restored grid");
    assert_eq!(
        restored.band_named("iata").expect("iata band").role,
        ColumnRoleWash::None
    );
}

#[test]
fn invalid_cells_wear_invalid_wash_in_light_and_dark() {
    for mode in [Mode::Light, Mode::Dark] {
        let shade = semantic(mode.is_dark()).column_shading;
        let mut source = SyntheticSource {
            columns: vec![GridColumn {
                name: "email".to_owned(),
                numeric: false,
                unit: None,
                storage: Some("VARCHAR".to_owned()),
            }],
            rows: vec![
                vec![CellText::text("ada@example.com")],
                vec![CellText::text("not-an-email").with_invalid(true)],
            ],
        };
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 160.0));
        let mut drawn = None;
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    drawn = Some(show_table_sized(
                        ui,
                        "invalid-wash-test",
                        mode,
                        &mut source,
                        TableOptions {
                            widths: ColumnWidths::Natural,
                            header: HeaderStyle::Plain,
                            set: &SetWidths::new(),
                            cursor: None,
                            column_roles: None,
                        },
                    ));
                });
            },
        );
        let drawn = drawn.expect("table drew");
        let valid_cell = drawn.cell_shading_at(0, 0).expect("row 0");
        let invalid_cell = drawn.cell_shading_at(1, 0).expect("row 1");
        assert_eq!(valid_cell.invalid_wash, None);
        assert_eq!(
            invalid_cell.invalid_wash,
            Some(chrome::colour(shade.invalid_wash))
        );
        let rects = collect_filled_rects(&out.shapes);
        assert!(
            rects
                .iter()
                .any(|(_, c)| *c == chrome::colour(shade.invalid_wash)),
            "{mode:?}: invalid_wash was not painted"
        );
    }
}

#[test]
fn compact_categorical_grid_header_draws_top_value_bar_instead_of_blank_box() {
    let dir = tempfile::tempdir().expect("tempdir");
    // 8 rows:
    // - iata: \N appears 2/8 (25%) -> TopValue (sentinel_fill) + Remainder
    // - country: United States appears 4/8 (50%) -> TopValue (text_accent) + Remainder
    // - kind: constant "airport" across all 8 rows -> Constant full-width bar + "1 const"
    // - code: 8 distinct codes -> Cardinality bar
    // - opened: 8 dates -> 24-bin temporal bars
    // - notes: all NULL -> honest empty (no fake bar)
    let csv = write_csv(
        &dir,
        "categorical_headers.csv",
        "iata,country,kind,code,opened,notes\n\
         \\N,United States,airport,C01,2024-01-01,\n\
         \\N,United States,airport,C02,2024-02-15,\n\
         SFO,United States,airport,C03,2024-04-01,\n\
         JFK,United States,airport,C04,2024-05-20,\n\
         AKL,New Zealand,airport,C05,2024-07-04,\n\
         WLG,New Zealand,airport,C06,2024-08-19,\n\
         SYD,Australia,airport,C07,2024-10-10,\n\
         MEL,Australia,airport,C08,2024-12-25,\n",
    );

    let (app, _ctx, shapes) = open_settled(&csv, Mode::Light);
    let shade = semantic(false).column_shading;
    let drawn = app.chart_doc().grid_drawn().expect("grid drew");
    let rects = collect_filled_rects(&shapes);

    let iata = drawn.band_named("iata").expect("iata compact header");
    assert_eq!(iata.density, GridDensity::Compact);
    assert_eq!(
        iata.category_bars.len(),
        2,
        "iata should draw leading sentinel bar + remainder bar: {:?}",
        iata.category_bars
    );
    assert_eq!(iata.category_bars[0].kind, CategoryBarKind::TopValue);
    assert_eq!(
        iata.category_bars[0].fill,
        chrome::colour(shade.sentinel_fill)
    );
    assert_eq!(iata.category_bars[1].kind, CategoryBarKind::Remainder);
    assert_eq!(
        iata.category_bars[1].fill,
        chrome::colour(shade.categorical_bar_fill)
    );
    assert_eq!(iata.distinct_text.as_deref(), Some("\\N 25%"));
    assert!(
        rects
            .iter()
            .any(|(r, c)| *c == iata.category_bars[0].fill
                && r.intersects(iata.category_bars[0].rect)),
        "iata sentinel top-value bar was not painted"
    );

    let country = drawn.band_named("country").expect("country compact header");
    assert_eq!(country.category_bars.len(), 2);
    assert_eq!(country.category_bars[0].kind, CategoryBarKind::TopValue);
    assert_eq!(
        country.category_bars[0].fill,
        chrome::colour(shade.text_accent)
    );
    assert_eq!(country.category_bars[1].kind, CategoryBarKind::Remainder);
    assert_eq!(country.distinct_text.as_deref(), Some("United States 50%"));

    let kind = drawn.band_named("kind").expect("kind compact header");
    assert_eq!(kind.category_bars.len(), 1);
    assert_eq!(kind.category_bars[0].kind, CategoryBarKind::Constant);
    assert_eq!(
        kind.category_bars[0].fill,
        chrome::colour(shade.categorical_bar_fill)
    );
    assert!(kind.category_bars[0].rect.width() > 40.0);
    assert_eq!(kind.distinct_text.as_deref(), Some("1 const"));

    // Verify the remaining columns (`code`, `opened`, `notes`) directly through
    // `draw_column_band_with_role` over the table's real `ColumnBandFacts` so
    // they are checked regardless of horizontal scroll.
    let facts: ColumnBandFacts = (*app.chart_doc().column_facts()).clone();
    let frame = column_header_frame(GridDensity::Compact, Mode::Light);
    let ctx = egui::Context::default();
    let _ = ctx.run_ui(egui::RawInput::default(), |_ui| {});
    let painter = egui::Painter::new(
        ctx,
        egui::LayerId::background(),
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 200.0)),
    );
    let cell = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(160.0, frame.extent()));

    let code_facts = facts.get("code").expect("code facts");
    let code_drawn = draw_column_band_with_role(
        &painter,
        cell,
        3,
        code_facts,
        0,
        ColumnRoleWash::None,
        &frame,
    );
    assert_eq!(code_drawn.category_bars.len(), 1);
    assert_eq!(
        code_drawn.category_bars[0].kind,
        CategoryBarKind::Cardinality
    );
    assert!(code_drawn.category_bars[0].rect.width() > 40.0);

    let opened_facts = facts.get("opened").expect("opened facts");
    let opened_drawn = draw_column_band_with_role(
        &painter,
        cell,
        4,
        opened_facts,
        0,
        ColumnRoleWash::None,
        &frame,
    );
    assert!(
        opened_drawn.bars.iter().any(|r| r.height() > 0.0),
        "temporal compact header should draw non-empty bars: {:?}",
        opened_drawn.bars
    );

    let notes_facts = facts.get("notes").expect("notes facts");
    let notes_drawn = draw_column_band_with_role(
        &painter,
        cell,
        5,
        notes_facts,
        0,
        ColumnRoleWash::None,
        &frame,
    );
    assert!(
        notes_drawn.category_bars.is_empty(),
        "all-null column must not draw a fake category bar"
    );

    // Header top-value sentinel tinting shares the Column Explorer's sentinel
    // list (including `-`), so a column dominated by `-` gets `sentinel_fill`.
    let mut dash_facts = code_facts.clone();
    dash_facts.column = "dash".to_owned();
    dash_facts.rows = 10;
    dash_facts.nulls = 0;
    dash_facts.distinct = 3;
    dash_facts.top_values = vec![brightfield_engine::TopValue {
        value: "-".to_owned(),
        count: 5,
    }];
    let dash_drawn = draw_column_band_with_role(
        &painter,
        cell,
        6,
        &dash_facts,
        0,
        ColumnRoleWash::None,
        &frame,
    );
    assert_eq!(dash_drawn.category_bars[0].kind, CategoryBarKind::TopValue);
    assert_eq!(
        dash_drawn.category_bars[0].fill,
        chrome::colour(shade.sentinel_fill)
    );
}

#[test]
fn operation_form_and_preview_apply_source_and_preview_role_washes() {
    let mut win = OpWindow::on_copy_of("with_nulls.csv");
    win.cursor_on("house_age");
    for _ in 0..600 {
        win.press("=");
        if win.making().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.key(egui::Key::Escape);
    }
    assert!(
        win.making().is_some(),
        "derive-column draft never started: {:?}",
        win.said()
    );
    win.settle_reads();
    let shade = semantic(false).column_shading;

    // While the operation form is open on `house_age`, `house_age` takes
    // `ColumnRoleWash::Source` (`source_wash` + `source_bar`).
    let open_drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("grid drew while operation form open")
        .clone();
    let src_col = open_drawn
        .column_shading_named("house_age")
        .expect("house_age column shading");
    assert_eq!(src_col.role, ColumnRoleWash::Source);
    assert_eq!(src_col.wash, Some(chrome::colour(shade.source_wash)));
    assert_eq!(src_col.header_bar, Some(chrome::colour(shade.source_bar)));
    let untouched = open_drawn
        .column_shading_named("city")
        .expect("city column shading");
    assert_eq!(untouched.role, ColumnRoleWash::None);

    // Typing an expression produces a draft preview whose derived column
    // `house_age_2` wears `ColumnRoleWash::Preview` (`preview_wash` +
    // `preview_bar`), while `house_age` stays `ColumnRoleWash::Source`.
    win.type_text("house_age * 2");
    win.settle_reads();
    win.wait_for_preview();

    let preview_drawn = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("grid drew draft preview")
        .clone();
    let preview_src = preview_drawn
        .column_shading_named("house_age")
        .expect("source column in preview");
    assert_eq!(preview_src.role, ColumnRoleWash::Source);
    assert_eq!(preview_src.wash, Some(chrome::colour(shade.source_wash)));
    assert_eq!(
        preview_src.header_bar,
        Some(chrome::colour(shade.source_bar))
    );
    let derived = preview_drawn
        .column_shading_named("house_age_2")
        .expect("house_age_2 column shading");
    assert_eq!(derived.role, ColumnRoleWash::Preview);
    assert_eq!(derived.wash, Some(chrome::colour(shade.preview_wash)));
    assert_eq!(derived.header_bar, Some(chrome::colour(shade.preview_bar)));
}

#[test]
fn timestamp_column_with_finetype_schema_tints_only_genuinely_invalid_cells() {
    // Regression: Arrow casts TIMESTAMP as `YYYY-MM-DDTHH:MM:SS` whereas DuckDB's
    // `CAST(col AS VARCHAR)` used by `finetype_validate_text` uses a space.
    // A valid timestamp must not wear `invalid_wash`; only genuinely bad rows do.
    let cat = brightfield_engine::semantic::parse_schema_catalogue(
        r#"[{"x-finetype-label": "datetime.timestamp.iso", "type": "string", "pattern": "^\\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2}$"}]"#,
    )
    .expect("catalogue");
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = write_csv(
        &dir,
        "timestamps.csv",
        "ts\n2024-01-15 10:00:00\n2024-02-20 12:30:00\n",
    );
    let (mut app, ctx, _) = open_settled(&csv, Mode::Light);
    app.chart_doc_mut()
        .set_catalogue(Some(std::sync::Arc::new(cat)));
    let mut facts: Vec<_> = app.chart_doc().column_facts().columns().cloned().collect();
    facts[0].label = Some("datetime.timestamp.iso".to_owned());
    facts[0].leaf = "iso".to_owned();
    facts[0].invalid = 1;
    app.chart_doc_mut().set_column_facts(&facts);
    let _ = render_frame(&mut app, &ctx);
    let drawn = app.chart_doc().grid_drawn().expect("drawn");
    assert!(
        !drawn.cell_shading.is_empty(),
        "expected visible timestamp cells"
    );
    for cell in &drawn.cell_shading {
        assert_eq!(
            cell.invalid_wash, None,
            "valid Arrow-cast timestamp cell at row {} was falsely tinted invalid",
            cell.row
        );
    }
}

#[test]
fn semantic_place_and_temporal_columns_upgrade_cell_ink_while_preserving_null_and_sentinel() {
    use brightfield_engine::{ColumnProfile, SemanticType, ValueCheck};
    use brightfield_shell::one_step::facts_of_column;

    struct MixedSource {
        cols: Vec<GridColumn>,
        rows: Vec<Vec<CellText>>,
    }
    impl RowSource for MixedSource {
        fn prepare(&mut self, _visible: std::ops::Range<u64>) {}
        fn total_rows(&self) -> u64 {
            self.rows.len() as u64
        }
        fn columns(&self) -> &[GridColumn] {
            &self.cols
        }
        fn cell_text(&self, row: u64, col: usize) -> Option<CellText> {
            self.rows.get(row as usize)?.get(col).cloned()
        }
    }

    let make_profile = |name: &str, ty: &str, label: Option<&str>| ColumnProfile {
        name: name.to_owned(),
        type_name: ty.to_owned(),
        non_null: 2,
        nulls: 0,
        distinct: 2,
        distinct_approximate: false,
        min: None,
        max: None,
        semantic: match label {
            Some(l) => SemanticType::Labelled {
                label: l.to_owned(),
                confidence: 0.99,
                check: ValueCheck::NoConstraint,
            },
            None => SemanticType::Unlabelled,
        },
        top: None,
        moments: None,
        temporal: None,
        top_values: Vec::new(),
        example: None,
        struct_path: Vec::new(),
        struct_fields: Vec::new(),
    };

    let cols = vec![
        GridColumn {
            name: "latitude".to_owned(),
            numeric: true,
            unit: None,
            storage: Some("DOUBLE".to_owned()),
        },
        GridColumn {
            name: "city".to_owned(),
            numeric: false,
            unit: None,
            storage: Some("VARCHAR".to_owned()),
        },
        GridColumn {
            name: "recorded_on".to_owned(),
            numeric: false,
            unit: None,
            storage: Some("VARCHAR".to_owned()),
        },
    ];
    let rows = vec![
        vec![
            CellText::numeric("-33.86"),
            CellText::text("Sydney"),
            CellText::text("2024-01-15"),
        ],
        vec![
            CellText::muted("NULL"),
            CellText::sentinel("\\N"),
            CellText::secondary("secondary-note"),
        ],
    ];

    let mut lat_fact = facts_of_column(&make_profile("latitude", "DOUBLE", None));
    lat_fact.coordinate = true;
    let city_fact = facts_of_column(&make_profile(
        "city",
        "VARCHAR",
        Some("geography.location.city"),
    ));
    let date_fact = facts_of_column(&make_profile(
        "recorded_on",
        "VARCHAR",
        Some("datetime.date.iso"),
    ));
    let band_facts = ColumnBandFacts::new(&[lat_fact, city_fact, date_fact]);

    for mode in [Mode::Light, Mode::Dark] {
        let shade = semantic(mode.is_dark()).column_shading;
        let ctx = egui::Context::default();
        let mut drawn = None;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 260.0),
            )),
            ..Default::default()
        };
        let out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let mut src = MixedSource {
                    cols: cols.clone(),
                    rows: rows.clone(),
                };
                drawn = Some(show_table_sized(
                    ui,
                    "semantic-place-temporal-test",
                    mode,
                    &mut src,
                    TableOptions {
                        widths: ColumnWidths::Natural,
                        header: HeaderStyle::Band {
                            density: GridDensity::Compact,
                            facts: &band_facts,
                        },
                        set: &SetWidths::new(),
                        cursor: None,
                        column_roles: None,
                    },
                ));
            });
        });
        let drawn = drawn.expect("grid drawn");

        let lat_band = drawn.band_named("latitude").expect("latitude band");
        let city_band = drawn.band_named("city").expect("city band");
        let date_band = drawn.band_named("recorded_on").expect("date band");
        assert_eq!(lat_band.mark.kind, Some(ColumnKind::Place));
        assert_eq!(city_band.mark.kind, Some(ColumnKind::Place));
        assert_eq!(date_band.mark.kind, Some(ColumnKind::DateTime));
        assert_eq!(
            lat_band.header_bar.map(|(_, c)| c),
            Some(chrome::colour(shade.place_accent))
        );
        assert_eq!(
            city_band.header_bar.map(|(_, c)| c),
            Some(chrome::colour(shade.place_accent))
        );
        assert_eq!(
            drawn.cell_shading_at(0, 0).expect("lat cell").wash,
            Some(chrome::colour(shade.place_wash))
        );
        assert_eq!(
            drawn.cell_shading_at(0, 1).expect("city cell").wash,
            Some(chrome::colour(shade.place_wash))
        );
        assert_eq!(
            drawn.cell_shading_at(0, 2).expect("date cell").wash,
            Some(chrome::colour(shade.temporal_wash))
        );

        let text_colour = |needle: &str| {
            let mut found = None;
            fn visit(shape: &egui::Shape, needle: &str, found: &mut Option<egui::Color32>) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == needle => {
                        let c = t
                            .galley
                            .job
                            .sections
                            .first()
                            .map(|s| s.format.color)
                            .unwrap_or(t.override_text_color.unwrap_or(egui::Color32::TRANSPARENT));
                        *found = Some(c);
                    }
                    egui::Shape::Vec(v) => {
                        for s in v {
                            visit(s, needle, found);
                        }
                    }
                    _ => {}
                }
            }
            for c in &out.shapes {
                visit(&c.shape, needle, &mut found);
            }
            found.unwrap_or_else(|| panic!("{mode:?}: missing cell text {needle:?}"))
        };

        assert_eq!(text_colour("-33.86"), chrome::colour(shade.place_ink));
        assert_eq!(text_colour("Sydney"), chrome::colour(shade.place_ink));
        assert_eq!(
            text_colour("2024-01-15"),
            chrome::colour(shade.temporal_ink)
        );
        // Null, sentinel, and secondary cells keep their own inks.
        let sem = semantic(mode.is_dark());
        assert_eq!(text_colour("NULL"), chrome::colour(sem.text.muted));
        assert_eq!(text_colour("\\N"), chrome::colour(shade.sentinel_ink));
        assert_eq!(
            text_colour("secondary-note"),
            chrome::colour(sem.text.secondary)
        );
    }
}
