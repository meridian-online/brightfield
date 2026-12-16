//! The grid's column views: the list and the charts layouts, the list beside the rows on a wide
//! pane, the same views over a step's preview and what they say of a step not run, and what a
//! header band drew for a column.

use brightfield_workbench::{chrome, ItemId, Request, Subject};
use meridian_design::{semantic, spacing};

use crate::app::ChartDoc;
use crate::column_profiles::{PreviewProfilesRead, PreviewTableProfile, ProfileKey};
use crate::design::Mode;
use crate::protocol::ui_font;

use super::canvas_panes::{
    advance_pane_scroll, clear_live_chart_surface, draw_chart_body, pane_body_drawn,
    pane_header_of, subject_icon, CanvasGroup, PaneContext,
};
use super::grid_pane::{
    draw_grid_header_switches, draw_quarantine_header_control, grid_pane_body, grid_pane_title,
    grid_trailing_reserve, grid_trailing_room, quarantine_header_width, GridChoices, GridPaneFrame,
    GridViewState, QuarantineBadgeDrawn, QuarantineHeaderControl,
};
use super::shelf_host::carve_shelf_band;
use super::{canvas_pane_rects, hero_pane_title, CanvasPane, CanvasPanes, ChartView};

/// **Minimum width of a grid pane in `Rows` layout (in logical points)** at
/// which the column list sits along the pane's trailing edge beside the rows.
pub const SIDE_LIST_FROM: f32 = 900.0;

/// **Width (in logical points) of the side column list** drawn along the
/// trailing edge of a wide `Rows` grid pane.
pub const SIDE_LIST_WIDTH: f32 = 340.0;

/// Notice shown over an unrun step's column list and chart rows explaining
/// that column brushing waits until the step has run.
const UNRUN_BRUSH_NOTICE: &str = "Run the step to brush its columns";

/// Message shown when preview column profiling is requested outside a
/// data-file Protocol.
pub(super) const PREVIEW_REQUIRES_DATA_FILE: &str =
    "Brightfield reads the columns of a step's table in a Protocol made from a data file.";

/// Reserve a one-band notice strip at the top of `rect` and hand back `(band, rest)`.
fn split_unrun_notice_band(rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let band_h = crate::panel_tiles::back_band_height().min(rect.height().max(0.0));
    let band = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width().max(0.0), band_h));
    let rest = egui::Rect::from_min_max(
        egui::pos2(rect.left(), band.bottom()),
        egui::pos2(
            rect.right().max(rect.left()),
            rect.bottom().max(band.bottom()),
        ),
    );
    (band, rest)
}

/// Paint [`UNRUN_BRUSH_NOTICE`] cleanly inside `band`, truncating rather than
/// spilling past the pane edge.
fn draw_unrun_brush_notice(ui: &egui::Ui, band: egui::Rect, mode: Mode) {
    if band.width() <= 0.0 || band.height() <= 0.0 {
        return;
    }
    let sem = semantic(mode.is_dark());
    let painter = ui.painter().with_clip_rect(band);
    painter.rect_filled(band, 0.0, chrome::colour(sem.surfaces.header));
    painter.line_segment(
        [band.left_bottom(), band.right_bottom()],
        egui::Stroke::new(1.0, chrome::colour(sem.borders.subtle)),
    );
    let inner = band.shrink2(egui::vec2(spacing::SPACE_4, 0.0));
    if inner.width() <= 1.0 || inner.height() <= 1.0 {
        return;
    }
    let ink = chrome::colour(sem.text.secondary);
    let font = egui::FontId::proportional(meridian_design::typography::UI_SIZE - 1.0);
    let galley = crate::text_ink::fit(&painter, UNRUN_BRUSH_NOTICE, font, inner.width(), ink);
    let pos = egui::pos2(inner.left(), inner.center().y - galley.size().y * 0.5);
    painter.galley(pos, galley, ink);
}

/// Draw a wrapped muted status message inside an empty preview columns area.
fn draw_preview_pane_message(ui: &mut egui::Ui, area: egui::Rect, text: &str, mode: Mode) {
    if area.width() <= spacing::SPACE_4 * 2.0 || area.height() <= spacing::SPACE_4 * 2.0 {
        return;
    }
    let sem = semantic(mode.is_dark());
    let inner = area.shrink(spacing::SPACE_4);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(inner);
    child.add(
        egui::Label::new(
            egui::RichText::new(text)
                .font(ui_font())
                .color(chrome::colour(sem.text.muted)),
        )
        .wrap(),
    );
}

/// Split a wide grid body into its leading rows rect, trailing side-list rect,
/// and 1pt divider x-coordinate.
pub(super) fn split_rows_and_side_list(body: egui::Rect) -> (egui::Rect, egui::Rect, f32) {
    let side_rect = egui::Rect::from_min_max(
        egui::pos2(body.right() - SIDE_LIST_WIDTH, body.top()),
        body.max,
    );
    let divider_x = side_rect.left() - 0.5;
    let rows_rect = egui::Rect::from_min_max(
        body.min,
        egui::pos2((side_rect.left() - 1.0).max(body.left()), body.bottom()),
    );
    (rows_rect, side_rect, divider_x)
}

/// Paint the hairline separator between the rows table and the side column list.
pub(super) fn draw_side_list_divider(ui: &egui::Ui, body: egui::Rect, divider_x: f32, mode: Mode) {
    let frame =
        crate::column_header::column_header_frame(crate::column_header::GridDensity::Row, mode);
    ui.painter().line_segment(
        [
            egui::pos2(divider_x, body.top()),
            egui::pos2(divider_x, body.bottom()),
        ],
        egui::Stroke::new(1.0, frame.rule),
    );
}

/// Layout and pane inputs for [`draw_side_list_in_rows_pane`].
pub(super) struct SideListConfig<'a> {
    pub(super) first_body: egui::Rect,
    pub(super) laid_min: egui::Pos2,
    pub(super) laid_clip: egui::Rect,
    pub(super) side_rect: egui::Rect,
    pub(super) hero_w: f32,
    pub(super) from_x: f32,
    pub(super) has_hero: bool,
    pub(super) skip: usize,
    pub(super) stack_columns: bool,
    pub(super) carve_toolbar: bool,
    pub(super) table: &'a [brightfield_engine::ColumnProfile],
}

/// Draw the brushable column list along the trailing edge of a wide `Rows` grid pane.
pub(super) fn draw_side_list_in_rows_pane(
    ui: &mut egui::Ui,
    config: SideListConfig<'_>,
    charts: &mut ChartView,
    context: PaneContext<'_>,
    item: ItemId,
    view: GridViewState<'_>,
) -> Option<crate::app::GridSort> {
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    let GridViewState {
        choices,
        scroll: side_scroll,
        open_columns,
    } = view;
    let GridChoices { scale, sort, .. } = choices;
    let tile_w = crate::column_rows::tile_width_for_width(config.side_rect.width());
    let toolbar_h = if config.carve_toolbar {
        crate::chart_item::ChartItem::header_height(&charts.doc, ui, config.from_x + tile_w, mode)
    } else {
        0.0
    };
    let list_area = egui::Rect::from_min_max(
        egui::pos2(
            config.side_rect.left(),
            (config.side_rect.top() + toolbar_h).min(config.side_rect.bottom()),
        ),
        config.side_rect.max,
    );
    let columns = columns_pane_profiles(&charts.doc, config.skip, config.table);
    let order = crate::column_order::ordered(&columns.profiles, sort);
    let reach = crate::column_list::list_scroll_reach(
        list_area.size(),
        &columns.profiles,
        &order,
        open_columns,
    );
    advance_pane_scroll(ui, config.side_rect, reach, &mut charts.doc, side_scroll);
    let mut plan = crate::column_list::plan_list_layout(
        list_area,
        &columns.profiles,
        &order,
        open_columns,
        *side_scroll,
    );
    plan.examples = crate::column_list::shows_examples_in(ui.ctx(), plan.heading_rect);
    let (rehomed, placements) =
        list_rehomed_and_placements(&charts.doc, config.has_hero, &columns.tile_indices, &plan);
    charts.doc.set_plot_placements(placements);
    if charts.doc.set_column_stack(config.stack_columns) {
        ui.ctx().request_repaint();
    }
    if charts
        .doc
        .sync_grid_scales(Some((scale, config.skip, config.table)))
    {
        ui.ctx().request_repaint();
    }
    draw_list_columns_pane(
        ui,
        ColumnsPlace {
            first_body: config.first_body,
            laid_min: config.laid_min,
            laid_clip: config.laid_clip,
            pane_area: list_area,
            from_x: config.from_x,
            hero_w: config.hero_w,
            scroll: *side_scroll,
        },
        charts,
        PaneContext {
            ws,
            mode,
            focused,
            requests,
            affordances,
        },
        item,
        choices,
        PreparedList {
            columns: &columns,
            plan: &plan,
            rehomed,
            open_columns,
            brush_enabled: true,
        },
    )
}

/// Number of rows shown in the transposed grid for `table` (or `tile_columns`
/// when unprofiled), excluding an unpaired hero column when `skip == 1`.
pub(super) fn transposed_row_count(
    tile_columns: &[crate::one_step::ColumnFacts],
    table: &[brightfield_engine::ColumnProfile],
    skip: usize,
) -> usize {
    if table.is_empty() {
        return tile_columns.len().saturating_sub(skip);
    }
    let hero_col = (skip == 1)
        .then(|| {
            tile_columns
                .first()
                .filter(|c| c.paired.is_none())
                .map(|c| c.column.as_str())
        })
        .flatten();
    match hero_col {
        Some(hero) => table.iter().filter(|p| p.name != hero).count(),
        None => table.len(),
    }
}

pub(super) struct PaneColumns {
    pub(super) profiles: Vec<brightfield_engine::ColumnProfile>,
    pub(super) tile_indices: Vec<Option<usize>>,
    /// 1-based sequence index in the source table for each profile.
    source_indices: Vec<usize>,
}

/// A column list ready to draw: its columns, where its lines go, and what the
/// reader has done to it.
pub(super) struct PreparedList<'a> {
    pub(super) columns: &'a PaneColumns,
    pub(super) plan: &'a crate::column_list::ListPlan,
    pub(super) rehomed: Vec<Option<egui::Rect>>,
    /// The names of the columns whose lines are open.
    pub(super) open_columns: &'a mut std::collections::BTreeSet<String>,
    /// Whether a closed line's tile is the page's live one, which a brush
    /// can reach, or a still picture of it.
    pub(super) brush_enabled: bool,
}

pub(super) fn wide_hero_placements_for(
    doc: &ChartDoc,
    has_hero: bool,
) -> Option<Vec<crate::pipeline::PlotPlacement>> {
    if !doc.supports_plot_placements() {
        return None;
    }
    crate::pipeline::wide_hero_placements(doc.tile_columns().len(), has_hero)
}

pub(super) fn columns_pane_profiles(
    doc: &ChartDoc,
    skip: usize,
    table: &[brightfield_engine::ColumnProfile],
) -> PaneColumns {
    let tiles = doc.tile_columns();
    if table.is_empty() {
        let paired_hero = tiles.first().is_some_and(|c| c.paired.is_some());
        let cap = tiles.len().saturating_sub(skip);
        let mut profiles = Vec::with_capacity(cap);
        let mut tile_indices = Vec::with_capacity(cap);
        let mut source_indices = Vec::with_capacity(cap);
        for (i, col) in tiles.iter().enumerate().skip(skip) {
            profiles.push(fallback_profile(col));
            tile_indices.push(Some(i));
            // A paired hero at plot 0 shares source columns with following tiles;
            // an unpaired hero consumes its own source slot ahead of later tiles.
            let seq = if skip == 1 && paired_hero { i } else { i + 1 };
            source_indices.push(seq);
        }
        return PaneColumns {
            profiles,
            tile_indices,
            source_indices,
        };
    }

    let hero_col = (skip == 1)
        .then(|| {
            tiles
                .first()
                .filter(|c| c.paired.is_none())
                .map(|c| c.column.as_str())
        })
        .flatten();
    let mut tile_by_col: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::with_capacity(tiles.len().saturating_sub(skip));
    for (i, c) in tiles.iter().enumerate().skip(skip) {
        tile_by_col.entry(c.column.as_str()).or_insert(i);
    }
    let mut profiles = Vec::with_capacity(table.len());
    let mut tile_indices = Vec::with_capacity(table.len());
    let mut source_indices = Vec::with_capacity(table.len());
    for (source_pos, profile) in table.iter().enumerate() {
        if hero_col.is_some_and(|h| h == profile.name) {
            continue;
        }
        profiles.push(profile.clone());
        tile_indices.push(tile_by_col.get(profile.name.as_str()).copied());
        source_indices.push(source_pos + 1);
    }
    PaneColumns {
        profiles,
        tile_indices,
        source_indices,
    }
}

pub(super) struct PreparedColumnMeta<'a> {
    heading: Option<String>,
    pub(super) glyph: crate::type_glyph::Glyph,
    pub(super) is_histogram: bool,
    divisor: f64,
    omission: Option<&'a str>,
}

fn histogram_x_scale(
    plot: Option<&crate::pipeline::PlotHandle>,
    is_histogram: bool,
) -> Option<&brightfield_render::scale::Scale> {
    is_histogram
        .then(|| plot.and_then(|p| p.scales.get(brightfield_render::channel::Channel::X)))
        .flatten()
}

fn column_meta_facts<'a>(
    tile_idx: Option<usize>,
    tile_columns: &'a [crate::one_step::ColumnFacts],
    facts_map: &'a crate::column_header::ColumnBandFacts,
    name: &str,
) -> Option<&'a crate::one_step::ColumnFacts> {
    tile_idx
        .and_then(|idx| tile_columns.get(idx))
        .or_else(|| facts_map.get(name))
}

fn prepare_column_meta<'a>(
    profile: &brightfield_engine::ColumnProfile,
    tile_idx: Option<usize>,
    facts: Option<&'a crate::one_step::ColumnFacts>,
    catalogue: Option<&brightfield_engine::semantic::SchemaCatalogue>,
) -> PreparedColumnMeta<'a> {
    let coordinate = facts.is_some_and(|f| f.coordinate);
    let glyph = match catalogue {
        Some(_) => crate::type_glyph::glyph_for(
            &profile.semantic,
            &profile.type_name,
            catalogue,
            coordinate,
        ),
        None => {
            let label = match &profile.semantic {
                brightfield_engine::SemanticType::Labelled { label, .. } => Some(label.as_str()),
                _ => None,
            };
            crate::type_glyph::glyph_for_resolved(
                label,
                facts.and_then(|f| f.icon.as_deref()),
                &profile.type_name,
                coordinate,
            )
        }
    };
    PreparedColumnMeta {
        heading: facts.map(crate::one_step::ColumnFacts::header_name),
        glyph,
        is_histogram: facts
            .and_then(|f| f.tile.as_deref())
            .is_some_and(|t| t == crate::chart_kinds::BINNED_HISTOGRAM.as_str()),
        divisor: facts
            .and_then(|f| f.representation.scale.as_ref())
            .map_or(1.0, |s| s.divisor),
        omission: if tile_idx.is_none() {
            Some(facts.map_or("no tile", |f| f.because.as_str()))
        } else {
            None
        },
    }
}

fn build_list_placements(
    plot_len: usize,
    has_hero: bool,
    tile_indices: &[Option<usize>],
    plan: &crate::column_list::ListPlan,
) -> (Vec<Option<egui::Rect>>, Vec<crate::pipeline::PlotPlacement>) {
    let mut rehomed = vec![None; plot_len];
    let mut placements = vec![crate::pipeline::PlotPlacement::Skip; plot_len];
    if has_hero && plot_len > 0 {
        placements[0] = crate::pipeline::PlotPlacement::Hero;
    }
    for item in &plan.items {
        let Some(Some(plot_idx)) = tile_indices.get(item.column_index).copied() else {
            continue;
        };
        if plot_idx >= plot_len {
            continue;
        }
        let target = if item.open {
            item.open_row_visible
                .then_some(item.open_tile_rect)
                .flatten()
                .map(|r| (r, crate::pipeline::PlotAppearance::Full))
        } else {
            // While the list shows example values, a closed line's sparkline
            // slot holds text, so its tile is placed nowhere.
            (item.line_visible && !plan.examples)
                .then_some((item.slots.spark, crate::pipeline::PlotAppearance::Sparkline))
        };
        if let Some((target_rect, appearance)) =
            target.filter(|(r, _)| r.width() >= 1.0 && r.height() >= 1.0)
        {
            rehomed[plot_idx] = Some(target_rect);
            placements[plot_idx] = crate::pipeline::PlotPlacement::Tile {
                width: target_rect.width(),
                height: target_rect.height(),
                appearance,
            };
        }
    }
    (rehomed, placements)
}

pub(super) fn list_rehomed_and_placements(
    doc: &ChartDoc,
    has_hero: bool,
    tile_indices: &[Option<usize>],
    plan: &crate::column_list::ListPlan,
) -> (
    Vec<Option<egui::Rect>>,
    Option<Vec<crate::pipeline::PlotPlacement>>,
) {
    let plot_len = doc.composed.plots.len().max(doc.tile_columns().len());
    let (rehomed, placements) = build_list_placements(plot_len, has_hero, tile_indices, plan);
    (
        rehomed,
        doc.supports_plot_placements().then_some(placements),
    )
}

pub(super) fn build_charts_placements(
    doc: &ChartDoc,
    has_hero: bool,
    tile_indices: &[Option<usize>],
    order: &[usize],
    rows_area: egui::Rect,
    scroll: f32,
) -> Option<Vec<crate::pipeline::PlotPlacement>> {
    if !doc.supports_plot_placements() {
        return None;
    }
    let plot_len = doc.tile_columns().len();
    if plot_len <= crate::pipeline::WIDE_GRID_TILE_LIMIT {
        return None;
    }
    let row_w = rows_area.width();
    let row_h = crate::column_rows::row_height_for_width(row_w);
    let mut placements = vec![crate::pipeline::PlotPlacement::Skip; plot_len];
    if has_hero && plot_len > 0 {
        placements[0] = crate::pipeline::PlotPlacement::Hero;
    }
    for (pos, &col_idx) in order.iter().enumerate() {
        let Some(Some(plot_idx)) = tile_indices.get(col_idx).copied() else {
            continue;
        };
        if plot_idx >= plot_len {
            continue;
        }
        #[allow(clippy::cast_precision_loss)]
        let row_top = rows_area.top() + pos as f32 * row_h - scroll;
        let row_rect = egui::Rect::from_min_size(
            egui::pos2(rows_area.left(), row_top),
            egui::vec2(row_w, row_h),
        );
        if row_rect.intersects(rows_area) {
            let tile = crate::column_rows::row_slots(row_rect).tile;
            if tile.width() >= 1.0 && tile.height() >= 1.0 {
                placements[plot_idx] = crate::pipeline::PlotPlacement::Tile {
                    width: tile.width(),
                    height: tile.height(),
                    appearance: crate::pipeline::PlotAppearance::Full,
                };
            }
        }
    }
    Some(placements)
}

/// Where a columns view lays the page out and draws its columns.
pub(super) struct ColumnsPlace {
    /// The pane the page's first view fills, or an empty rect when the page
    /// has no first view on screen.
    pub(super) first_body: egui::Rect,
    /// Where the box the page is laid out in starts.
    pub(super) laid_min: egui::Pos2,
    /// What the page may paint inside.
    pub(super) laid_clip: egui::Rect,
    /// The area the columns are drawn in.
    pub(super) pane_area: egui::Rect,
    /// The page-local x the column tiles start at.
    pub(super) from_x: f32,
    /// The width the page's hero is declared at.
    pub(super) hero_w: f32,
    /// How far the columns have scrolled, in points.
    pub(super) scroll: f32,
}

/// Shared columns-view list painter for both the split dashboard's grid pane and
/// the navigator spine's grid view.
pub(super) fn draw_list_columns_pane(
    ui: &mut egui::Ui,
    place: ColumnsPlace,
    charts: &mut ChartView,
    context: PaneContext<'_>,
    item: ItemId,
    choices: GridChoices,
    prepared_list: PreparedList<'_>,
) -> Option<crate::app::GridSort> {
    let ColumnsPlace {
        first_body,
        laid_min,
        laid_clip,
        pane_area,
        from_x,
        hero_w,
        scroll,
    } = place;
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    let GridChoices { scale, sort, .. } = choices;
    let PreparedList {
        columns,
        plan,
        rehomed,
        open_columns,
        brush_enabled,
    } = prepared_list;
    let profiles = &columns.profiles;
    let tile_indices = &columns.tile_indices;
    let source_indices = &columns.source_indices;

    let tile_w = crate::column_rows::tile_width_for_width(plan.list_area.width());
    charts.doc.set_page_widths(hero_w, tile_w);
    charts.doc.rehomed_plots = rehomed;
    charts.doc.pane_views = Some(crate::app::PaneViews {
        first: first_body,
        second: plan.list_area,
        by: scroll,
        from_x,
        split: crate::app::PaneSplit::Rehomed { lead: 0.0 },
    });
    let laid_h = if !first_body.is_positive() {
        (pane_area.max.y - laid_min.y).max(1.0)
    } else {
        first_body.height()
    };
    let laid = egui::Rect::from_min_size(laid_min, egui::vec2(from_x + tile_w, laid_h));
    draw_chart_body(
        ui,
        laid,
        laid_clip,
        charts,
        PaneContext {
            ws,
            mode,
            focused,
            requests,
            affordances,
        },
        item,
    );

    let facts_map = charts.doc.column_facts();
    let tile_columns = charts.doc.tile_columns();
    let catalogue = charts.doc.catalogue();
    let prepared: Vec<PreparedColumnMeta<'_>> = profiles
        .iter()
        .zip(tile_indices)
        .map(|(profile, &tile_idx)| {
            let facts = column_meta_facts(tile_idx, tile_columns, &facts_map, &profile.name);
            prepare_column_meta(profile, tile_idx, facts, catalogue)
        })
        .collect();
    let mut tile_index = crate::column_list::TileIndex::new();
    for (((profile, &tile_idx), &source_idx), meta) in profiles
        .iter()
        .zip(tile_indices)
        .zip(source_indices)
        .zip(&prepared)
    {
        let plot = tile_idx.and_then(|idx| charts.doc.composed.plots.get(idx));
        #[allow(clippy::cast_possible_truncation)]
        let plot_x_start = plot.map(|p| p.layout.plot_x_start() as f32);
        tile_index.insert(
            profile.name.as_str(),
            crate::column_list::TileEntry {
                source_index: Some(source_idx),
                plot_index: tile_idx,
                heading: meta.heading.as_deref(),
                glyph: Some(meta.glyph),
                is_histogram: meta.is_histogram,
                plot_x_scale: histogram_x_scale(plot, meta.is_histogram),
                plot_x_start,
                divisor: meta.divisor,
                omission: meta.omission,
                static_bars: false,
            },
        );
    }

    let open_before = open_columns.clone();
    let list_draw = crate::column_list::draw_column_list_planned(
        ui,
        plan,
        &crate::column_list::ColumnListView {
            columns: profiles,
            tiles: &tile_index,
            sort,
            scale,
            brush_enabled,
            mode,
        },
        open_columns,
    );
    let glyphs: Vec<crate::type_glyph::Glyph> = prepared.iter().map(|m| m.glyph).collect();
    record_column_list_draw(
        ui,
        &mut charts.doc,
        ColumnListPainted {
            profiles,
            tile_indices,
            glyphs: &glyphs,
            list_area: plan.list_area,
            sort,
            open_columns,
            open_before: &open_before,
            list_draw,
        },
        mode,
    )
}

/// A column list as it was painted this frame, for [`record_column_list_draw`].
struct ColumnListPainted<'a> {
    /// The profiles of the columns listed.
    profiles: &'a [brightfield_engine::ColumnProfile],
    /// The plot each column's tile is, where it has one.
    tile_indices: &'a [Option<usize>],
    /// Each column's type glyph.
    glyphs: &'a [crate::type_glyph::Glyph],
    /// The area the list was drawn in.
    list_area: egui::Rect,
    /// The order the list was drawn in.
    sort: crate::app::GridSort,
    /// The columns open once the list had drawn.
    open_columns: &'a std::collections::BTreeSet<String>,
    /// The columns open before it drew.
    open_before: &'a std::collections::BTreeSet<String>,
    /// What the list drew, and what was clicked in it.
    list_draw: crate::column_list::ListDraw,
}

/// Record painted list geometry, heading strip, open rows, and bands on `doc`.
fn record_column_list_draw(
    ui: &egui::Ui,
    doc: &mut ChartDoc,
    painted: ColumnListPainted<'_>,
    mode: Mode,
) -> Option<crate::app::GridSort> {
    let ColumnListPainted {
        profiles,
        tile_indices,
        glyphs,
        list_area,
        sort,
        open_columns,
        open_before,
        list_draw,
    } = painted;
    if *open_columns != *open_before {
        ui.ctx().request_repaint();
    }
    let profile_idx_by_name: std::collections::HashMap<&str, usize> = profiles
        .iter()
        .enumerate()
        .map(|(idx, p)| (p.name.as_str(), idx))
        .collect();
    let frame =
        crate::column_header::column_header_frame(crate::column_header::GridDensity::Row, mode);
    let mut drawn_bands = Vec::with_capacity(list_draw.drawn.lines.len());
    for line in &list_draw.drawn.lines {
        let Some(&idx) = profile_idx_by_name.get(line.column.as_str()) else {
            continue;
        };
        let profile = &profiles[idx];
        let tile_idx = tile_indices.get(idx).copied().flatten().unwrap_or(idx);
        let glyph = glyphs.get(idx).copied().unwrap_or(line.glyph);
        drawn_bands.push(band_drawn_of_list_line(
            tile_idx, profile, glyph, list_area, &frame, line,
        ));
    }
    doc.column_heading_strip = Some(list_draw.drawn.heading.clone());
    doc.transposed_rows = drawn_bands;
    doc.column_rows_drawn.clone_from(&list_draw.drawn.open_rows);
    doc.column_list_drawn = Some(list_draw.drawn);
    list_draw
        .outcome
        .clicked_sort
        .map(|field| crate::column_order::clicked(sort, field))
}

/// Paint a non-brushing column list backed by static preview bars from `table`.
fn draw_preview_column_list(
    ui: &mut egui::Ui,
    scroll_hit_rect: egui::Rect,
    list_rect: egui::Rect,
    table: &PreviewTableProfile,
    doc: &mut ChartDoc,
    view: GridViewState<'_>,
    mode: Mode,
) -> Option<crate::app::GridSort> {
    let GridViewState {
        choices,
        scroll,
        open_columns,
    } = view;
    let GridChoices { scale, sort, .. } = choices;
    let profiles = &table.profiles;
    let meta = &table.meta;
    let order = crate::column_order::ordered(profiles, sort);
    let reach =
        crate::column_list::list_scroll_reach(list_rect.size(), profiles, &order, open_columns);
    advance_pane_scroll(ui, scroll_hit_rect, reach, doc, scroll);
    let mut plan =
        crate::column_list::plan_list_layout(list_rect, profiles, &order, open_columns, *scroll);
    plan.examples = crate::column_list::shows_examples_in(ui.ctx(), plan.heading_rect);
    let mut tile_index = crate::column_list::TileIndex::new();
    let mut glyphs = Vec::with_capacity(profiles.len());
    let mut tile_indices = Vec::with_capacity(profiles.len());
    for (idx, (profile, col_meta)) in profiles.iter().zip(meta.iter()).enumerate() {
        tile_indices.push(None);
        glyphs.push(col_meta.glyph);
        tile_index.insert(
            profile.name.as_str(),
            crate::column_list::TileEntry {
                source_index: Some(idx + 1),
                plot_index: None,
                heading: None,
                glyph: Some(col_meta.glyph),
                is_histogram: col_meta.is_histogram,
                plot_x_scale: None,
                plot_x_start: Some(spacing::SPACE_2),
                divisor: 1.0,
                omission: col_meta.omission.as_deref(),
                static_bars: true,
            },
        );
    }
    let open_before = open_columns.clone();
    let list_draw = crate::column_list::draw_column_list_planned(
        ui,
        &plan,
        &crate::column_list::ColumnListView {
            columns: profiles,
            tiles: &tile_index,
            sort,
            scale,
            brush_enabled: false,
            mode,
        },
        open_columns,
    );
    record_column_list_draw(
        ui,
        doc,
        ColumnListPainted {
            profiles,
            tile_indices: &tile_indices,
            glyphs: &glyphs,
            list_area: plan.list_area,
            sort,
            open_columns,
            open_before: &open_before,
            list_draw,
        },
        mode,
    )
}

/// Carve and paint the chart rows' sortable heading strip, returning `(rows_area, picked_sort, effective_sort)`.
fn prepare_chart_rows_heading(
    ui: &mut egui::Ui,
    pane_area: egui::Rect,
    sort: crate::app::GridSort,
    mode: Mode,
    doc: &mut ChartDoc,
) -> (
    egui::Rect,
    Option<crate::app::GridSort>,
    crate::app::GridSort,
) {
    let heading_h = crate::column_rows::HEADING_HEIGHT.min(pane_area.height().max(0.0));
    let heading_rect = egui::Rect::from_min_size(
        pane_area.min,
        egui::vec2(pane_area.width().max(0.0), heading_h),
    );
    let rows_area = egui::Rect::from_min_max(
        egui::pos2(pane_area.left(), heading_rect.bottom()),
        egui::pos2(
            pane_area.right().max(pane_area.left()),
            pane_area.bottom().max(heading_rect.bottom()),
        ),
    );
    let (heading_drawn, clicked_field) = crate::column_rows::draw_heading_strip_recorded(
        ui,
        heading_rect,
        &crate::column_rows::SORT_FIELDS,
        sort,
        mode,
    );
    doc.column_heading_strip = Some(heading_drawn);
    let picked_sort = clicked_field.map(|field| crate::column_order::clicked(sort, field));
    let effective_sort = picked_sort.unwrap_or(sort);
    (rows_area, picked_sort, effective_sort)
}

/// Per-column inputs for painting a chart row in [`paint_chart_rows_list`].
struct ChartRowSpec<'a> {
    column_band_index: usize,
    profile: &'a brightfield_engine::ColumnProfile,
    heading: Option<String>,
    glyph: crate::type_glyph::Glyph,
    is_histogram: bool,
    has_tile_or_bars: bool,
    plot_x_scale: Option<&'a brightfield_render::scale::Scale>,
    plot_x_start: Option<f32>,
    divisor: f64,
    omission: Option<&'a str>,
    static_bars: bool,
}

/// Which chart rows [`paint_chart_rows_list`] paints, and where.
struct ChartRowsPlan<'a> {
    /// The area the rows are drawn and clipped in.
    rows_area: egui::Rect,
    /// The columns in the order their rows are drawn.
    order: &'a [usize],
    /// The rect of each row, in that order.
    row_rects: &'a [egui::Rect],
    /// Whether a row outside the area is left unpainted.
    cull_offscreen: bool,
}

/// Paint visible chart rows in `order` and return `(transposed_rows, column_rows_drawn)`.
fn paint_chart_rows_list<'a>(
    ui: &mut egui::Ui,
    rows: ChartRowsPlan<'_>,
    scale: crate::app::GridScale,
    mode: Mode,
    spec_of: impl Fn(usize) -> ChartRowSpec<'a>,
) -> (
    Vec<crate::column_header::ColumnBandDrawn>,
    Vec<crate::column_rows::ChartRowDrawn>,
) {
    let ChartRowsPlan {
        rows_area,
        order,
        row_rects,
        cull_offscreen,
    } = rows;
    let frame =
        crate::column_header::column_header_frame(crate::column_header::GridDensity::Row, mode);
    let mut drawn_bands = Vec::with_capacity(order.len());
    let mut drawn_rows = Vec::with_capacity(order.len());
    let mut rows_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rows_area)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    rows_ui.shrink_clip_rect(rows_area);
    let row_clip = rows_ui.clip_rect();
    for (&col_idx, &row_rect) in order.iter().zip(row_rects) {
        if cull_offscreen && !row_rect.intersects(rows_area) {
            continue;
        }
        let spec = spec_of(col_idx);
        let resolved = if spec.has_tile_or_bars && spec.is_histogram {
            crate::grid_scale::resolve(scale, spec.profile.moments.as_ref())
        } else {
            crate::grid_scale::Resolved {
                scale: brightfield_spec::layout::ScaleType::Linear,
                note: None,
            }
        };
        let mut tile_rect_out = egui::Rect::NOTHING;
        let row_ctx = crate::column_rows::ChartRowContext {
            column: spec.profile,
            heading: spec.heading.as_deref(),
            glyph: spec.glyph,
            resolved: &resolved,
            plot_x_scale: spec.plot_x_scale,
            plot_x_start: spec.plot_x_start,
            divisor: spec.divisor,
            omission: spec.omission,
            static_bars: spec.static_bars,
        };
        let row_drawn = crate::column_rows::draw_chart_row_with(
            &mut rows_ui,
            row_rect,
            &row_ctx,
            &mut tile_rect_out,
            mode,
        );
        drawn_bands.push(band_drawn_of_receipt(
            ReceiptColumn {
                column_index: spec.column_band_index,
                name: &spec.profile.name,
                profile: spec.profile,
                glyph: spec.glyph,
            },
            row_drawn.receipt_rect,
            row_clip,
            &frame,
            &row_drawn.receipt,
        ));
        drawn_rows.push(row_drawn);
    }
    (drawn_bands, drawn_rows)
}

/// Shared columns-view chart-row painter for both the split dashboard's grid
/// pane and the navigator spine's grid view.
pub(super) fn draw_charts_columns_pane(
    ui: &mut egui::Ui,
    place: ColumnsPlace,
    charts: &mut ChartView,
    context: PaneContext<'_>,
    item: ItemId,
    choices: GridChoices,
    columns: &PaneColumns,
) -> Option<crate::app::GridSort> {
    let ColumnsPlace {
        first_body,
        laid_min,
        laid_clip,
        pane_area,
        from_x,
        hero_w,
        scroll,
    } = place;
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    let GridChoices { scale, sort, .. } = choices;
    let (rows_area, picked_sort, effective_sort) =
        prepare_chart_rows_heading(ui, pane_area, sort, mode, &mut charts.doc);

    let profiles = &columns.profiles;
    let tile_indices = &columns.tile_indices;
    let order = crate::column_order::ordered(profiles, effective_sort);
    let row_w = rows_area.width();
    let row_h = crate::column_rows::row_height_for_width(row_w);
    let tile_w = crate::column_rows::tile_width_for_width(row_w);
    let lead_w = if row_w < crate::receipt::RECEIPT_WIDTH + crate::column_rows::MIN_TILE_WIDTH {
        0.0
    } else {
        crate::receipt::RECEIPT_WIDTH
    };

    let plot_len = charts
        .doc
        .composed
        .plots
        .len()
        .max(charts.doc.tile_columns().len());
    let wide_table = charts.doc.supports_plot_placements()
        && charts.doc.tile_columns().len() > crate::pipeline::WIDE_GRID_TILE_LIMIT;
    let mut rehomed = vec![None; plot_len];
    let mut row_rects = Vec::with_capacity(order.len());
    for (pos, &col_idx) in order.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let row_top = rows_area.top() + pos as f32 * row_h - scroll;
        let row_rect = egui::Rect::from_min_size(
            egui::pos2(rows_area.left(), row_top),
            egui::vec2(row_w, row_h),
        );
        if !wide_table || row_rect.intersects(rows_area) {
            let slots = crate::column_rows::row_slots(row_rect);
            if let Some(plot_idx) = tile_indices[col_idx] {
                if plot_idx < rehomed.len() {
                    rehomed[plot_idx] = Some(slots.tile);
                }
            }
        }
        row_rects.push(row_rect);
    }

    charts.doc.set_page_widths(hero_w, tile_w);
    charts.doc.rehomed_plots = rehomed;
    charts.doc.pane_views = Some(crate::app::PaneViews {
        first: first_body,
        second: rows_area,
        by: scroll,
        from_x,
        split: crate::app::PaneSplit::Rehomed { lead: lead_w },
    });
    let laid_h = if !first_body.is_positive() {
        (pane_area.max.y - laid_min.y).max(1.0)
    } else {
        first_body.height()
    };
    let laid = egui::Rect::from_min_size(laid_min, egui::vec2(from_x + tile_w, laid_h));
    draw_chart_body(
        ui,
        laid,
        laid_clip,
        charts,
        PaneContext {
            ws,
            mode,
            focused,
            requests,
            affordances,
        },
        item,
    );

    let (drawn_bands, drawn_rows) = {
        let facts_map = charts.doc.column_facts();
        let tile_columns = charts.doc.tile_columns();
        let catalogue = charts.doc.catalogue();
        let plots = &charts.doc.composed.plots;
        paint_chart_rows_list(
            ui,
            ChartRowsPlan {
                rows_area,
                order: &order,
                row_rects: &row_rects,
                cull_offscreen: wide_table,
            },
            scale,
            mode,
            |col_idx| {
                let profile = &profiles[col_idx];
                let tile_idx = tile_indices[col_idx];
                let facts = column_meta_facts(tile_idx, tile_columns, &facts_map, &profile.name);
                let meta = prepare_column_meta(profile, tile_idx, facts, catalogue);
                let plot = tile_idx.and_then(|idx| plots.get(idx));
                let plot_x_scale = histogram_x_scale(plot, meta.is_histogram);
                #[allow(clippy::cast_possible_truncation)]
                let plot_x_start = plot.map(|p| p.layout.plot_x_start() as f32);
                ChartRowSpec {
                    column_band_index: tile_idx.unwrap_or(0),
                    profile,
                    heading: meta.heading,
                    glyph: meta.glyph,
                    is_histogram: meta.is_histogram,
                    has_tile_or_bars: tile_idx.is_some(),
                    plot_x_scale,
                    plot_x_start,
                    divisor: meta.divisor,
                    omission: meta.omission,
                    static_bars: false,
                }
            },
        )
    };
    charts.doc.transposed_rows = drawn_bands;
    charts.doc.column_rows_drawn = drawn_rows;
    picked_sort
}

/// Outcomes returned by [`draw_preview_columns_pane`].
pub(super) struct PreviewColumnsOutcome {
    pub(super) panes: CanvasPanes,
    pub(super) picked_layout: Option<crate::app::GridLayout>,
    pub(super) picked_scale: Option<crate::app::GridScale>,
    pub(super) picked_sort: Option<crate::app::GridSort>,
    pub(super) quarantine_badge: Option<QuarantineBadgeDrawn>,
    pub(super) quarantine_clicked: Option<brightfield_protocol::graph::AssetId>,
}

/// Optional preview profile source and quarantine header control for
/// [`draw_preview_columns_pane`].
pub(super) struct PreviewColumnsInput<'a> {
    pub(super) preview_source: Option<&'a (ProfileKey, crate::typed_sql::TypedSource)>,
    pub(super) quarantine: Option<&'a QuarantineHeaderControl>,
}

/// Draw an unrun step's column list or chart rows from its preview profile
/// without crossfilter brushing, alongside [`UNRUN_BRUSH_NOTICE`].
pub(super) fn draw_preview_columns_pane(
    ui: &mut egui::Ui,
    frame: GridPaneFrame<'_, '_>,
    charts: &mut ChartView,
    mode: Mode,
    view: GridViewState<'_>,
    input: PreviewColumnsInput<'_>,
    requests: &mut Vec<Request>,
) -> PreviewColumnsOutcome {
    let PreviewColumnsInput {
        preview_source,
        quarantine,
    } = input;
    let GridPaneFrame {
        rect: body,
        title,
        head,
    } = frame;
    let GridViewState {
        choices,
        scroll,
        open_columns,
    } = view;
    let GridChoices {
        layout,
        scale,
        sort,
    } = choices;
    let switches_reserve = f32::from(grid_trailing_reserve(ui, head.as_deref(), true));
    let badge_reserve = quarantine_header_width(ui, quarantine);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let reserve_pts = (switches_reserve + badge_reserve)
        .clamp(0.0, f32::from(u16::MAX))
        .ceil() as u16;
    let subject = Subject::new(
        title.to_string(),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    )
    .with_trailing_reserve(reserve_pts);
    let (grid_body, grid_right, grid_size_note) =
        grid_pane_body(ui, body, subject, head, requests, mode);

    charts.doc.grid_density = None;
    charts.doc.set_min_page_height(0.0);
    charts.doc.set_column_tile_height(None);
    clear_live_chart_surface(&mut charts.doc);

    let (notice_band, pane_area) = split_unrun_notice_band(grid_body);
    draw_unrun_brush_notice(ui, notice_band, mode);

    let read = match preview_source {
        Some((key, source)) => charts.column_profiles.read_profiles(
            key.clone(),
            source,
            &charts.doc.preview_hooks().beside_the_grid(),
            true,
            Some(ui.ctx().clone()),
        ),
        None => PreviewProfilesRead::Failed(PREVIEW_REQUIRES_DATA_FILE.to_string()),
    };

    let picked_sort = match read {
        PreviewProfilesRead::Reading => {
            draw_preview_pane_message(ui, pane_area, crate::data_grid::PREVIEW_READING, mode);
            charts.doc.wheel_taken = false;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(20));
            None
        }
        PreviewProfilesRead::Failed(why) => {
            charts.doc.wheel_taken = false;
            let mut inside = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(pane_area)
                    .layout(egui::Layout::top_down(egui::Align::Center)),
            );
            inside.shrink_clip_rect(pane_area);
            let empty = brightfield_workbench::subject::EmptyState::new(
                brightfield_workbench::subject::Icon("table"),
                "Preview columns unavailable",
                why,
            );
            chrome::empty_state(&mut inside, &empty, mode);
            None
        }
        PreviewProfilesRead::Read(table) => {
            if layout == crate::app::GridLayout::List {
                draw_preview_column_list(
                    ui,
                    pane_area,
                    pane_area,
                    &table,
                    &mut charts.doc,
                    GridViewState {
                        choices,
                        scroll,
                        open_columns,
                    },
                    mode,
                )
            } else {
                let reach = crate::column_rows::scroll_reach(
                    pane_area.width(),
                    pane_area.height(),
                    table.profiles.len(),
                );
                advance_pane_scroll(ui, pane_area, reach, &mut charts.doc, scroll);
                let (rows_area, picked_sort, effective_sort) =
                    prepare_chart_rows_heading(ui, pane_area, sort, mode, &mut charts.doc);
                let order = crate::column_order::ordered(&table.profiles, effective_sort);
                let row_w = rows_area.width();
                let row_h = crate::column_rows::row_height_for_width(row_w);
                let row_rects: Vec<egui::Rect> = (0..order.len())
                    .map(|pos| {
                        #[allow(clippy::cast_precision_loss)]
                        let row_top = rows_area.top() + pos as f32 * row_h - *scroll;
                        egui::Rect::from_min_size(
                            egui::pos2(rows_area.left(), row_top),
                            egui::vec2(row_w, row_h),
                        )
                    })
                    .collect();
                let wide_table = table.profiles.len() > crate::pipeline::WIDE_GRID_TILE_LIMIT;
                let (drawn_bands, drawn_rows) = paint_chart_rows_list(
                    ui,
                    ChartRowsPlan {
                        rows_area,
                        order: &order,
                        row_rects: &row_rects,
                        cull_offscreen: wide_table,
                    },
                    scale,
                    mode,
                    |col_idx| {
                        let profile = &table.profiles[col_idx];
                        let meta = &table.meta[col_idx];
                        ChartRowSpec {
                            column_band_index: col_idx,
                            profile,
                            heading: None,
                            glyph: meta.glyph,
                            is_histogram: meta.is_histogram,
                            has_tile_or_bars: meta.omission.is_none(),
                            plot_x_scale: None,
                            plot_x_start: Some(spacing::SPACE_2),
                            divisor: 1.0,
                            omission: meta.omission.as_deref(),
                            static_bars: meta.omission.is_none(),
                        }
                    },
                );
                charts.doc.transposed_rows = drawn_bands;
                charts.doc.column_rows_drawn = drawn_rows;
                picked_sort
            }
        }
    };

    let header = pane_header_of(body, grid_body);
    let room = grid_trailing_room(header, grid_right, grid_size_note);
    let (room, quarantine_badge, quarantine_clicked) =
        draw_quarantine_header_control(ui, room, quarantine, mode);
    let (picked_layout, picked_scale) =
        draw_grid_header_switches(ui, charts, room, layout, Some(scale), mode);
    PreviewColumnsOutcome {
        panes: CanvasPanes {
            panes: vec![CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect: body,
                header,
                body: grid_body,
            }],
            page: None,
            ..CanvasPanes::default()
        },
        picked_layout,
        picked_scale,
        picked_sort,
        quarantine_badge,
        quarantine_clicked,
    }
}

/// Draw the non-brushing preview column list along the trailing edge of a wide
/// unrun-step `Rows` grid pane.
pub(super) fn draw_preview_side_list_in_rows_pane(
    ui: &mut egui::Ui,
    side_rect: egui::Rect,
    key: &ProfileKey,
    source: &crate::typed_sql::TypedSource,
    charts: &mut ChartView,
    mode: Mode,
    view: GridViewState<'_>,
) -> Option<crate::app::GridSort> {
    let (notice_band, list_area) = split_unrun_notice_band(side_rect);
    draw_unrun_brush_notice(ui, notice_band, mode);

    match charts.column_profiles.read_profiles(
        key.clone(),
        source,
        &charts.doc.preview_hooks().beside_the_grid(),
        true,
        Some(ui.ctx().clone()),
    ) {
        PreviewProfilesRead::Reading => {
            draw_preview_pane_message(ui, list_area, crate::data_grid::PREVIEW_READING, mode);
            charts.doc.wheel_taken = false;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(20));
            None
        }
        PreviewProfilesRead::Failed(why) => {
            draw_preview_pane_message(ui, list_area, &why, mode);
            charts.doc.wheel_taken = false;
            None
        }
        PreviewProfilesRead::Read(table) => draw_preview_column_list(
            ui,
            side_rect,
            list_area,
            &table,
            &mut charts.doc,
            view,
            mode,
        ),
    }
}

/// The rows of the transposed grid: how far they have scrolled, the list
/// made ready for them, and which of its columns are open.
pub(super) struct TransposedRows<'a> {
    /// How far the rows have scrolled, in points.
    pub(super) scroll: f32,
    /// The list layout's columns and their order, where the caller has
    /// worked them out for this frame.
    pub(super) prepared_list: Option<(PaneColumns, Vec<usize>)>,
    /// The names of the columns whose lines are open in the list.
    pub(super) open_columns: &'a mut std::collections::BTreeSet<String>,
}

/// **The canvas with the grid transposed**: the hero pane, and beside it one
/// row per tiled column carrying that column's own histogram and the numbers
/// the full band states.
///
/// # One page, two panes, and the same two rects
///
/// The same composition the untransposed layout draws — one session, one
/// selection, one texture — read through a [`crate::app::PaneViews`] whose
/// second view is the grid pane rather than a clip nobody sees. The tiles
/// stand to the right of the hero on the page, as they do in the source the
/// generator emitted, and the second view puts that part of the page at the
/// grid pane's leading edge, past the row's numbers. So a row's histogram is
/// the tile: its brush, its ghost and its scale switch are the ones the
/// composition already holds, moved, and nothing about them is
/// re-implemented here.
///
/// The two panes are [`canvas_pane_rects`]' two rects, the ones the other
/// layout draws in. Throwing the switch moves no edge.
///
/// # What the page is asked for
///
/// Two numbers, both written before the body is drawn because
/// [`crate::app::ChartDoc::reflow_to`] reads them on its way past. The hero is
/// declared as wide as the hero pane; each tile is declared as wide as
/// [`crate::column_rows::tile_width_for_width`] leaves beside
/// [`crate::receipt::RECEIPT_WIDTH`] (or the full row width when narrow). The
/// box offered is the hero, the gutter, and that tile width together.
///
/// The box is **wider than the hero pane**, and the clip is not: the page
/// reaches past the hero pane's right edge by a row's worth of histogram,
/// which is the part the pane beside it draws. `clip` is the two panes'
/// union, so nothing is painted outside them however wide the box is.
pub(super) fn draw_transposed_pane_group(
    ui: &mut egui::Ui,
    group: CanvasGroup<'_, '_>,
    charts: &mut ChartView,
    context: PaneContext<'_>,
    choices: GridChoices,
    rows: TransposedRows<'_>,
) -> (
    CanvasPanes,
    Option<crate::app::GridLayout>,
    Option<crate::app::GridScale>,
    Option<crate::app::GridSort>,
) {
    let CanvasGroup {
        body,
        table,
        item,
        split,
        head,
        grid_head,
    } = group;
    let PaneContext {
        ws,
        mode,
        focused,
        requests,
        affordances,
    } = context;
    let GridChoices {
        layout,
        scale,
        sort,
    } = choices;
    let TransposedRows {
        scroll,
        prepared_list,
        open_columns,
    } = rows;
    let rects = canvas_pane_rects(body, split);
    let (map_rect, grid_rect) = (rects.hero, rects.grid);
    let hero = charts.doc.tile_columns().first().cloned();
    let map_subject = Subject::new(
        hero_pane_title(&charts.doc, hero.as_ref()),
        subject_icon(hero.as_ref()),
        brightfield_keys::BindingContext::Workspace,
    );
    let reserve_pts = grid_trailing_reserve(ui, grid_head.as_deref(), true);
    let grid_subject = Subject::new(
        grid_pane_title(&charts.doc),
        brightfield_workbench::subject::Icon("table"),
        brightfield_keys::BindingContext::Workspace,
    )
    .with_trailing_reserve(reserve_pts);
    let map_subject = head.apply(map_subject);
    let (hero_body, hero_head) = pane_body_drawn(ui, map_rect, &map_subject, mode);
    head.keep(hero_head, requests);
    let map_body = carve_shelf_band(ui, hero_body, charts, table, &map_subject.title, mode);
    // Framed before the page rather than after it, which is the opposite of
    // the untransposed layout's order and for the same reason: this pane draws
    // part of the page, so its fill and its header band have to be down before
    // the texture lands on them.
    let (grid_body, grid_right, grid_size_note) =
        grid_pane_body(ui, grid_rect, grid_subject, grid_head, requests, mode);

    let gutter = f32::from(u16::try_from(crate::dashboard::HERO_GUTTER).unwrap_or(u16::MAX));
    let from_x = map_body.width() + gutter;
    let picked_sort = if layout == crate::app::GridLayout::List {
        let (columns, order) = prepared_list.unwrap_or_else(|| {
            let columns = columns_pane_profiles(&charts.doc, 1, table);
            let order = crate::column_order::ordered(&columns.profiles, sort);
            (columns, order)
        });
        let mut plan = crate::column_list::plan_list_layout(
            grid_body,
            &columns.profiles,
            &order,
            open_columns,
            scroll,
        );
        plan.examples = crate::column_list::shows_examples_in(ui.ctx(), plan.heading_rect);
        let (rehomed, placements) =
            list_rehomed_and_placements(&charts.doc, true, &columns.tile_indices, &plan);
        charts.doc.set_plot_placements(placements);
        if charts.doc.sync_grid_scales(Some((scale, 1, table))) {
            ui.ctx().request_repaint();
        }
        draw_list_columns_pane(
            ui,
            ColumnsPlace {
                first_body: map_body,
                laid_min: map_body.min,
                laid_clip: map_body.union(grid_body),
                pane_area: grid_body,
                from_x,
                hero_w: map_body.width(),
                scroll,
            },
            charts,
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
            item,
            choices,
            PreparedList {
                columns: &columns,
                plan: &plan,
                rehomed,
                open_columns,
                brush_enabled: true,
            },
        )
    } else {
        let heading_h = crate::column_rows::HEADING_HEIGHT.min(grid_body.height());
        let rows_area = egui::Rect::from_min_max(
            egui::pos2(grid_body.left(), grid_body.top() + heading_h),
            grid_body.max,
        );
        let columns = columns_pane_profiles(&charts.doc, 1, table);
        let order = crate::column_order::ordered(&columns.profiles, sort);
        let charts_placements = build_charts_placements(
            &charts.doc,
            true,
            &columns.tile_indices,
            &order,
            rows_area,
            scroll,
        );
        charts.doc.set_plot_placements(charts_placements);
        if charts.doc.sync_grid_scales(Some((scale, 1, table))) {
            ui.ctx().request_repaint();
        }
        draw_charts_columns_pane(
            ui,
            ColumnsPlace {
                first_body: map_body,
                laid_min: map_body.min,
                laid_clip: map_body.union(grid_body),
                pane_area: grid_body,
                from_x,
                hero_w: map_body.width(),
                scroll,
            },
            charts,
            PaneContext {
                ws,
                mode,
                focused,
                requests,
                affordances,
            },
            item,
            choices,
            &columns,
        )
    };

    let grid_header = pane_header_of(grid_rect, grid_body);
    let room = grid_trailing_room(grid_header, grid_right, grid_size_note);
    let (picked, picked_scale) =
        draw_grid_header_switches(ui, charts, room, layout, Some(scale), mode);
    let panes = CanvasPanes {
        panes: vec![
            CanvasPane {
                name: "map",
                activity: crate::node_activity::NodeActivity::Chart,
                rect: map_rect,
                header: pane_header_of(map_rect, hero_body),
                body: map_body,
            },
            CanvasPane {
                name: "grid",
                activity: crate::node_activity::NodeActivity::Grid,
                rect: grid_rect,
                header: grid_header,
                body: grid_body,
            },
        ],
        // No table is drawn across, so there is no count of the columns that
        // fit in it to state. The switch stands at that end of the band
        // instead.
        rows_note: None,
        page: charts.doc.raster_rect,
        headers: Vec::new(),
    };
    (panes, picked, picked_scale, picked_sort)
}

fn fallback_profile(column: &crate::one_step::ColumnFacts) -> brightfield_engine::ColumnProfile {
    brightfield_engine::ColumnProfile {
        name: column.column.clone(),
        type_name: column.storage.clone(),
        non_null: column.rows.saturating_sub(column.nulls),
        nulls: column.nulls,
        distinct: column.moments.as_ref().map_or(0, |m| m.distinct),
        min: column.min.clone(),
        max: column.max.clone(),
        semantic: match &column.label {
            Some(label) => brightfield_engine::SemanticType::Labelled {
                label: label.clone(),
                confidence: 1.0,
                // The facts carry the invalid count, not the sample it was
                // read from, so it stands for a check of every value.
                check: if column.invalid > 0 {
                    brightfield_engine::semantic::ValueCheck::Checked {
                        checked: column.rows.saturating_sub(column.nulls),
                        failed: column.invalid,
                    }
                } else {
                    brightfield_engine::semantic::ValueCheck::NoConstraint
                },
            },
            None => brightfield_engine::SemanticType::NotAsked,
        },
        moments: column.moments.clone(),
        temporal: None,
        top: None,
        example: None,
        distinct_approximate: false,
        top_values: Vec::new(),
    }
}

type BandRangeAndStats = (
    Option<(String, String)>,
    Option<crate::column_header::BandStats>,
    String,
    bool,
);

fn band_stats_and_range(profile: &brightfield_engine::ColumnProfile) -> BandRangeAndStats {
    let lines = crate::receipt::receipt_lines(profile);
    let val = |label: &str| -> String {
        lines
            .iter()
            .find(|(k, _)| *k == label)
            .map_or_else(String::new, |(_, v)| v.clone())
    };
    let (lo, hi) = crate::receipt::range_text(profile);
    let range = (!lo.is_empty() || !hi.is_empty()).then_some((lo, hi));
    let stats = profile
        .moments
        .as_ref()
        .map(|moments| crate::column_header::BandStats {
            mean: moments.mean,
            mean_text: format!("mean {}", val("mean")),
            median: moments.median,
            median_text: format!("median {}", val("median")),
            sd: moments.sd,
            sd_text: format!("sd {}", val("sd")),
            distinct: moments.distinct,
            distinct_text: format!("{} distinct", val("distinct")),
        });
    let type_text = crate::receipt::type_label(profile).to_owned();
    let is_labelled = matches!(
        profile.semantic,
        brightfield_engine::SemanticType::Labelled { .. }
    );
    (range, stats, type_text, is_labelled)
}

/// The column a receipt was drawn for.
struct ReceiptColumn<'a> {
    /// The column's index, as its band records it.
    column_index: usize,
    /// The column's name.
    name: &'a str,
    /// The column's profile.
    profile: &'a brightfield_engine::ColumnProfile,
    /// The column's type glyph.
    glyph: crate::type_glyph::Glyph,
}

fn band_drawn_of_receipt(
    column: ReceiptColumn<'_>,
    cell: egui::Rect,
    clip: egui::Rect,
    frame: &crate::column_header::ColumnHeaderFrame,
    drawn: &crate::receipt::ReceiptDrawn,
) -> crate::column_header::ColumnBandDrawn {
    let ReceiptColumn {
        column_index,
        name,
        profile,
        glyph,
    } = column;
    let valid_rect = drawn
        .entries
        .iter()
        .find(|(label, ..)| *label == "valid")
        .map_or(egui::Rect::NOTHING, |(_, _, lrect, vrect)| {
            lrect.union(*vrect)
        });
    let (range, stats, type_text, is_labelled) = band_stats_and_range(profile);
    crate::column_header::ColumnBandDrawn {
        column: column_index,
        parts: crate::column_header::BandParts {
            name: drawn.name_rect.unwrap_or(egui::Rect::NOTHING),
            kind: drawn.type_rect,
            missing: valid_rect,
        },
        name: name.to_owned(),
        glyph: glyph.name().to_string(),
        density: frame.density,
        title: None,
        title_rect: None,
        icon: None,
        cell,
        clip,
        extent: crate::receipt::receipt_extent(),
        valid: crate::receipt::valid_values(profile),
        invalid: crate::receipt::invalid_values(profile),
        missing: profile.nulls,
        validity: valid_rect,
        segments: [egui::Rect::NOTHING; 3],
        count_text: format!("{} valid", crate::receipt::valid_share_text(profile)),
        rug: None,
        rug_alphas: Vec::new(),
        range,
        range_rects: drawn.range_rects,
        leaf: Some(type_text.clone()),
        storage: (!is_labelled).then_some(type_text),
        type_rects: None,
        bars: Vec::new(),
        stats,
        stacked: drawn.stacked,
        distinct: None,
        distinct_text: None,
        distinct_rect: None,
    }
}

fn band_drawn_of_list_line(
    column_index: usize,
    profile: &brightfield_engine::ColumnProfile,
    glyph: crate::type_glyph::Glyph,
    clip: egui::Rect,
    frame: &crate::column_header::ColumnHeaderFrame,
    line: &crate::column_list::ListLineDrawn,
) -> crate::column_header::ColumnBandDrawn {
    let (range, stats, type_text, is_labelled) = band_stats_and_range(profile);
    crate::column_header::ColumnBandDrawn {
        column: column_index,
        parts: crate::column_header::BandParts {
            name: line.name_rect,
            kind: Some(line.glyph_rect),
            missing: line.valid_rect,
        },
        name: profile.name.clone(),
        glyph: glyph.name().to_string(),
        density: frame.density,
        title: None,
        title_rect: None,
        icon: None,
        cell: line.line_rect,
        clip,
        extent: line.line_rect.height(),
        valid: crate::receipt::valid_values(profile),
        invalid: crate::receipt::invalid_values(profile),
        missing: profile.nulls,
        validity: line.valid_rect,
        segments: [egui::Rect::NOTHING; 3],
        count_text: format!("{} valid", line.valid_text),
        rug: None,
        rug_alphas: Vec::new(),
        range,
        range_rects: None,
        leaf: Some(type_text.clone()),
        storage: (!is_labelled).then_some(type_text),
        type_rects: None,
        bars: Vec::new(),
        stats,
        stacked: line.line_rect.height(),
        distinct: None,
        distinct_text: None,
        distinct_rect: None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::design::Mode;

    use super::super::{Boot, MeridianApp};
    use super::{
        band_drawn_of_receipt, column_meta_facts, fallback_profile, histogram_x_scale,
        prepare_column_meta, ReceiptColumn,
    };

    /// An unusable FineType guess falls back to storage type with non-null
    /// validity intact, while an accepted label with checked failures keeps its
    /// reduced valid share through [`fallback_profile`].
    #[test]
    fn fallback_profile_preserves_labelled_failures_and_unusable_non_null_share() {
        let unusable = crate::one_step::facts_of_column(&brightfield_engine::ColumnProfile {
            name: "__source_file".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 100,
            nulls: 0,
            distinct: 1,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::Unusable {
                label: "datetime.date.iso".to_owned(),
                confidence: 0.9,
                checked: 100,
                failed: 100,
                first_failure: None,
            },
            moments: None,
            temporal: None,
            top: Some("/tmp/airports.csv".to_owned()),
            example: Some("/tmp/airports.csv".to_owned()),
            distinct_approximate: false,
            top_values: Vec::new(),
        });
        assert_eq!(unusable.label, None);
        assert_eq!(unusable.invalid, 0);
        let fallback_unusable = fallback_profile(&unusable);
        assert_eq!(crate::receipt::valid_share_text(&fallback_unusable), "100%");
        assert_eq!(crate::receipt::type_label(&fallback_unusable), "VARCHAR");

        let labelled = crate::one_step::facts_of_column(&brightfield_engine::ColumnProfile {
            name: "utc_offset".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 100,
            nulls: 0,
            distinct: 24,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::Labelled {
                label: "representation.numeric.decimal_number".to_owned(),
                confidence: 0.95,
                check: brightfield_engine::semantic::ValueCheck::Checked {
                    checked: 100,
                    failed: 5,
                },
            },
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
        });
        assert_eq!(labelled.invalid, 5);
        assert_eq!(
            crate::receipt::valid_share_text(&fallback_profile(&labelled)),
            "95%"
        );
    }

    #[test]
    fn receipt_fallback_and_drawn_record_reflect_what_was_painted() {
        let col = crate::one_step::ColumnFacts {
            column: "email".to_owned(),
            label: Some("identity.person.email".to_owned()),
            leaf: "email".to_owned(),
            storage: "VARCHAR".to_owned(),
            tile: None,
            because: String::new(),
            paired: None,
            coordinate: false,
            rows: 50,
            nulls: 5,
            invalid: 0,
            min: None,
            max: None,
            moments: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        };
        let fallback = fallback_profile(&col);
        assert_eq!(
            crate::receipt::receipt_lines(&fallback),
            vec![
                ("distinct", "\u{2014}".to_owned()),
                ("top", "\u{2014}".to_owned()),
                ("valid", "90%".to_owned()),
            ]
        );

        let frame = crate::column_header::column_header_frame(
            crate::column_header::GridDensity::Row,
            Mode::Light,
        );
        let cell = egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(
                crate::receipt::RECEIPT_WIDTH,
                crate::receipt::receipt_extent(),
            ),
        );
        let type_rect = egui::Rect::from_min_size(egui::pos2(8.0, 20.0), egui::vec2(40.0, 12.0));
        let drawn = crate::receipt::ReceiptDrawn {
            glyph_rect: None,
            name_rect: Some(egui::Rect::from_min_size(
                egui::pos2(8.0, 4.0),
                egui::vec2(60.0, 14.0),
            )),
            type_rect: Some(type_rect),
            range_rects: None,
            entries: Vec::new(),
            stacked: 75.0,
        };

        let glyph = crate::type_glyph::Glyph::Icon(meridian_egui::icons::USER);
        let labelled_band = band_drawn_of_receipt(
            ReceiptColumn {
                column_index: 0,
                name: &col.column,
                profile: &fallback,
                glyph,
            },
            cell,
            cell,
            &frame,
            &drawn,
        );
        assert_eq!(labelled_band.leaf.as_deref(), Some("email"));
        assert_eq!(labelled_band.storage, None);
        assert_eq!(labelled_band.type_rects, None);
        assert_eq!(labelled_band.parts.kind, Some(type_rect));
        assert_eq!(labelled_band.extent, crate::receipt::receipt_extent());
        assert_eq!(labelled_band.stacked, 75.0);

        let mut unlabelled = fallback;
        unlabelled.semantic = brightfield_engine::SemanticType::NotAsked;
        let fallback_glyph = crate::type_glyph::Glyph::Icon(meridian_egui::icons::LETTER_CASE);
        let unlabelled_band = band_drawn_of_receipt(
            ReceiptColumn {
                column_index: 0,
                name: &col.column,
                profile: &unlabelled,
                glyph: fallback_glyph,
            },
            cell,
            cell,
            &frame,
            &drawn,
        );
        assert_eq!(unlabelled_band.leaf.as_deref(), Some("VARCHAR"));
        assert_eq!(unlabelled_band.storage.as_deref(), Some("VARCHAR"));
        assert_eq!(unlabelled_band.type_rects, None);
        assert_eq!(unlabelled_band.parts.kind, Some(type_rect));
    }

    #[test]
    fn prepare_column_meta_uses_catalogue_coordinate_and_unusable_fallback() {
        let catalogue = brightfield_engine::semantic::parse_schema_catalogue(
            r#"[
              {"x-finetype-label": "identity.person.email", "pattern": "^.+@.+$", "x-finetype-icon": "mail"}
            ]"#,
        )
        .expect("catalogue parses");
        let email_profile = brightfield_engine::ColumnProfile {
            name: "email".to_owned(),
            type_name: "VARCHAR".to_owned(),
            non_null: 10,
            nulls: 0,
            distinct: 10,
            min: None,
            max: None,
            semantic: brightfield_engine::SemanticType::Labelled {
                label: "identity.person.email".to_owned(),
                confidence: 0.99,
                check: brightfield_engine::semantic::ValueCheck::NoConstraint,
            },
            moments: None,
            temporal: None,
            top: None,
            example: None,
            distinct_approximate: false,
            top_values: Vec::new(),
        };
        let normal = prepare_column_meta(&email_profile, None, None, Some(&catalogue));
        assert_eq!(
            normal.glyph,
            crate::type_glyph::Glyph::Icon(meridian_egui::icons::MAIL)
        );

        let coord_facts = crate::one_step::ColumnFacts {
            column: "email".to_owned(),
            label: Some("identity.person.email".to_owned()),
            leaf: "email".to_owned(),
            storage: "VARCHAR".to_owned(),
            tile: None,
            because: String::new(),
            paired: Some("other".to_owned()),
            coordinate: true,
            rows: 10,
            nulls: 0,
            invalid: 0,
            min: None,
            max: None,
            moments: None,
            title: None,
            icon: None,
            representation: crate::representation::Representation::default(),
        };
        let coord = prepare_column_meta(&email_profile, None, Some(&coord_facts), Some(&catalogue));
        assert_eq!(
            coord.glyph,
            crate::type_glyph::Glyph::Icon(meridian_egui::icons::CURRENT_LOCATION)
        );

        let mut unusable_profile = email_profile;
        unusable_profile.semantic = brightfield_engine::SemanticType::Unusable {
            label: "identity.person.email".to_owned(),
            confidence: 0.99,
            checked: 10,
            failed: 8,
            first_failure: None,
        };
        let fallback = prepare_column_meta(&unusable_profile, None, None, Some(&catalogue));
        assert_eq!(
            fallback.glyph,
            crate::type_glyph::Glyph::Icon(meridian_egui::icons::LETTER_CASE)
        );
    }

    #[test]
    fn histogram_x_scale_gates_on_histogram_and_prefers_tile_facts() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/california_housing_sample.csv");
        let boot = Boot::data_file(&path.to_string_lossy()).expect("sample csv boots");
        let app = MeridianApp::headless(boot, Mode::Light);

        let facts_map = app.charts.doc.column_facts();
        let tile_columns = app.charts.doc.tile_columns();
        let catalogue = app.charts.doc.catalogue();
        let lon_idx = tile_columns
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, f)| f.column == "longitude")
            .map(|(i, _)| i)
            .expect("longitude has a histogram tile past the hero");
        let lon_profile = app
            .protocol
            .doc
            .model
            .source()
            .expect("source")
            .profiles
            .iter()
            .find(|p| p.name == "longitude")
            .expect("longitude profile");
        let lon_facts = column_meta_facts(Some(lon_idx), tile_columns, &facts_map, "longitude");
        let lon_meta = prepare_column_meta(lon_profile, Some(lon_idx), lon_facts, catalogue);
        assert!(
            lon_meta.is_histogram,
            "tile_columns must supply longitude's binned-histogram tile instead of point-map"
        );
        let lon_plot = app.charts.doc.composed.plots.get(lon_idx);
        assert!(histogram_x_scale(lon_plot, lon_meta.is_histogram).is_some());
        assert!(histogram_x_scale(lon_plot, false).is_none());
    }
}
